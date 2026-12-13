//! MariaDB implementations, on NexusForever's `nexus_forever_auth` and `nexus_forever_character` schemas.

use crate::model::{
    Account, AccountData, AccountSummary, CharacterSummary, EquippedItem, Realm, RealmMessageRow, Suspension,
};
use crate::rbac::{RoleDefinition, effective_permissions};
use crate::schema::{self, SchemaStatus};
use crate::{AuthStore, CharacterStore, DatabaseConfig, DbError};
use chrono::NaiveDateTime;
use sqlx::Connection;
use sqlx::mysql::{MySqlConnection, MySqlPool, MySqlPoolOptions};
use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

/// `SELECT` of the account columns StarCore uses, with a static `WHERE` clause (sqlx only takes static SQL).
macro_rules! select_account {
    ($condition:literal) => {
        concat!("SELECT id, email, s, v, gameToken, sessionKey FROM account WHERE ", $condition)
    };
}

type AccountRow = (u32, String, String, String, String, String);

fn account(row: AccountRow) -> Account {
    let (id, email, salt, verifier, game_token, session_key) = row;
    Account { id, email, salt, verifier, game_token, session_key }
}

/// NexusForever reads accounts with `SingleOrDefault`: several rows for one key is an error, not a pick.
fn single(mut rows: Vec<AccountRow>, what: &str) -> Result<Option<Account>, DbError> {
    match rows.len() {
        0 => Ok(None),
        1 => Ok(rows.pop().map(account)),
        n => Err(DbError::Integrity(format!("{n} accounts share the same {what}"))),
    }
}

/// The auth database.
#[derive(Debug, Clone)]
pub struct AuthDatabase {
    pool: MySqlPool,
}

/// Opens a connection pool. Fails if the database cannot be reached.
async fn open_pool(config: &DatabaseConfig) -> Result<MySqlPool, DbError> {
    let options = config.connect_options();
    // One plain connection first: when the server is down or refuses the login, the pool would only report a
    // timeout and hide the reason.
    MySqlConnection::connect_with(&options).await?.close().await?;
    Ok(MySqlPoolOptions::new()
        .max_connections(config.max_connections)
        .acquire_timeout(Duration::from_secs(10))
        .connect_with(options)
        .await?)
}

impl AuthDatabase {
    /// Opens a connection pool. Fails if the database cannot be reached.
    pub async fn connect(config: &DatabaseConfig) -> Result<Self, DbError> {
        Ok(Self { pool: open_pool(config).await? })
    }

    pub fn pool(&self) -> &MySqlPool {
        &self.pool
    }

    /// Checks that the schema is NexusForever's auth schema at the expected migration.
    pub async fn check_schema(&self) -> Result<SchemaStatus, DbError> {
        Ok(schema::check(&self.pool, schema::AUTH_MIGRATION).await?)
    }

    /// Creates an account the way NexusForever's `account create` command does: `account` row with salt and verifier
    /// (see `starcore_crypto::srp6::generate_salt_and_verifier`) and one `account_role` row. Returns the new id.
    ///
    /// The email must already be normalised (lower case); its uniqueness is checked here, since the schema has no
    /// unique index on it.
    pub async fn create_account(&self, email: &str, salt: &str, verifier: &str, role: u32) -> Result<u32, DbError> {
        let mut tx = self.pool.begin().await?;
        let existing: Option<(u32,)> = sqlx::query_as("SELECT id FROM account WHERE email = ? LIMIT 1")
            .bind(email)
            .fetch_optional(&mut *tx)
            .await?;
        if existing.is_some() {
            return Err(DbError::Integrity(format!("an account with the email {email} already exists")));
        }
        let result = sqlx::query("INSERT INTO account (email, s, v) VALUES (?, ?, ?)")
            .bind(email)
            .bind(salt)
            .bind(verifier)
            .execute(&mut *tx)
            .await?;
        let id =
            u32::try_from(result.last_insert_id()).map_err(|_| DbError::Integrity("account id out of range".into()))?;
        sqlx::query("INSERT INTO account_role (id, roleId) VALUES (?, ?)")
            .bind(id)
            .bind(role)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(id)
    }

    /// Deletes the account with this email (its child rows go with it, by foreign key cascade). Returns whether an
    /// account was deleted.
    pub async fn delete_account(&self, email: &str) -> Result<bool, DbError> {
        let result = sqlx::query("DELETE FROM account WHERE email = ?").bind(email).execute(&self.pool).await?;
        Ok(result.rows_affected() > 0)
    }

    /// All accounts with their roles, by id.
    pub async fn list_accounts(&self) -> Result<Vec<AccountSummary>, DbError> {
        let accounts: Vec<(u32, String, Option<NaiveDateTime>)> =
            sqlx::query_as("SELECT id, email, createTime FROM account ORDER BY id").fetch_all(&self.pool).await?;
        let roles: Vec<(u32, u32)> =
            sqlx::query_as("SELECT id, roleId FROM account_role ORDER BY id, roleId").fetch_all(&self.pool).await?;
        Ok(accounts
            .into_iter()
            .map(|(id, email, created)| AccountSummary {
                id,
                email,
                created,
                roles: roles.iter().filter(|(account, _)| *account == id).map(|(_, role)| *role).collect(),
            })
            .collect())
    }
}

impl AuthStore for AuthDatabase {
    async fn account_by_email(&self, email: &str) -> Result<Option<Account>, DbError> {
        let rows: Vec<AccountRow> =
            sqlx::query_as(select_account!("email = ?")).bind(email).fetch_all(&self.pool).await?;
        single(rows, "email")
    }

    async fn account_by_game_token(
        &self,
        email: &str,
        game_token: &str,
    ) -> Result<Option<(Account, Vec<Suspension>)>, DbError> {
        let rows: Vec<AccountRow> = sqlx::query_as(select_account!("email = ? AND gameToken = ?"))
            .bind(email)
            .bind(game_token)
            .fetch_all(&self.pool)
            .await?;
        let Some(account) = single(rows, "email and game token")? else {
            return Ok(None);
        };
        let suspensions: Vec<(NaiveDateTime, Option<NaiveDateTime>)> =
            sqlx::query_as("SELECT startTime, endTime FROM account_suspension WHERE id = ?")
                .bind(account.id)
                .fetch_all(&self.pool)
                .await?;
        let suspensions = suspensions.into_iter().map(|(start, end)| Suspension { start, end }).collect();
        Ok(Some((account, suspensions)))
    }

    async fn account_by_session_key(&self, email: &str, session_key: &str) -> Result<Option<Account>, DbError> {
        let rows: Vec<AccountRow> = sqlx::query_as(select_account!("email = ? AND sessionKey = ?"))
            .bind(email)
            .bind(session_key)
            .fetch_all(&self.pool)
            .await?;
        single(rows, "email and session key")
    }

    async fn set_game_token(&self, account_id: u32, game_token: &str) -> Result<(), DbError> {
        sqlx::query("UPDATE account SET gameToken = ? WHERE id = ?")
            .bind(game_token)
            .bind(account_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn set_session_key(&self, account_id: u32, session_key: &str) -> Result<(), DbError> {
        sqlx::query("UPDATE account SET sessionKey = ? WHERE id = ?")
            .bind(session_key)
            .bind(account_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn realms(&self) -> Result<Vec<Realm>, DbError> {
        let rows: Vec<(u8, Option<String>, String, u16, u8)> =
            sqlx::query_as("SELECT id, name, host, port, type FROM server ORDER BY id").fetch_all(&self.pool).await?;
        Ok(rows
            .into_iter()
            .map(|(id, name, host, port, realm_type)| Realm {
                id,
                name: name.unwrap_or_default(),
                host,
                port,
                realm_type,
            })
            .collect())
    }

    async fn realm_messages(&self) -> Result<Vec<RealmMessageRow>, DbError> {
        let rows: Vec<(u8, u8, String)> =
            sqlx::query_as("SELECT `index`, language, message FROM server_message ORDER BY `index`, language")
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(|(index, language, message)| RealmMessageRow { index, language, message }).collect())
    }

    async fn account_data(&self, account_id: u32, default_role: u32) -> Result<AccountData, DbError> {
        let currencies: Vec<(u8, u64)> =
            sqlx::query_as("SELECT currencyId, amount FROM account_currency WHERE id = ? ORDER BY currencyId")
                .bind(account_id)
                .fetch_all(&self.pool)
                .await?;
        let entitlements: Vec<(u8, u32)> =
            sqlx::query_as("SELECT entitlementId, amount FROM account_entitlement WHERE id = ? ORDER BY entitlementId")
                .bind(account_id)
                .fetch_all(&self.pool)
                .await?;
        let generic_unlocks: Vec<(u32,)> =
            sqlx::query_as("SELECT entry FROM account_generic_unlock WHERE id = ? ORDER BY entry")
                .bind(account_id)
                .fetch_all(&self.pool)
                .await?;

        let mut role_ids: Vec<(u32, u32)> = sqlx::query_as(
            "SELECT r.id, r.flags FROM role r JOIN account_role ar ON ar.roleId = r.id WHERE ar.id = ? ORDER BY r.id",
        )
        .bind(account_id)
        .fetch_all(&self.pool)
        .await?;
        if role_ids.is_empty() {
            role_ids = sqlx::query_as("SELECT id, flags FROM role WHERE id = ?")
                .bind(default_role)
                .fetch_all(&self.pool)
                .await?;
        }
        let mut roles = Vec::with_capacity(role_ids.len());
        for (id, flags) in role_ids {
            let permissions: Vec<(u32,)> = sqlx::query_as("SELECT permissionId FROM role_permission WHERE id = ?")
                .bind(id)
                .fetch_all(&self.pool)
                .await?;
            roles.push(RoleDefinition { id, flags, permissions: permissions.into_iter().map(|(p,)| p).collect() });
        }
        let own: Vec<(u32,)> = sqlx::query_as("SELECT permissionId FROM account_permission WHERE id = ?")
            .bind(account_id)
            .fetch_all(&self.pool)
            .await?;
        let known: Vec<(u32,)> = sqlx::query_as("SELECT id FROM permission").fetch_all(&self.pool).await?;
        let known: BTreeSet<u32> = known.into_iter().map(|(p,)| p).collect();
        let own: Vec<u32> = own.into_iter().map(|(p,)| p).collect();

        Ok(AccountData {
            currencies,
            entitlements,
            generic_unlocks: generic_unlocks.into_iter().map(|(e,)| e).collect(),
            permissions: effective_permissions(&roles, &own, &known),
        })
    }
}

/// The character database.
#[derive(Debug, Clone)]
pub struct CharacterDatabase {
    pool: MySqlPool,
}

impl CharacterDatabase {
    /// Opens a connection pool. Fails if the database cannot be reached.
    pub async fn connect(config: &DatabaseConfig) -> Result<Self, DbError> {
        Ok(Self { pool: open_pool(config).await? })
    }

    pub fn pool(&self) -> &MySqlPool {
        &self.pool
    }

    /// Checks that the schema is NexusForever's character schema at the expected migration.
    pub async fn check_schema(&self) -> Result<SchemaStatus, DbError> {
        Ok(schema::check(&self.pool, schema::CHARACTER_MIGRATION).await?)
    }
}

/// Rows of a child table (alias `t`, keyed by `$key`) for one account's live characters, ordered by character.
macro_rules! of_account_characters {
    ($columns:literal, $table:literal, $key:literal, $extra:literal, $order:literal) => {
        concat!(
            "SELECT t.",
            $key,
            ", ",
            $columns,
            " FROM ",
            $table,
            " t JOIN `character` c ON c.id = t.",
            $key,
            " WHERE c.accountId = ? AND c.deleteTime IS NULL",
            $extra,
            " ORDER BY t.",
            $key,
            ", ",
            $order
        )
    };
}

type CharacterRow = (u64, u32, String, u8, u8, u8, u8, u16, u32, u16, u16, f32, f32, f32, i8, Option<NaiveDateTime>);

impl CharacterStore for CharacterDatabase {
    async fn characters(&self, account_id: u32) -> Result<Vec<CharacterSummary>, DbError> {
        // NexusForever lists `character` rows by account and keeps those without deleteTime; its AccountId index
        // returns them by id.
        let rows: Vec<CharacterRow> = sqlx::query_as(
            "SELECT id, accountId, name, sex, race, class, level, factionId, activePath, worldId, worldZoneId, \
             locationX, locationY, locationZ, activeCostumeIndex, lastOnline \
             FROM `character` WHERE accountId = ? AND deleteTime IS NULL ORDER BY id",
        )
        .bind(account_id)
        .fetch_all(&self.pool)
        .await?;
        let mut characters: Vec<CharacterSummary> = rows
            .into_iter()
            .map(|row| CharacterSummary {
                id: row.0,
                account_id: row.1,
                name: row.2,
                sex: row.3,
                race: row.4,
                class: row.5,
                level: row.6,
                faction_id: row.7,
                active_path: row.8,
                world_id: row.9,
                world_zone_id: row.10,
                location: [row.11, row.12, row.13],
                active_costume_index: row.14,
                last_online: row.15,
                ..Default::default()
            })
            .collect();
        let index: HashMap<u64, usize> = characters.iter().enumerate().map(|(i, c)| (c.id, i)).collect();

        let appearance: Vec<(u64, u8, u16)> =
            sqlx::query_as(of_account_characters!("t.slot, t.displayId", "character_appearance", "id", "", "t.slot"))
                .bind(account_id)
                .fetch_all(&self.pool)
                .await?;
        for (id, slot, display_id) in appearance {
            if let Some(&i) = index.get(&id) {
                characters[i].appearance.push((slot, display_id));
            }
        }

        let bones: Vec<(u64, f32)> =
            sqlx::query_as(of_account_characters!("t.bone", "character_bone", "id", "", "t.boneIndex"))
                .bind(account_id)
                .fetch_all(&self.pool)
                .await?;
        for (id, bone) in bones {
            if let Some(&i) = index.get(&id) {
                characters[i].bones.push(bone);
            }
        }

        // Stat 10 is `Level`.
        let levels: Vec<(u64, f32)> =
            sqlx::query_as(of_account_characters!("t.value", "character_stats", "id", " AND t.stat = 10", "t.stat"))
                .bind(account_id)
                .fetch_all(&self.pool)
                .await?;
        for (id, value) in levels {
            if let Some(&i) = index.get(&id) {
                characters[i].level_stat = Some(value);
            }
        }

        // Location 0 is `Equipped`.
        let items: Vec<(u64, u32, u32)> = sqlx::query_as(of_account_characters!(
            "t.bagIndex, t.itemId",
            "item",
            "ownerId",
            " AND t.location = 0",
            "t.bagIndex"
        ))
        .bind(account_id)
        .fetch_all(&self.pool)
        .await?;
        for (id, bag_index, item_id) in items {
            if let Some(&i) = index.get(&id) {
                characters[i].equipped.push(EquippedItem { bag_index, item_id });
            }
        }
        Ok(characters)
    }
}
