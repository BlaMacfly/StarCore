//! MariaDB implementations, on NexusForever's `nexus_forever_auth`, `nexus_forever_character`, `nexus_forever_world`,
//! `nexus_forever_chat`, `nexus_forever_friendship` and `nexus_forever_group` schemas.

use crate::model::{
    Account, AccountData, AccountSummary, ActionShortcut, BaseProperty, CharacterDetails, CharacterQuest,
    CharacterSummary, ChatChannelRow, ChatCharacter, ChatMemberRow, ChatWrite, DeletionBlockers, EquippedItem,
    ExtraCost, LogoutSave, LootGroup, LootItem, LootTables, NewCharacter, NewItem, Realm, RealmMessageRow,
    StartLocation, Suspension, Vendor, VendorCategory, VendorItem, WorldEntity,
};
use crate::model::{
    AccountFriendshipRow, AccountInviteRow, CharacterCard, FriendAccountRow, FriendCharacter, FriendCharacterRow,
    FriendInviteRow, FriendRows, FriendWrite, FriendshipRow,
};
use crate::model::{GroupCharacter, GroupCharacterRow, GroupMemberRow, GroupRow, GroupRows, GroupSettings, GroupWrite};
use crate::model::{GuildCharacterRow, GuildDataRow, GuildMemberRow, GuildRankRow, GuildRow, GuildRows, GuildWrite};
use crate::model::{Letter, MailWrite};
use crate::rbac::{RoleDefinition, effective_permissions};
use crate::schema::{self, SchemaStatus};
use crate::{
    AuthStore, CharacterStore, ChatStore, DatabaseConfig, DbError, FriendStore, GroupStore, GuildStore, WorldStore,
};
use chrono::NaiveDateTime;
use sqlx::Connection;
use sqlx::mysql::{MySqlConnection, MySqlPool, MySqlPoolOptions};
use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

/// `Stat.Level`.
const STAT_LEVEL: u8 = 10;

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

impl AuthDatabase {
    /// The roles with these (id, flags), with their `role_permission` lists.
    async fn role_definitions(&self, roles: Vec<(u32, u32)>) -> Result<Vec<RoleDefinition>, DbError> {
        let mut definitions = Vec::with_capacity(roles.len());
        for (id, flags) in roles {
            let permissions: Vec<(u32,)> = sqlx::query_as("SELECT permissionId FROM role_permission WHERE id = ?")
                .bind(id)
                .fetch_all(&self.pool)
                .await?;
            definitions.push(RoleDefinition {
                id,
                flags,
                permissions: permissions.into_iter().map(|(p,)| p).collect(),
            });
        }
        Ok(definitions)
    }

    /// The `permission` table.
    async fn known_permissions(&self) -> Result<BTreeSet<u32>, DbError> {
        let known: Vec<(u32,)> = sqlx::query_as("SELECT id FROM permission").fetch_all(&self.pool).await?;
        Ok(known.into_iter().map(|(p,)| p).collect())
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
        let roles = self.role_definitions(role_ids).await?;
        let own: Vec<(u32,)> = sqlx::query_as("SELECT permissionId FROM account_permission WHERE id = ?")
            .bind(account_id)
            .fetch_all(&self.pool)
            .await?;
        let own: Vec<u32> = own.into_iter().map(|(p,)| p).collect();
        let known = self.known_permissions().await?;

        Ok(AccountData {
            currencies,
            entitlements,
            generic_unlocks: generic_unlocks.into_iter().map(|(e,)| e).collect(),
            permissions: effective_permissions(&roles, &own, &known),
            roles: roles.iter().map(|r| r.id).collect(),
        })
    }

    async fn spend_currency(&self, account_id: u32, currency: u8, amount: u64) -> Result<bool, DbError> {
        let result = sqlx::query(
            "UPDATE account_currency SET amount = amount - ? WHERE id = ? AND currencyId = ? AND amount >= ?",
        )
        .bind(amount)
        .bind(account_id)
        .bind(currency)
        .bind(amount)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn create_account(&self, email: &str, salt: &str, verifier: &str, role: u32) -> Result<Option<u32>, DbError> {
        let mut tx = self.pool.begin().await?;
        let existing: Option<(u32,)> = sqlx::query_as("SELECT id FROM account WHERE email = ? LIMIT 1")
            .bind(email)
            .fetch_optional(&mut *tx)
            .await?;
        if existing.is_some() {
            return Ok(None);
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
        Ok(Some(id))
    }

    async fn delete_account(&self, email: &str) -> Result<bool, DbError> {
        let result = sqlx::query("DELETE FROM account WHERE email = ?").bind(email).execute(&self.pool).await?;
        Ok(result.rows_affected() > 0)
    }

    async fn role_permissions(&self, role: u32) -> Result<BTreeSet<u32>, DbError> {
        let row: Vec<(u32, u32)> =
            sqlx::query_as("SELECT id, flags FROM role WHERE id = ?").bind(role).fetch_all(&self.pool).await?;
        let roles = self.role_definitions(row).await?;
        Ok(effective_permissions(&roles, &[], &self.known_permissions().await?))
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

    /// A character's quests with their objectives (`QuestManager`'s constructor), by quest id.
    async fn quests(&self, id: u64) -> Result<Vec<CharacterQuest>, DbError> {
        type QuestRow = (u16, u8, u8, Option<u32>, Option<NaiveDateTime>);
        let rows: Vec<QuestRow> = sqlx::query_as(
            "SELECT questId, state, flags, timer, reset FROM character_quest WHERE id = ? ORDER BY questId",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        let objectives: Vec<(u16, u8, u32)> = sqlx::query_as(
            "SELECT questId, `index`, progress FROM character_quest_objective WHERE id = ? ORDER BY questId, `index`",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(quest_id, state, flags, timer, reset)| CharacterQuest {
                quest_id,
                state,
                flags,
                timer,
                reset,
                objectives: objectives
                    .iter()
                    .filter(|(quest, ..)| *quest == quest_id)
                    .map(|&(_, index, progress)| (index, progress))
                    .collect(),
            })
            .collect())
    }
}

/// `SELECT` of the letters (alias `m`), with a static `WHERE` clause (sqlx only takes static SQL).
macro_rules! select_letters {
    ($clause:literal) => {
        concat!(
            "SELECT m.id, m.createTime, m.creatureId, m.currencyAmount, m.currencyType, m.deliveryTime, m.flags, ",
            "m.hasPaidOrCollectedCurrency, m.isCashOnDelivery, m.message, m.recipientId, m.senderId, m.senderType, ",
            "m.subject, m.textEntryMessage, m.textEntrySubject FROM character_mail m ",
            $clause
        )
    };
}

/// `SELECT` of the items of the letters (alias `m`), in order, with a static `WHERE` clause.
macro_rules! select_letter_items {
    ($clause:literal) => {
        concat!(
            "SELECT a.id, i.id, i.itemId, i.location, i.bagIndex, i.stackCount, i.charges, i.durability, ",
            "i.expirationTimeLeft FROM character_mail_attachment a JOIN character_mail m ON m.id = a.id ",
            "JOIN item i ON i.id = a.itemGuid ",
            $clause,
            " ORDER BY a.id, a.`index`"
        )
    };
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

/// The `character` columns loaded to enter the world.
#[derive(sqlx::FromRow)]
#[sqlx(rename_all = "camelCase")]
struct DetailsRow {
    name: Option<String>,
    race: u8,
    sex: u8,
    class: u8,
    faction_id: u16,
    level: u8,
    active_path: u32,
    active_spec: u8,
    innate_index: u8,
    active_costume_index: i8,
    input_key_set: i8,
    flags: u32,
    title: u16,
    total_xp: u32,
    rest_bonus_xp: u32,
    location_x: f32,
    location_y: f32,
    location_z: f32,
    rotation_x: f32,
    rotation_y: f32,
    rotation_z: f32,
    world_id: u16,
    world_zone_id: u16,
    time_played_total: u32,
    time_played_level: u32,
    path_activated_timestamp: NaiveDateTime,
    last_online: Option<NaiveDateTime>,
}

type CardRow = (u64, u32, Option<String>, u8, u8, u8, u32, u16, u8, u16, u16, Option<NaiveDateTime>, Option<f32>);

/// The query of a character card whose `character` row `c` matches the condition.
macro_rules! card_query {
    ($condition:literal) => {
        concat!(
            "SELECT c.id, c.accountId, c.name, c.race, c.class, c.sex, c.activePath, c.factionId, c.level, c.worldId, ",
            "c.worldZoneId, c.lastOnline, s.value FROM `character` c ",
            "LEFT JOIN character_stats s ON s.id = c.id AND s.stat = 10 WHERE ",
            $condition,
            " AND c.deleteTime IS NULL ORDER BY c.id LIMIT 1"
        )
    };
}

impl CharacterDatabase {
    /// The character card of a [`card_query`], bound to `value`.
    async fn card<T>(&self, query: &'static str, value: T) -> Result<Option<CharacterCard>, DbError>
    where
        T: for<'q> sqlx::Encode<'q, sqlx::MySql> + sqlx::Type<sqlx::MySql> + Send,
    {
        let row: Option<CardRow> = sqlx::query_as(query).bind(value).fetch_optional(&self.pool).await?;
        Ok(row.map(
            |(id, account_id, name, race, class, sex, path, faction_id, level, world_id, world_zone_id, last, stat)| {
                CharacterCard {
                    id,
                    account_id,
                    name: name.unwrap_or_default(),
                    race,
                    class,
                    sex,
                    path: path as u8,
                    faction_id,
                    level: stat.map_or(level, |value| value as u8),
                    world_id,
                    world_zone_id,
                    last_online: last,
                }
            },
        ))
    }
}

impl CharacterStore for CharacterDatabase {
    async fn character_details(&self, account_id: u32, character_id: u64) -> Result<Option<CharacterDetails>, DbError> {
        let row: Option<DetailsRow> = sqlx::query_as(
            "SELECT name, race, sex, class, factionId, level, activePath, activeSpec, innateIndex, activeCostumeIndex, \
             inputKeySet, flags, title, totalXp, restBonusXp, locationX, locationY, locationZ, rotationX, rotationY, \
             rotationZ, worldId, worldZoneId, timePlayedTotal, timePlayedLevel, pathActivatedTimestamp, lastOnline \
             FROM `character` WHERE id = ? AND accountId = ? AND deleteTime IS NULL",
        )
        .bind(character_id)
        .bind(account_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else { return Ok(None) };
        let id = character_id;
        let paths: Vec<(u8, u8, u32)> =
            sqlx::query_as("SELECT path, unlocked, totalXp FROM character_path WHERE id = ? ORDER BY path")
                .bind(id)
                .fetch_all(&self.pool)
                .await?;
        let customisations: Vec<(u32, u32)> =
            sqlx::query_as("SELECT label, value FROM character_customisation WHERE id = ? ORDER BY label")
                .bind(id)
                .fetch_all(&self.pool)
                .await?;
        let appearance: Vec<(u8, u16)> =
            sqlx::query_as("SELECT slot, displayId FROM character_appearance WHERE id = ? ORDER BY slot")
                .bind(id)
                .fetch_all(&self.pool)
                .await?;
        let bones: Vec<(f32,)> = sqlx::query_as("SELECT bone FROM character_bone WHERE id = ? ORDER BY boneIndex")
            .bind(id)
            .fetch_all(&self.pool)
            .await?;
        let spells: Vec<(u32, u8)> =
            sqlx::query_as("SELECT spell4BaseId, tier FROM character_spell WHERE id = ? ORDER BY spell4BaseId")
                .bind(id)
                .fetch_all(&self.pool)
                .await?;
        let shortcuts: Vec<(u8, u16, u8, u32, u8)> = sqlx::query_as(
            "SELECT specIndex, location, shortcutType, objectId, tier FROM character_action_set_shortcut \
             WHERE id = ? ORDER BY specIndex, location",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        let stats: Vec<(u8, f32)> =
            sqlx::query_as("SELECT stat, value FROM character_stats WHERE id = ? ORDER BY stat")
                .bind(id)
                .fetch_all(&self.pool)
                .await?;
        /// id, itemId, location, bagIndex, stackCount, charges, durability, expirationTimeLeft
        type ItemRow = (u64, u32, u16, u32, u32, u32, f32, u32);
        let items: Vec<ItemRow> = sqlx::query_as(
            "SELECT id, itemId, location, bagIndex, stackCount, charges, durability, expirationTimeLeft FROM item \
             WHERE ownerId = ? ORDER BY location, bagIndex",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        let currencies: Vec<(u8, u64)> =
            sqlx::query_as("SELECT currencyId, amount FROM character_currency WHERE id = ? ORDER BY currencyId")
                .bind(id)
                .fetch_all(&self.pool)
                .await?;
        let quests = self.quests(id).await?;
        let active_path = row.active_path;
        Ok(Some(CharacterDetails {
            character: NewCharacter {
                id,
                account_id,
                name: row.name.unwrap_or_default(),
                race: row.race,
                sex: row.sex,
                class: row.class,
                faction_id: row.faction_id,
                active_path: u8::try_from(active_path)
                    .map_err(|_| DbError::Integrity(format!("character {id}: active path {active_path}")))?,
                total_xp: row.total_xp,
                world_id: row.world_id,
                location: [row.location_x, row.location_y, row.location_z],
                paths: paths.iter().map(|&(path, unlocked, _)| (path, unlocked != 0)).collect(),
                customisations,
                appearance,
                bones: bones.into_iter().map(|(b,)| b).collect(),
                spells,
                shortcuts: shortcuts
                    .into_iter()
                    .map(|(spec_index, location, shortcut_type, object_id, tier)| ActionShortcut {
                        spec_index,
                        location,
                        shortcut_type,
                        object_id,
                        tier,
                    })
                    .collect(),
                stats,
                items: items
                    .into_iter()
                    .map(|(id, item_id, location, bag_index, stack_count, charges, durability, expiration)| NewItem {
                        id,
                        item_id,
                        location,
                        bag_index,
                        stack_count,
                        charges,
                        durability,
                        expiration_time_left: expiration,
                    })
                    .collect(),
            },
            level: row.level,
            title: row.title,
            flags: row.flags,
            rest_bonus_xp: row.rest_bonus_xp,
            active_spec: row.active_spec,
            active_costume_index: row.active_costume_index,
            innate_index: row.innate_index,
            input_key_set: row.input_key_set,
            rotation: [row.rotation_x, row.rotation_y, row.rotation_z],
            world_zone_id: row.world_zone_id,
            time_played_total: row.time_played_total,
            time_played_level: row.time_played_level,
            currencies,
            path_xp: paths.iter().map(|&(path, _, xp)| (path, xp)).collect(),
            path_activated: Some(row.path_activated_timestamp),
            last_online: row.last_online,
            quests,
        }))
    }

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

    async fn max_ids(&self) -> Result<(u64, u64), DbError> {
        let (character,): (Option<u64>,) =
            sqlx::query_as("SELECT MAX(id) FROM `character`").fetch_one(&self.pool).await?;
        let (item,): (Option<u64>,) = sqlx::query_as("SELECT MAX(id) FROM item").fetch_one(&self.pool).await?;
        Ok((character.unwrap_or(0), item.unwrap_or(0)))
    }

    async fn start_locations(&self) -> Result<Vec<StartLocation>, DbError> {
        type Row = (u8, u16, u8, u32, f32, f32, f32, f32, f32, f32);
        let rows: Vec<Row> =
            sqlx::query_as("SELECT race, faction, creationStart, worldId, x, y, z, rx, ry, rz FROM character_create")
                .fetch_all(&self.pool)
                .await?;
        Ok(rows
            .into_iter()
            .map(|r| StartLocation {
                race: r.0,
                faction: r.1,
                creation_start: r.2,
                world_id: r.3,
                position: [r.4, r.5, r.6],
                rotation: [r.7, r.8, r.9],
            })
            .collect())
    }

    async fn character_count(&self, account_id: u32) -> Result<u32, DbError> {
        let (count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM `character` WHERE accountId = ? AND deleteTime IS NULL")
                .bind(account_id)
                .fetch_one(&self.pool)
                .await?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    async fn name_exists(&self, name: &str) -> Result<bool, DbError> {
        let (exists,): (i64,) = sqlx::query_as("SELECT EXISTS(SELECT 1 FROM `character` WHERE name = ?)")
            .bind(name)
            .fetch_one(&self.pool)
            .await?;
        Ok(exists != 0)
    }

    async fn character_card(&self, character_id: u64) -> Result<Option<CharacterCard>, DbError> {
        self.card(card_query!("c.id = ?"), character_id).await
    }

    async fn character_card_by_name(&self, name: &str) -> Result<Option<CharacterCard>, DbError> {
        // The column's collation decides the case (StarHome's ignores it).
        self.card(card_query!("c.name = ?"), name).await
    }

    async fn create_character(&self, c: &NewCharacter) -> Result<(), DbError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO `character` (id, accountId, name, race, sex, class, factionId, activePath, totalXp, \
             locationX, locationY, locationZ, worldId, activeSpec) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0)",
        )
        .bind(c.id)
        .bind(c.account_id)
        .bind(&c.name)
        .bind(c.race)
        .bind(c.sex)
        .bind(c.class)
        .bind(c.faction_id)
        .bind(u32::from(c.active_path))
        .bind(c.total_xp)
        .bind(c.location[0])
        .bind(c.location[1])
        .bind(c.location[2])
        .bind(c.world_id)
        .execute(&mut *tx)
        .await?;
        for &(path, unlocked) in &c.paths {
            sqlx::query("INSERT INTO character_path (id, path, unlocked) VALUES (?, ?, ?)")
                .bind(c.id)
                .bind(path)
                .bind(u8::from(unlocked))
                .execute(&mut *tx)
                .await?;
        }
        for &(label, value) in &c.customisations {
            sqlx::query("INSERT INTO character_customisation (id, label, value) VALUES (?, ?, ?)")
                .bind(c.id)
                .bind(label)
                .bind(value)
                .execute(&mut *tx)
                .await?;
        }
        for &(slot, display_id) in &c.appearance {
            sqlx::query("INSERT INTO character_appearance (id, slot, displayId) VALUES (?, ?, ?)")
                .bind(c.id)
                .bind(slot)
                .bind(display_id)
                .execute(&mut *tx)
                .await?;
        }
        for (index, &bone) in c.bones.iter().enumerate() {
            let index = u8::try_from(index).map_err(|_| DbError::Integrity("more than 256 bones".into()))?;
            sqlx::query("INSERT INTO character_bone (id, boneIndex, bone) VALUES (?, ?, ?)")
                .bind(c.id)
                .bind(index)
                .bind(bone)
                .execute(&mut *tx)
                .await?;
        }
        for &(spell, tier) in &c.spells {
            sqlx::query("INSERT INTO character_spell (id, spell4BaseId, tier) VALUES (?, ?, ?)")
                .bind(c.id)
                .bind(spell)
                .bind(tier)
                .execute(&mut *tx)
                .await?;
        }
        for s in &c.shortcuts {
            sqlx::query(
                "INSERT INTO character_action_set_shortcut (id, specIndex, location, shortcutType, objectId, tier) \
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(c.id)
            .bind(s.spec_index)
            .bind(s.location)
            .bind(s.shortcut_type)
            .bind(s.object_id)
            .bind(s.tier)
            .execute(&mut *tx)
            .await?;
        }
        for &(stat, value) in &c.stats {
            sqlx::query("INSERT INTO character_stats (id, stat, value) VALUES (?, ?, ?)")
                .bind(c.id)
                .bind(stat)
                .bind(value)
                .execute(&mut *tx)
                .await?;
        }
        for item in &c.items {
            insert_item(&mut tx, Some(c.id), item).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn deletion_blockers(&self, account_id: u32, character_id: u64) -> Result<Option<DeletionBlockers>, DbError> {
        let (owned,): (i64,) = sqlx::query_as(
            "SELECT EXISTS(SELECT 1 FROM `character` WHERE id = ? AND accountId = ? AND deleteTime IS NULL)",
        )
        .bind(character_id)
        .bind(account_id)
        .fetch_one(&self.pool)
        .await?;
        if owned == 0 {
            return Ok(None);
        }
        let (mail,): (i64,) = sqlx::query_as(
            "SELECT EXISTS(SELECT 1 FROM character_mail m JOIN character_mail_attachment a ON a.id = m.id \
             WHERE m.recipientId = ?)",
        )
        .bind(character_id)
        .fetch_one(&self.pool)
        .await?;
        // NexusForever counts, among the live guilds the character belongs to, those it leads.
        let (led,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM guild g JOIN guild_member m ON m.id = g.id \
             WHERE m.characterId = ? AND g.leaderId = ? AND g.deleteTime IS NULL",
        )
        .bind(character_id)
        .bind(character_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(Some(DeletionBlockers {
            mail_with_attachments: mail != 0,
            guilds_led: u32::try_from(led).unwrap_or(u32::MAX),
        }))
    }

    async fn delete_character(
        &self,
        account_id: u32,
        character_id: u64,
        delete_time: NaiveDateTime,
    ) -> Result<bool, DbError> {
        // Single-table UPDATE assignments run left to right: originalName receives the name before it is cleared.
        let result = sqlx::query(
            "UPDATE `character` SET deleteTime = ?, originalName = name, name = NULL \
             WHERE id = ? AND accountId = ? AND deleteTime IS NULL",
        )
        .bind(delete_time)
        .bind(character_id)
        .bind(account_id)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    async fn base_properties(&self) -> Result<Vec<BaseProperty>, DbError> {
        let rows: Vec<(u32, u32, u32, u16, f32)> = sqlx::query_as(
            "SELECT type, subtype, property, modType, value FROM property_base ORDER BY type, subtype, property",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(kind, subtype, property, mod_type, value)| BaseProperty { kind, subtype, property, mod_type, value })
            .collect())
    }

    async fn set_online(&self, character_id: u64) -> Result<(), DbError> {
        sqlx::query("UPDATE `character` SET isOnline = 1 WHERE id = ?").bind(character_id).execute(&self.pool).await?;
        Ok(())
    }

    async fn save_logout(&self, character_id: u64, save: &LogoutSave) -> Result<(), DbError> {
        let mut tx = self.pool.begin().await?;
        write_character(&mut tx, character_id, save, false).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn max_mail_id(&self) -> Result<u64, DbError> {
        Ok(sqlx::query_scalar("SELECT CAST(COALESCE(MAX(id), 0) AS UNSIGNED) FROM character_mail")
            .fetch_one(&self.pool)
            .await?)
    }

    async fn letters(&self, recipient_id: u64) -> Result<Vec<Letter>, DbError> {
        let letters: Vec<LetterRow> = sqlx::query_as(select_letters!("WHERE m.recipientId = ? ORDER BY m.id"))
            .bind(recipient_id)
            .fetch_all(&self.pool)
            .await?;
        let items: Vec<LetterItemRow> = sqlx::query_as(select_letter_items!("WHERE m.recipientId = ?"))
            .bind(recipient_id)
            .fetch_all(&self.pool)
            .await?;
        Ok(with_items(letters, items))
    }

    async fn expired_letters(&self, before: NaiveDateTime, after_id: u64) -> Result<Vec<Letter>, DbError> {
        // Flags: 0x20 does not expire, 0x08 not returnable, 0x02 read. Sender type 0: a player.
        let letters: Vec<LetterRow> = sqlx::query_as(select_letters!(
            "WHERE m.id > ? AND (m.flags & 0x20) = 0 \
             AND m.createTime + INTERVAL CASE m.deliveryTime WHEN 1 THEN 1 WHEN 2 THEN 24 ELSE 0 END HOUR < ? \
             AND CASE WHEN EXISTS (SELECT 1 FROM character_mail_attachment a WHERE a.id = m.id) \
               OR (m.currencyAmount > 0 AND m.isCashOnDelivery = 0 AND m.hasPaidOrCollectedCurrency = 0) \
               THEN (m.flags & 0x08) = 0 AND m.senderType = 0 AND EXISTS (SELECT 1 FROM `character` c \
                 WHERE c.id = m.senderId AND c.deleteTime IS NULL) \
               ELSE (m.flags & 0x02) <> 0 END \
             ORDER BY m.id LIMIT 200"
        ))
        .bind(after_id)
        .bind(before)
        .fetch_all(&self.pool)
        .await?;
        let (Some(first), Some(last)) = (letters.first(), letters.last()) else { return Ok(Vec::new()) };
        let items: Vec<LetterItemRow> = sqlx::query_as(select_letter_items!("WHERE m.id BETWEEN ? AND ?"))
            .bind(first.id)
            .bind(last.id)
            .fetch_all(&self.pool)
            .await?;
        Ok(with_items(letters, items))
    }

    async fn save_mail(&self, character: Option<(u64, &LogoutSave)>, writes: &[MailWrite]) -> Result<(), DbError> {
        let mut tx = self.pool.begin().await?;
        for write in writes {
            write_mail(&mut tx, character.map(|(id, _)| id), write).await?;
        }
        // After the letters: the items taken from them are the character's by then.
        if let Some((id, save)) = character {
            write_character(&mut tx, id, save, true).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

#[derive(sqlx::FromRow)]
#[sqlx(rename_all = "camelCase")]
struct LetterRow {
    id: u64,
    create_time: NaiveDateTime,
    creature_id: u32,
    currency_amount: u64,
    currency_type: u8,
    delivery_time: u8,
    flags: u8,
    has_paid_or_collected_currency: u8,
    is_cash_on_delivery: u8,
    message: String,
    recipient_id: u64,
    sender_id: u64,
    sender_type: u8,
    subject: String,
    text_entry_message: u32,
    text_entry_subject: u32,
}

/// Letter id, then the item: id, itemId, location, bagIndex, stackCount, charges, durability, expirationTimeLeft.
type LetterItemRow = (u64, u64, u32, u16, u32, u32, u32, f32, u32);

fn with_items(letters: Vec<LetterRow>, items: Vec<LetterItemRow>) -> Vec<Letter> {
    let mut letters: Vec<Letter> = letters
        .into_iter()
        .map(|row| Letter {
            id: row.id,
            recipient_id: row.recipient_id,
            sender_type: row.sender_type,
            sender_id: row.sender_id,
            creature_id: row.creature_id,
            subject: row.subject,
            message: row.message,
            subject_text_id: row.text_entry_subject,
            message_text_id: row.text_entry_message,
            currency_type: row.currency_type,
            currency_amount: row.currency_amount,
            cash_on_delivery: row.is_cash_on_delivery != 0,
            settled: row.has_paid_or_collected_currency != 0,
            flags: row.flags,
            delivery_speed: row.delivery_time,
            create_time: row.create_time,
            items: Vec::new(),
        })
        .collect();
    let at: HashMap<u64, usize> = letters.iter().enumerate().map(|(i, letter)| (letter.id, i)).collect();
    for (letter, id, item_id, location, bag_index, stack_count, charges, durability, expiration_time_left) in items {
        if let Some(&i) = at.get(&letter) {
            letters[i].items.push(NewItem {
                id,
                item_id,
                location,
                bag_index,
                stack_count,
                charges,
                durability,
                expiration_time_left,
            });
        }
    }
    letters
}

/// Writes one change of the mail; `sender` is the character whose items go into a new letter.
async fn write_mail(
    tx: &mut sqlx::Transaction<'_, sqlx::MySql>,
    sender: Option<u64>,
    write: &MailWrite,
) -> Result<(), DbError> {
    let (letter_id, changed) = match write {
        MailWrite::Create(letter) => {
            let inserted = sqlx::query(
                "INSERT INTO character_mail (id, recipientId, senderType, senderId, creatureId, subject, message, \
                 textEntrySubject, textEntryMessage, currencyType, currencyAmount, isCashOnDelivery, \
                 hasPaidOrCollectedCurrency, flags, deliveryTime, createTime) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(letter.id)
            .bind(letter.recipient_id)
            .bind(letter.sender_type)
            .bind(letter.sender_id)
            .bind(letter.creature_id)
            .bind(&letter.subject)
            .bind(&letter.message)
            .bind(letter.subject_text_id)
            .bind(letter.message_text_id)
            .bind(letter.currency_type)
            .bind(letter.currency_amount)
            .bind(u8::from(letter.cash_on_delivery))
            .bind(u8::from(letter.settled))
            .bind(letter.flags)
            .bind(letter.delivery_speed)
            .bind(letter.create_time)
            .execute(&mut **tx)
            .await?
            .rows_affected();
            for (index, item) in letter.items.iter().enumerate() {
                let taken = sqlx::query(
                    "UPDATE item SET ownerId = NULL, location = ?, bagIndex = ?, stackCount = ?, charges = ?, \
                     durability = ?, expirationTimeLeft = ? WHERE id = ? AND ownerId = ?",
                )
                .bind(item.location)
                .bind(item.bag_index)
                .bind(item.stack_count)
                .bind(item.charges)
                .bind(item.durability)
                .bind(item.expiration_time_left)
                .bind(item.id)
                .bind(sender)
                .execute(&mut **tx)
                .await?
                .rows_affected();
                if taken == 0 {
                    // Got since the last save, or made for the letter.
                    insert_item(tx, None, item).await?;
                }
                sqlx::query("INSERT INTO character_mail_attachment (id, `index`, itemGuid) VALUES (?, ?, ?)")
                    .bind(letter.id)
                    .bind(index as u32)
                    .bind(item.id)
                    .execute(&mut **tx)
                    .await?;
            }
            (letter.id, inserted)
        }
        MailWrite::Update { id, recipient_id, flags, settled } => {
            let updated = sqlx::query(
                "UPDATE character_mail SET flags = ?, hasPaidOrCollectedCurrency = ? WHERE id = ? AND recipientId = ?",
            )
            .bind(flags)
            .bind(u8::from(*settled))
            .bind(id)
            .bind(recipient_id)
            .execute(&mut **tx)
            .await?
            .rows_affected();
            (*id, updated)
        }
        MailWrite::Return { from, letter } => {
            let updated = sqlx::query(
                "UPDATE character_mail SET recipientId = ?, subject = ?, flags = ?, currencyAmount = ?, \
                 isCashOnDelivery = ?, hasPaidOrCollectedCurrency = ?, deliveryTime = ?, createTime = ? \
                 WHERE id = ? AND recipientId = ?",
            )
            .bind(letter.recipient_id)
            .bind(&letter.subject)
            .bind(letter.flags)
            .bind(letter.currency_amount)
            .bind(u8::from(letter.cash_on_delivery))
            .bind(u8::from(letter.settled))
            .bind(letter.delivery_speed)
            .bind(letter.create_time)
            .bind(letter.id)
            .bind(from)
            .execute(&mut **tx)
            .await?
            .rows_affected();
            (letter.id, updated)
        }
        MailWrite::Delete { id, recipient_id } => {
            let deleted = sqlx::query(
                "DELETE FROM character_mail WHERE id = ? AND recipientId = ? \
                 AND NOT EXISTS (SELECT 1 FROM character_mail_attachment a WHERE a.id = character_mail.id)",
            )
            .bind(id)
            .bind(recipient_id)
            .execute(&mut **tx)
            .await?
            .rows_affected();
            (*id, deleted)
        }
        MailWrite::TakeItem { id, recipient_id, item_id } => {
            let mut taken = sqlx::query(
                "DELETE FROM character_mail_attachment WHERE id = ? AND itemGuid = ? \
                 AND EXISTS (SELECT 1 FROM character_mail m WHERE m.id = ? AND m.recipientId = ?)",
            )
            .bind(id)
            .bind(item_id)
            .bind(id)
            .bind(recipient_id)
            .execute(&mut **tx)
            .await?
            .rows_affected();
            if taken == 1 {
                taken = sqlx::query("UPDATE item SET ownerId = ? WHERE id = ? AND ownerId IS NULL")
                    .bind(recipient_id)
                    .bind(item_id)
                    .execute(&mut **tx)
                    .await?
                    .rows_affected();
            }
            (*id, taken)
        }
    };
    if changed != 1 {
        return Err(DbError::Integrity(format!("letter {letter_id} is not as it was: nothing written")));
    }
    Ok(())
}

/// Writes a character's progress, items, currencies and quests.
async fn write_character(
    tx: &mut sqlx::Transaction<'_, sqlx::MySql>,
    character_id: u64,
    save: &LogoutSave,
    online: bool,
) -> Result<(), DbError> {
    let p = &save.position;
    sqlx::query(
        "UPDATE `character` SET worldId = ?, worldZoneId = ?, locationX = ?, locationY = ?, locationZ = ?, \
             rotationX = ?, rotationY = ?, rotationZ = ?, timePlayedTotal = ?, timePlayedLevel = ?, isOnline = ?, \
             lastOnline = ?, totalXp = ?, restBonusXp = ? WHERE id = ?",
    )
    .bind(p.world_id)
    .bind(p.world_zone_id)
    .bind(p.location[0])
    .bind(p.location[1])
    .bind(p.location[2])
    .bind(p.rotation[0])
    .bind(p.rotation[1])
    .bind(p.rotation[2])
    .bind(save.time_played_total)
    .bind(save.time_played_level)
    .bind(online)
    .bind(save.last_online)
    .bind(save.total_xp)
    .bind(save.rest_bonus_xp)
    .bind(character_id)
    .execute(&mut **tx)
    .await?;
    for &(currency, amount) in &save.currencies {
        sqlx::query(
            "INSERT INTO character_currency (id, currencyId, amount) VALUES (?, ?, ?) \
                 ON DUPLICATE KEY UPDATE amount = VALUES(amount)",
        )
        .bind(character_id)
        .bind(currency)
        .bind(amount)
        .execute(&mut **tx)
        .await?;
    }
    // `QuestManager.Save`: a deleted quest takes its objectives along (the foreign key cascades).
    for &quest_id in &save.quests.deleted {
        sqlx::query("DELETE FROM character_quest WHERE id = ? AND questId = ?")
            .bind(character_id)
            .bind(quest_id)
            .execute(&mut **tx)
            .await?;
    }
    for quest in &save.quests.saved {
        sqlx::query(
            "INSERT INTO character_quest (id, questId, state, flags, timer, reset) VALUES (?, ?, ?, ?, ?, ?) \
                 ON DUPLICATE KEY UPDATE state = VALUES(state), flags = VALUES(flags), timer = VALUES(timer), \
                 reset = VALUES(reset)",
        )
        .bind(character_id)
        .bind(quest.quest_id)
        .bind(quest.state)
        .bind(quest.flags)
        .bind(quest.timer)
        .bind(quest.reset)
        .execute(&mut **tx)
        .await?;
        for &(index, progress) in &quest.objectives {
            sqlx::query(
                "INSERT INTO character_quest_objective (id, questId, `index`, progress) VALUES (?, ?, ?, ?) \
                     ON DUPLICATE KEY UPDATE progress = VALUES(progress)",
            )
            .bind(character_id)
            .bind(quest.quest_id)
            .bind(index)
            .bind(progress)
            .execute(&mut **tx)
            .await?;
        }
    }
    // The `Level` stat, created if the character has none yet.
    sqlx::query(
        "INSERT INTO character_stats (id, stat, value) VALUES (?, ?, ?) ON DUPLICATE KEY UPDATE value = VALUES(value)",
    )
    .bind(character_id)
    .bind(STAT_LEVEL)
    .bind(save.level as f32)
    .execute(&mut **tx)
    .await?;
    for &id in &save.items.deleted {
        sqlx::query("DELETE FROM item WHERE id = ? AND ownerId = ?")
            .bind(id)
            .bind(character_id)
            .execute(&mut **tx)
            .await?;
    }
    for item in &save.items.changed {
        sqlx::query(
            "UPDATE item SET location = ?, bagIndex = ?, stackCount = ?, charges = ?, durability = ?, \
                 expirationTimeLeft = ? WHERE id = ? AND ownerId = ?",
        )
        .bind(item.location)
        .bind(item.bag_index)
        .bind(item.stack_count)
        .bind(item.charges)
        .bind(item.durability)
        .bind(item.expiration_time_left)
        .bind(item.id)
        .bind(character_id)
        .execute(&mut **tx)
        .await?;
    }
    for item in &save.items.created {
        insert_item(tx, Some(character_id), item).await?;
    }
    Ok(())
}

/// An `item` row of a character, or of a letter.
async fn insert_item(
    tx: &mut sqlx::Transaction<'_, sqlx::MySql>,
    owner: Option<u64>,
    item: &NewItem,
) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO item (id, ownerId, itemId, location, bagIndex, stackCount, charges, durability, \
         expirationTimeLeft) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(item.id)
    .bind(owner)
    .bind(item.item_id)
    .bind(item.location)
    .bind(item.bag_index)
    .bind(item.stack_count)
    .bind(item.charges)
    .bind(item.durability)
    .bind(item.expiration_time_left)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// NexusForever's world database on MariaDB, read only.
#[derive(Debug, Clone)]
pub struct WorldDatabase {
    pool: MySqlPool,
}

impl WorldDatabase {
    /// Opens a connection pool. Fails if the database cannot be reached.
    pub async fn connect(config: &DatabaseConfig) -> Result<Self, DbError> {
        Ok(Self { pool: open_pool(config).await? })
    }

    pub fn pool(&self) -> &MySqlPool {
        &self.pool
    }

    /// Checks that the schema is NexusForever's world schema at the expected migration.
    pub async fn check_schema(&self) -> Result<SchemaStatus, DbError> {
        Ok(schema::check(&self.pool, schema::WORLD_MIGRATION).await?)
    }

    /// How many entities the maps spawn, all worlds together (those of public events left out).
    pub async fn entity_count(&self) -> Result<i64, DbError> {
        Ok(sqlx::query_scalar(
            "SELECT COUNT(*) FROM entity e WHERE NOT EXISTS (SELECT 1 FROM entity_event ev WHERE ev.id = e.id)",
        )
        .fetch_one(&self.pool)
        .await?)
    }
}

/// The `entity` columns of a spawn.
#[derive(sqlx::FromRow)]
#[sqlx(rename_all = "camelCase")]
struct EntityRow {
    id: u32,
    #[sqlx(rename = "type")]
    entity_type: u8,
    creature: u32,
    world: u16,
    area: u16,
    x: f32,
    y: f32,
    z: f32,
    rx: f32,
    ry: f32,
    rz: f32,
    display_info: u32,
    outfit_info: u16,
    faction1: u16,
    faction2: u16,
    quest_checklist_idx: u8,
    active_prop_id: u64,
    world_socket_id: u16,
    emote: Option<u16>,
    buy_price_multiplier: Option<f32>,
    sell_price_multiplier: Option<f32>,
}

#[derive(sqlx::FromRow)]
#[sqlx(rename_all = "camelCase")]
struct VendorItemRow {
    id: u32,
    index: u32,
    category_index: u32,
    item_id: u32,
    extra_cost1_type: u8,
    extra_cost1_quantity: u32,
    extra_cost1_item_or_currency_id: u32,
    extra_cost2_type: u8,
    extra_cost2_quantity: u32,
    extra_cost2_item_or_currency_id: u32,
}

#[derive(sqlx::FromRow)]
#[sqlx(rename_all = "camelCase")]
struct LootGroupRow {
    id: u64,
    parent_id: Option<u64>,
    probability: f32,
    min_count: u32,
    max_count: u32,
    condition_type: u8,
    condition: u32,
}

#[derive(sqlx::FromRow)]
#[sqlx(rename_all = "camelCase")]
struct LootItemRow {
    id: u64,
    #[sqlx(rename = "type")]
    item_type: u8,
    static_id: u32,
    probability: f32,
    min_count: u32,
    max_count: u32,
}

impl WorldStore for WorldDatabase {
    async fn entities(&self, world_id: u16) -> Result<Vec<WorldEntity>, DbError> {
        // `entity_emote` and `entity_vendor` are one-to-one with `entity` (NexusForever's model).
        let rows: Vec<EntityRow> = sqlx::query_as(
            "SELECT e.id, e.type, e.creature, e.world, e.area, e.x, e.y, e.z, e.rx, e.ry, e.rz, e.displayInfo, \
             e.outfitInfo, e.faction1, e.faction2, e.questChecklistIdx, e.activePropId, e.worldSocketId, \
             (SELECT MIN(m.emoteId) FROM entity_emote m WHERE m.id = e.id) AS emote, \
             v.buyPriceMultiplier, v.sellPriceMultiplier \
             FROM entity e LEFT JOIN entity_vendor v ON v.id = e.id \
             WHERE e.world = ? AND NOT EXISTS (SELECT 1 FROM entity_event ev WHERE ev.id = e.id) \
             ORDER BY e.id",
        )
        .bind(world_id)
        .fetch_all(&self.pool)
        .await?;
        let stats: Vec<(u32, u8, f32)> = sqlx::query_as(
            "SELECT s.id, s.stat, s.value FROM entity_stats s JOIN entity e ON e.id = s.id \
             WHERE e.world = ? ORDER BY s.id, s.stat",
        )
        .bind(world_id)
        .fetch_all(&self.pool)
        .await?;
        let mut by_entity: HashMap<u32, Vec<(u8, f32)>> = HashMap::new();
        for (id, stat, value) in stats {
            by_entity.entry(id).or_default().push((stat, value));
        }
        // A vendor's categories and items; NexusForever ignores those of entities without an `entity_vendor` row.
        let categories: Vec<(u32, u32, u32)> = sqlx::query_as(
            "SELECT c.id, c.`index`, c.localisedTextId FROM entity_vendor_category c JOIN entity e ON e.id = c.id \
             WHERE e.world = ? ORDER BY c.id, c.`index`",
        )
        .bind(world_id)
        .fetch_all(&self.pool)
        .await?;
        let mut categories_by_entity: HashMap<u32, Vec<VendorCategory>> = HashMap::new();
        for (id, index, localised_text_id) in categories {
            categories_by_entity.entry(id).or_default().push(VendorCategory { index, localised_text_id });
        }
        let items: Vec<VendorItemRow> = sqlx::query_as(
            "SELECT i.id, i.`index`, i.categoryIndex, i.itemId, i.extraCost1Type, i.extraCost1Quantity, \
             i.extraCost1ItemOrCurrencyId, i.extraCost2Type, i.extraCost2Quantity, i.extraCost2ItemOrCurrencyId \
             FROM entity_vendor_item i JOIN entity e ON e.id = i.id WHERE e.world = ? ORDER BY i.id, i.`index`",
        )
        .bind(world_id)
        .fetch_all(&self.pool)
        .await?;
        let mut items_by_entity: HashMap<u32, Vec<VendorItem>> = HashMap::new();
        for r in items {
            items_by_entity.entry(r.id).or_default().push(VendorItem {
                index: r.index,
                category_index: r.category_index,
                item_id: r.item_id,
                extra_costs: [
                    ExtraCost {
                        cost_type: r.extra_cost1_type,
                        quantity: r.extra_cost1_quantity,
                        item_or_currency_id: r.extra_cost1_item_or_currency_id,
                    },
                    ExtraCost {
                        cost_type: r.extra_cost2_type,
                        quantity: r.extra_cost2_quantity,
                        item_or_currency_id: r.extra_cost2_item_or_currency_id,
                    },
                ],
            });
        }
        Ok(rows
            .into_iter()
            .map(|r| WorldEntity {
                id: r.id,
                entity_type: r.entity_type,
                creature: r.creature,
                world: r.world,
                area: r.area,
                position: [r.x, r.y, r.z],
                rotation: [r.rx, r.ry, r.rz],
                display_info: r.display_info,
                outfit_info: r.outfit_info,
                faction1: r.faction1,
                faction2: r.faction2,
                quest_checklist_idx: r.quest_checklist_idx,
                active_prop_id: r.active_prop_id,
                world_socket_id: r.world_socket_id,
                stats: by_entity.remove(&r.id).unwrap_or_default(),
                emote: r.emote,
                vendor: r.buy_price_multiplier.zip(r.sell_price_multiplier).map(|(buy, sell)| Vendor {
                    buy_price_multiplier: buy,
                    sell_price_multiplier: sell,
                    categories: categories_by_entity.remove(&r.id).unwrap_or_default(),
                    items: items_by_entity.remove(&r.id).unwrap_or_default(),
                }),
            })
            .collect())
    }

    async fn loot(&self) -> Result<LootTables, DbError> {
        let groups: Vec<LootGroupRow> = sqlx::query_as(
            "SELECT id, parentId, probability, minCount, maxCount, conditionType, `condition` FROM loot_group \
             ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
        let items: Vec<LootItemRow> = sqlx::query_as(
            "SELECT id, type, staticId, probability, minCount, maxCount FROM loot_item ORDER BY id, type, staticId",
        )
        .fetch_all(&self.pool)
        .await?;
        let creatures: Vec<(u32, u64)> =
            sqlx::query_as("SELECT id, lootGroupId FROM entity_loot ORDER BY id, lootGroupId")
                .fetch_all(&self.pool)
                .await?;
        Ok(LootTables {
            groups: groups
                .into_iter()
                .map(|r| LootGroup {
                    id: r.id,
                    parent_id: r.parent_id,
                    probability: r.probability,
                    min_count: r.min_count,
                    max_count: r.max_count,
                    condition_type: r.condition_type,
                    condition: r.condition,
                })
                .collect(),
            items: items
                .into_iter()
                .map(|r| LootItem {
                    group_id: r.id,
                    item_type: r.item_type,
                    static_id: r.static_id,
                    probability: r.probability,
                    min_count: r.min_count,
                    max_count: r.max_count,
                })
                .collect(),
            creatures,
        })
    }
}

/// NexusForever's chat database (`nexus_forever_chat`) on MariaDB.
#[derive(Debug, Clone)]
pub struct ChatDatabase {
    pool: MySqlPool,
}

impl ChatDatabase {
    /// Opens a connection pool. Fails if the database cannot be reached.
    pub async fn connect(config: &DatabaseConfig) -> Result<Self, DbError> {
        Ok(Self { pool: open_pool(config).await? })
    }

    pub fn pool(&self) -> &MySqlPool {
        &self.pool
    }

    /// Checks that the schema is NexusForever's chat schema at the expected migration.
    pub async fn check_schema(&self) -> Result<SchemaStatus, DbError> {
        Ok(schema::check(&self.pool, schema::CHAT_MIGRATION).await?)
    }

    /// How many custom channels players made.
    pub async fn custom_channel_count(&self) -> Result<i64, DbError> {
        Ok(sqlx::query_scalar("SELECT COUNT(*) FROM chat_channel WHERE type = 18").fetch_one(&self.pool).await?)
    }
}

type ChannelRow = (u64, i32, Option<String>, Option<String>, Option<u8>, Option<u64>);

impl ChatStore for ChatDatabase {
    async fn chat_channels(&self) -> Result<Vec<ChatChannelRow>, DbError> {
        let channels: Vec<ChannelRow> = sqlx::query_as(
            "SELECT chatId, type, name, password, referenceType, referenceValue FROM chat_channel ORDER BY chatId",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut members: HashMap<u64, Vec<ChatMemberRow>> = HashMap::new();
        let rows: Vec<(u64, u64, u16, i32, Option<String>)> = sqlx::query_as(
            "SELECT m.chatId, m.characterId, m.realmId, m.flags, c.name FROM chat_channel_member m \
             LEFT JOIN `character` c ON c.characterId = m.characterId AND c.realmId = m.realmId \
             ORDER BY m.chatId, m.characterId, m.realmId",
        )
        .fetch_all(&self.pool)
        .await?;
        for (chat_id, character_id, realm_id, flags, name) in rows {
            members.entry(chat_id).or_default().push(ChatMemberRow {
                character: ChatCharacter { character_id, realm_id },
                flags: flags as u32,
                name: name.unwrap_or_default(),
            });
        }
        let owners: HashMap<u64, ChatCharacter> =
            sqlx::query_as::<_, (u64, u64, u16)>("SELECT chatId, characterId, realmId FROM chat_channel_owner")
                .fetch_all(&self.pool)
                .await?
                .into_iter()
                .map(|(chat_id, character_id, realm_id)| (chat_id, ChatCharacter { character_id, realm_id }))
                .collect();
        channels
            .into_iter()
            .map(|(chat_id, channel_type, name, password, reference_type, reference_value)| {
                let channel_type = u16::try_from(channel_type)
                    .map_err(|_| DbError::Integrity(format!("chat channel {chat_id} has type {channel_type}")))?;
                Ok(ChatChannelRow {
                    chat_id,
                    channel_type,
                    name,
                    password,
                    reference: reference_type.zip(reference_value),
                    owner: owners.get(&chat_id).copied(),
                    members: members.remove(&chat_id).unwrap_or_default(),
                })
            })
            .collect()
    }

    async fn realm_offline(&self, realm_id: u16) -> Result<(), DbError> {
        sqlx::query("UPDATE `character` SET isOnline = 0 WHERE realmId = ? AND isOnline <> 0")
            .bind(realm_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    async fn write(&self, write: &ChatWrite) -> Result<(), DbError> {
        let mut tx = self.pool.begin().await?;
        match write {
            ChatWrite::Character { character, name, realm_name, faction, online } => {
                sqlx::query(
                    "INSERT INTO `character` (characterId, realmId, realmName, name, faction, isOnline) \
                     VALUES (?, ?, ?, ?, ?, ?) ON DUPLICATE KEY UPDATE realmName = VALUES(realmName), \
                     name = VALUES(name), faction = VALUES(faction), isOnline = VALUES(isOnline)",
                )
                .bind(character.character_id)
                .bind(character.realm_id)
                .bind(realm_name)
                .bind(name)
                .bind(faction)
                .bind(online)
                .execute(&mut *tx)
                .await?;
            }
            ChatWrite::Offline { character } => {
                sqlx::query("UPDATE `character` SET isOnline = 0 WHERE characterId = ? AND realmId = ?")
                    .bind(character.character_id)
                    .bind(character.realm_id)
                    .execute(&mut *tx)
                    .await?;
            }
            ChatWrite::CreateChannel { chat_id, channel_type, name, password, reference } => {
                sqlx::query(
                    "INSERT INTO chat_channel (chatId, type, name, password, referenceType, referenceValue) \
                     VALUES (?, ?, ?, ?, ?, ?)",
                )
                .bind(chat_id)
                .bind(i32::from(*channel_type))
                .bind(name)
                .bind(password)
                .bind(reference.map(|(kind, _)| kind))
                .bind(reference.map(|(_, value)| value))
                .execute(&mut *tx)
                .await?;
            }
            ChatWrite::DeleteChannel { chat_id } => {
                // Members, their `character_chat_channel` rows and the owner go by foreign key cascade.
                sqlx::query("DELETE FROM chat_channel WHERE chatId = ?").bind(chat_id).execute(&mut *tx).await?;
            }
            ChatWrite::AddMember { chat_id, character, flags } => {
                sqlx::query(
                    "INSERT INTO chat_channel_member (chatId, characterId, realmId, flags) VALUES (?, ?, ?, ?)",
                )
                .bind(chat_id)
                .bind(character.character_id)
                .bind(character.realm_id)
                .bind(*flags as i32)
                .execute(&mut *tx)
                .await?;
                sqlx::query("INSERT INTO character_chat_channel (characterId, realmId, chatId) VALUES (?, ?, ?)")
                    .bind(character.character_id)
                    .bind(character.realm_id)
                    .bind(chat_id)
                    .execute(&mut *tx)
                    .await?;
            }
            ChatWrite::RemoveMember { chat_id, character } => {
                // `character_chat_channel` and the owner row go by foreign key cascade.
                sqlx::query("DELETE FROM chat_channel_member WHERE chatId = ? AND characterId = ? AND realmId = ?")
                    .bind(chat_id)
                    .bind(character.character_id)
                    .bind(character.realm_id)
                    .execute(&mut *tx)
                    .await?;
            }
            ChatWrite::SetFlags { chat_id, character, flags } => {
                sqlx::query(
                    "UPDATE chat_channel_member SET flags = ? WHERE chatId = ? AND characterId = ? AND realmId = ?",
                )
                .bind(*flags as i32)
                .bind(chat_id)
                .bind(character.character_id)
                .bind(character.realm_id)
                .execute(&mut *tx)
                .await?;
            }
            ChatWrite::SetOwner { chat_id, owner } => {
                sqlx::query("DELETE FROM chat_channel_owner WHERE chatId = ?").bind(chat_id).execute(&mut *tx).await?;
                if let Some(owner) = owner {
                    sqlx::query("INSERT INTO chat_channel_owner (chatId, characterId, realmId) VALUES (?, ?, ?)")
                        .bind(chat_id)
                        .bind(owner.character_id)
                        .bind(owner.realm_id)
                        .execute(&mut *tx)
                        .await?;
                }
            }
            ChatWrite::SetPassword { chat_id, password } => {
                sqlx::query("UPDATE chat_channel SET password = ? WHERE chatId = ?")
                    .bind(password)
                    .bind(chat_id)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }
}

/// NexusForever's friendship database (`nexus_forever_friendship`) on MariaDB.
#[derive(Debug, Clone)]
pub struct FriendDatabase {
    pool: MySqlPool,
}

impl FriendDatabase {
    /// Opens a connection pool. Fails if the database cannot be reached.
    pub async fn connect(config: &DatabaseConfig) -> Result<Self, DbError> {
        Ok(Self { pool: open_pool(config).await? })
    }

    pub fn pool(&self) -> &MySqlPool {
        &self.pool
    }

    /// Checks that the schema is NexusForever's friendship schema at the expected migration.
    pub async fn check_schema(&self) -> Result<SchemaStatus, DbError> {
        Ok(schema::check(&self.pool, schema::FRIENDSHIP_MIGRATION).await?)
    }

    /// How many friendships (friends, rivals and ignored characters) and account friendships there are.
    pub async fn friendship_counts(&self) -> Result<(i64, i64), DbError> {
        let characters = sqlx::query_scalar("SELECT COUNT(*) FROM friendship").fetch_one(&self.pool).await?;
        let accounts = sqlx::query_scalar("SELECT COUNT(*) FROM friendship_account").fetch_one(&self.pool).await?;
        Ok((characters, accounts))
    }
}

type FriendAccountTuple = (
    u32,
    Option<String>,
    Option<String>,
    Option<String>,
    i32,
    bool,
    bool,
    Option<u64>,
    Option<u16>,
    Option<NaiveDateTime>,
);
type FriendCharacterTuple =
    (u64, u16, Option<String>, Option<String>, u32, u8, u8, u8, u32, u16, u32, Option<NaiveDateTime>, Option<f32>);
/// A `friendship` row: id, inviter (character, realm), friend (character, realm), note, type.
type FriendshipTuple = (u64, u64, u16, u64, u16, Option<String>, i32);
/// A `friendship_invite` row: id, invitee (character, realm), inviter (character, realm), seen, note, expiration.
type FriendInviteTuple = (u64, u64, u16, u64, u16, bool, Option<String>, NaiveDateTime);

fn friend_character(character_id: u64, realm_id: u16) -> FriendCharacter {
    FriendCharacter { character_id, realm_id }
}

impl FriendStore for FriendDatabase {
    async fn friend_rows(&self) -> Result<FriendRows, DbError> {
        let accounts: Vec<FriendAccountTuple> = sqlx::query_as(
            "SELECT accountId, email, nickname, status, presence, blockAccountFriendRequests, \
             invitePrivilegesSuspended, activeCharacterId, activeRealmId, lastOnline FROM account ORDER BY accountId",
        )
        .fetch_all(&self.pool)
        .await?;
        let characters: Vec<FriendCharacterTuple> = sqlx::query_as(
            "SELECT c.characterId, c.realmId, c.realmName, c.name, c.AccountId, c.race, c.class, c.path, c.faction, \
             c.worldZoneId, c.worldId, c.lastOnline, s.value FROM `character` c \
             LEFT JOIN character_stat s ON s.characterId = c.characterId AND s.realmId = c.realmId AND s.stat = 10 \
             ORDER BY c.realmId, c.characterId",
        )
        .fetch_all(&self.pool)
        .await?;
        let friendships: Vec<FriendshipTuple> = sqlx::query_as(
            "SELECT id, inviterCharacterId, inviterRealmId, friendCharacterId, friendRealmId, note, type \
             FROM friendship ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
        let invites: Vec<FriendInviteTuple> = sqlx::query_as(
            "SELECT id, inviteeCharacterId, inviteeRealmId, inviterCharacterId, inviterRealmId, seen, note, expiration \
             FROM friendship_invite ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
        let account_friendships: Vec<(u64, u32, u32, Option<String>)> =
            sqlx::query_as("SELECT id, inviterAccountId, inviteeAccountId, note FROM friendship_account ORDER BY id")
                .fetch_all(&self.pool)
                .await?;
        let account_invites: Vec<(u64, u32, u32, bool, Option<String>, NaiveDateTime)> = sqlx::query_as(
            "SELECT id, inviteeAccountId, inviterAccountId, seen, note, expiration FROM friendship_account_invite \
             ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(FriendRows {
            accounts: accounts
                .into_iter()
                .map(
                    |(
                        account_id,
                        email,
                        nickname,
                        status,
                        presence,
                        block,
                        suspended,
                        active_id,
                        active_realm,
                        last,
                    )| {
                        FriendAccountRow {
                            account_id,
                            email,
                            nickname,
                            status,
                            presence: presence as u8,
                            block_requests: block,
                            invites_suspended: suspended,
                            active_character: active_id
                                .zip(active_realm)
                                .map(|(id, realm)| friend_character(id, realm)),
                            last_online: last,
                        }
                    },
                )
                .collect(),
            characters: characters
                .into_iter()
                .map(
                    |(
                        id,
                        realm,
                        realm_name,
                        name,
                        account_id,
                        race,
                        class,
                        path,
                        faction,
                        zone,
                        world,
                        last,
                        level,
                    )| {
                        FriendCharacterRow {
                            character: friend_character(id, realm),
                            realm_name,
                            name,
                            account_id,
                            race,
                            class,
                            path,
                            faction,
                            world_zone_id: zone,
                            world_id: world,
                            last_online: last,
                            level,
                        }
                    },
                )
                .collect(),
            friendships: friendships
                .into_iter()
                .map(|(id, inviter, inviter_realm, friend, friend_realm, note, friendship_type)| FriendshipRow {
                    id,
                    inviter: friend_character(inviter, inviter_realm),
                    friend: friend_character(friend, friend_realm),
                    note,
                    friendship_type,
                })
                .collect(),
            invites: invites
                .into_iter()
                .map(|(id, invitee, invitee_realm, inviter, inviter_realm, seen, note, expiration)| FriendInviteRow {
                    id,
                    invitee: friend_character(invitee, invitee_realm),
                    inviter: friend_character(inviter, inviter_realm),
                    seen,
                    note,
                    expiration,
                })
                .collect(),
            account_friendships: account_friendships
                .into_iter()
                .map(|(id, inviter, invitee, note)| AccountFriendshipRow { id, inviter, invitee, note })
                .collect(),
            account_invites: account_invites
                .into_iter()
                .map(|(id, invitee, inviter, seen, note, expiration)| AccountInviteRow {
                    id,
                    invitee,
                    inviter,
                    seen,
                    note,
                    expiration,
                })
                .collect(),
        })
    }

    async fn write(&self, write: &FriendWrite) -> Result<(), DbError> {
        let mut tx = self.pool.begin().await?;
        match write {
            FriendWrite::Account(a) => {
                // Not `ON DUPLICATE KEY UPDATE`: the email, nickname and active character are unique too, and a clash
                // there would update another account instead of failing.
                let exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM account WHERE accountId = ?")
                    .bind(a.account_id)
                    .fetch_one(&mut *tx)
                    .await?;
                let sql = if exists == 0 {
                    "INSERT INTO account (email, nickname, status, presence, blockAccountFriendRequests, \
                     invitePrivilegesSuspended, activeCharacterId, activeRealmId, lastOnline, accountId) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
                } else {
                    "UPDATE account SET email = ?, nickname = ?, status = ?, presence = ?, \
                     blockAccountFriendRequests = ?, invitePrivilegesSuspended = ?, activeCharacterId = ?, \
                     activeRealmId = ?, lastOnline = ? WHERE accountId = ?"
                };
                let active = a.active_character;
                sqlx::query(sql)
                    .bind(&a.email)
                    .bind(&a.nickname)
                    .bind(&a.status)
                    .bind(i32::from(a.presence))
                    .bind(a.block_requests)
                    .bind(a.invites_suspended)
                    .bind(active.map(|c| c.character_id))
                    .bind(active.map(|c| c.realm_id))
                    .bind(a.last_online)
                    .bind(a.account_id)
                    .execute(&mut *tx)
                    .await?;
            }
            FriendWrite::Character(c) => {
                sqlx::query(
                    "INSERT INTO `character` (characterId, realmId, realmName, name, AccountId, race, class, path, \
                     faction, worldZoneId, worldId, lastOnline) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
                     ON DUPLICATE KEY UPDATE realmName = VALUES(realmName), name = VALUES(name), \
                     AccountId = VALUES(AccountId), race = VALUES(race), class = VALUES(class), path = VALUES(path), \
                     faction = VALUES(faction), worldZoneId = VALUES(worldZoneId), worldId = VALUES(worldId), \
                     lastOnline = VALUES(lastOnline)",
                )
                .bind(c.character.character_id)
                .bind(c.character.realm_id)
                .bind(&c.realm_name)
                .bind(&c.name)
                .bind(c.account_id)
                .bind(c.race)
                .bind(c.class)
                .bind(c.path)
                .bind(c.faction)
                .bind(c.world_zone_id)
                .bind(c.world_id)
                .bind(c.last_online)
                .execute(&mut *tx)
                .await?;
                if let Some(level) = c.level {
                    sqlx::query(
                        "INSERT INTO character_stat (characterId, realmId, stat, value) VALUES (?, ?, 10, ?) \
                         ON DUPLICATE KEY UPDATE value = VALUES(value)",
                    )
                    .bind(c.character.character_id)
                    .bind(c.character.realm_id)
                    .bind(level)
                    .execute(&mut *tx)
                    .await?;
                }
            }
            FriendWrite::AddFriendship(f) => {
                sqlx::query(
                    "INSERT INTO friendship (id, inviterCharacterId, inviterRealmId, friendCharacterId, friendRealmId, \
                     note, type) VALUES (?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(f.id)
                .bind(f.inviter.character_id)
                .bind(f.inviter.realm_id)
                .bind(f.friend.character_id)
                .bind(f.friend.realm_id)
                .bind(&f.note)
                .bind(f.friendship_type)
                .execute(&mut *tx)
                .await?;
                for (sql, owner) in [
                    ("INSERT INTO character_friend (characterId, realmId, friendId) VALUES (?, ?, ?)", f.inviter),
                    (
                        "INSERT INTO character_friend_inverse (characterId, realmId, friendId) VALUES (?, ?, ?)",
                        f.friend,
                    ),
                ] {
                    sqlx::query(sql).bind(owner.character_id).bind(owner.realm_id).bind(f.id).execute(&mut *tx).await?;
                }
            }
            FriendWrite::SetFriendship { id, note, friendship_type } => {
                sqlx::query("UPDATE friendship SET note = ?, type = ? WHERE id = ?")
                    .bind(note)
                    .bind(friendship_type)
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
            // The links go with the row (`ON DELETE CASCADE`).
            FriendWrite::RemoveFriendship { id } => {
                sqlx::query("DELETE FROM friendship WHERE id = ?").bind(id).execute(&mut *tx).await?;
            }
            FriendWrite::AddInvite(i) => {
                sqlx::query(
                    "INSERT INTO friendship_invite (id, inviteeCharacterId, inviteeRealmId, inviterCharacterId, \
                     inviterRealmId, seen, note, expiration) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(i.id)
                .bind(i.invitee.character_id)
                .bind(i.invitee.realm_id)
                .bind(i.inviter.character_id)
                .bind(i.inviter.realm_id)
                .bind(i.seen)
                .bind(&i.note)
                .bind(i.expiration)
                .execute(&mut *tx)
                .await?;
                for (sql, owner) in [
                    (
                        "INSERT INTO character_friend_invite (characterId, realmId, friendInviteId) VALUES (?, ?, ?)",
                        i.invitee,
                    ),
                    (
                        "INSERT INTO character_friend_invite_pending (characterId, realmId, friendInviteId) VALUES (?, ?, ?)",
                        i.inviter,
                    ),
                ] {
                    sqlx::query(sql).bind(owner.character_id).bind(owner.realm_id).bind(i.id).execute(&mut *tx).await?;
                }
            }
            FriendWrite::SeenInvite { id } => {
                sqlx::query("UPDATE friendship_invite SET seen = 1 WHERE id = ?").bind(id).execute(&mut *tx).await?;
            }
            FriendWrite::RemoveInvite { id } => {
                sqlx::query("DELETE FROM friendship_invite WHERE id = ?").bind(id).execute(&mut *tx).await?;
            }
            FriendWrite::AddAccountFriendship(f) => {
                sqlx::query(
                    "INSERT INTO friendship_account (id, inviterAccountId, inviteeAccountId, note) VALUES (?, ?, ?, ?)",
                )
                .bind(f.id)
                .bind(f.inviter)
                .bind(f.invitee)
                .bind(&f.note)
                .execute(&mut *tx)
                .await?;
                for (sql, owner) in [
                    ("INSERT INTO account_friend (accountId, friendAccountId) VALUES (?, ?)", f.inviter),
                    ("INSERT INTO account_friend_inverse (accountId, friendAccountId) VALUES (?, ?)", f.invitee),
                ] {
                    sqlx::query(sql).bind(owner).bind(f.id).execute(&mut *tx).await?;
                }
            }
            FriendWrite::SetAccountFriendshipNote { id, note } => {
                sqlx::query("UPDATE friendship_account SET note = ? WHERE id = ?")
                    .bind(note)
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
            FriendWrite::RemoveAccountFriendship { id } => {
                sqlx::query("DELETE FROM friendship_account WHERE id = ?").bind(id).execute(&mut *tx).await?;
            }
            FriendWrite::AddAccountInvite(i) => {
                sqlx::query(
                    "INSERT INTO friendship_account_invite (id, inviteeAccountId, inviterAccountId, seen, note, \
                     expiration) VALUES (?, ?, ?, ?, ?, ?)",
                )
                .bind(i.id)
                .bind(i.invitee)
                .bind(i.inviter)
                .bind(i.seen)
                .bind(&i.note)
                .bind(i.expiration)
                .execute(&mut *tx)
                .await?;
                for (sql, owner) in [
                    ("INSERT INTO account_friend_invite (accountId, friendAccountInviteId) VALUES (?, ?)", i.invitee),
                    (
                        "INSERT INTO account_friend_invite_pending (accountId, friendAccountInviteId) VALUES (?, ?)",
                        i.inviter,
                    ),
                ] {
                    sqlx::query(sql).bind(owner).bind(i.id).execute(&mut *tx).await?;
                }
            }
            FriendWrite::SeenAccountInvite { id } => {
                sqlx::query("UPDATE friendship_account_invite SET seen = 1 WHERE id = ?")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
            FriendWrite::RemoveAccountInvite { id } => {
                sqlx::query("DELETE FROM friendship_account_invite WHERE id = ?").bind(id).execute(&mut *tx).await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }
}

/// NexusForever's group database (`nexus_forever_group`).
#[derive(Debug, Clone)]
pub struct GroupDatabase {
    pool: MySqlPool,
}

impl GroupDatabase {
    /// Opens a connection pool. Fails if the database cannot be reached.
    pub async fn connect(config: &DatabaseConfig) -> Result<Self, DbError> {
        Ok(Self { pool: open_pool(config).await? })
    }

    pub fn pool(&self) -> &MySqlPool {
        &self.pool
    }

    /// Checks that the schema is NexusForever's group schema at the expected migration.
    pub async fn check_schema(&self) -> Result<SchemaStatus, DbError> {
        Ok(schema::check(&self.pool, schema::GROUP_MIGRATION).await?)
    }

    /// How many groups and group members there are.
    pub async fn group_counts(&self) -> Result<(i64, i64), DbError> {
        let groups = sqlx::query_scalar("SELECT COUNT(*) FROM `group`").fetch_one(&self.pool).await?;
        let members = sqlx::query_scalar("SELECT COUNT(*) FROM group_member").fetch_one(&self.pool).await?;
        Ok((groups, members))
    }
}

/// A group database `character` row.
type GroupCharacterTuple = (u64, u16, String, String, u8, u8, u8, u8, u32, u16, u16, u32, f32, f32, f32);
/// A `group` row: id, flags, the four loot rules and the match.
type GroupTuple = (u64, u32, u8, u8, u8, u8, Option<String>);

impl GroupStore for GroupDatabase {
    async fn group_rows(&self) -> Result<GroupRows, DbError> {
        let characters: Vec<GroupCharacterTuple> = sqlx::query_as(
            "SELECT characterId, realmId, realmName, name, sex, race, class, path, faction, currentRealm, worldZoneId, \
             mapId, positionX, positionY, positionZ FROM `character` ORDER BY realmId, characterId",
        )
        .fetch_all(&self.pool)
        .await?;
        let stats: Vec<(u64, u16, u8, f32)> =
            sqlx::query_as("SELECT characterId, realmId, stat, value FROM character_stat ORDER BY stat")
                .fetch_all(&self.pool)
                .await?;
        let properties: Vec<(u64, u16, u8, f32)> =
            sqlx::query_as("SELECT characterId, realmId, property, value FROM character_property ORDER BY property")
                .fetch_all(&self.pool)
                .await?;
        let groups: Vec<GroupTuple> = sqlx::query_as(
            "SELECT groupId, flags, lootRule, lootRuleThreshold, lootThreshold, lootRuleHarvest, `match` FROM `group` \
             ORDER BY groupId",
        )
        .fetch_all(&self.pool)
        .await?;
        let members: Vec<(u64, u64, u16, u32, u32)> = sqlx::query_as(
            "SELECT groupId, characterId, realmId, `index`, flags FROM group_member ORDER BY groupId, `index`",
        )
        .fetch_all(&self.pool)
        .await?;
        let leaders: Vec<(u64, u64, u16)> =
            sqlx::query_as("SELECT groupId, characterId, realmId FROM group_leader").fetch_all(&self.pool).await?;
        let markers: Vec<(u64, i32, u32)> =
            sqlx::query_as("SELECT groupId, marker, unitId FROM group_marker ORDER BY groupId, marker")
                .fetch_all(&self.pool)
                .await?;

        let key = |character_id, realm_id| GroupCharacter { character_id, realm_id };
        let mut characters: Vec<GroupCharacterRow> = characters
            .into_iter()
            .map(|(id, realm, realm_name, name, sex, race, class, path, faction, current, zone, map, x, y, z)| {
                GroupCharacterRow {
                    character: key(id, realm),
                    realm_name,
                    name,
                    sex,
                    race,
                    class,
                    path,
                    faction,
                    current_realm: current,
                    world_zone_id: zone,
                    map_id: map,
                    position: [x, y, z],
                    stats: Vec::new(),
                    properties: Vec::new(),
                }
            })
            .collect();
        let mut index: HashMap<GroupCharacter, usize> =
            characters.iter().enumerate().map(|(i, c)| (c.character, i)).collect();
        for (id, realm, stat, value) in stats {
            if let Some(&i) = index.get(&key(id, realm)) {
                characters[i].stats.push((stat, value));
            }
        }
        for (id, realm, property, value) in properties {
            if let Some(&i) = index.get(&key(id, realm)) {
                characters[i].properties.push((property, value));
            }
        }
        index.clear();

        let mut groups: Vec<GroupRow> = groups
            .into_iter()
            .map(|(group_id, flags, loot_rule, loot_rule_threshold, loot_threshold, loot_rule_harvest, matched)| {
                GroupRow {
                    settings: GroupSettings {
                        group_id,
                        flags,
                        loot_rule,
                        loot_rule_threshold,
                        loot_threshold,
                        loot_rule_harvest,
                    },
                    in_match: matched.is_some(),
                    ..Default::default()
                }
            })
            .collect();
        let at: HashMap<u64, usize> = groups.iter().enumerate().map(|(i, g)| (g.settings.group_id, i)).collect();
        for (group_id, id, realm, member_index, flags) in members {
            if let Some(&i) = at.get(&group_id) {
                groups[i].members.push(GroupMemberRow { character: key(id, realm), index: member_index, flags });
            }
        }
        for (group_id, id, realm) in leaders {
            if let Some(&i) = at.get(&group_id) {
                groups[i].leader = Some(key(id, realm));
            }
        }
        for (group_id, marker, unit_id) in markers {
            if let Some(&i) = at.get(&group_id) {
                groups[i].markers.push((marker, unit_id));
            }
        }
        Ok(GroupRows { characters, groups })
    }

    async fn write(&self, write: &GroupWrite) -> Result<(), DbError> {
        let mut tx = self.pool.begin().await?;
        match write {
            GroupWrite::Character(c) => {
                sqlx::query(
                    "INSERT INTO `character` (characterId, realmId, realmName, name, sex, race, class, path, faction, \
                     currentRealm, worldZoneId, mapId, positionX, positionY, positionZ) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
                     ON DUPLICATE KEY UPDATE realmName = VALUES(realmName), name = VALUES(name), sex = VALUES(sex), \
                     race = VALUES(race), class = VALUES(class), path = VALUES(path), faction = VALUES(faction), \
                     currentRealm = VALUES(currentRealm), worldZoneId = VALUES(worldZoneId), mapId = VALUES(mapId), \
                     positionX = VALUES(positionX), positionY = VALUES(positionY), positionZ = VALUES(positionZ)",
                )
                .bind(c.character.character_id)
                .bind(c.character.realm_id)
                .bind(&c.realm_name)
                .bind(&c.name)
                .bind(c.sex)
                .bind(c.race)
                .bind(c.class)
                .bind(c.path)
                .bind(c.faction)
                .bind(c.current_realm)
                .bind(c.world_zone_id)
                .bind(c.map_id)
                .bind(c.position[0])
                .bind(c.position[1])
                .bind(c.position[2])
                .execute(&mut *tx)
                .await?;
                for &(stat, value) in &c.stats {
                    sqlx::query(
                        "INSERT INTO character_stat (characterId, realmId, stat, value) VALUES (?, ?, ?, ?) \
                         ON DUPLICATE KEY UPDATE value = VALUES(value)",
                    )
                    .bind(c.character.character_id)
                    .bind(c.character.realm_id)
                    .bind(stat)
                    .bind(value)
                    .execute(&mut *tx)
                    .await?;
                }
                for &(property, value) in &c.properties {
                    sqlx::query(
                        "INSERT INTO character_property (characterId, realmId, property, value) VALUES (?, ?, ?, ?) \
                         ON DUPLICATE KEY UPDATE value = VALUES(value)",
                    )
                    .bind(c.character.character_id)
                    .bind(c.character.realm_id)
                    .bind(property)
                    .bind(value)
                    .execute(&mut *tx)
                    .await?;
                }
            }
            GroupWrite::AddGroup(g) => {
                sqlx::query(
                    "INSERT INTO `group` (flags, lootRule, lootRuleThreshold, lootThreshold, lootRuleHarvest, groupId) \
                     VALUES (?, ?, ?, ?, ?, ?)",
                )
                .bind(g.flags)
                .bind(g.loot_rule)
                .bind(g.loot_rule_threshold)
                .bind(g.loot_threshold)
                .bind(g.loot_rule_harvest)
                .bind(g.group_id)
                .execute(&mut *tx)
                .await?;
            }
            GroupWrite::SetGroup(g) => {
                sqlx::query(
                    "UPDATE `group` SET flags = ?, lootRule = ?, lootRuleThreshold = ?, lootThreshold = ?, \
                     lootRuleHarvest = ? WHERE groupId = ?",
                )
                .bind(g.flags)
                .bind(g.loot_rule)
                .bind(g.loot_rule_threshold)
                .bind(g.loot_threshold)
                .bind(g.loot_rule_harvest)
                .bind(g.group_id)
                .execute(&mut *tx)
                .await?;
            }
            GroupWrite::RemoveGroup { group_id } => {
                sqlx::query("DELETE FROM `group` WHERE groupId = ?").bind(group_id).execute(&mut *tx).await?;
            }
            GroupWrite::AddMember { group_id, member } => {
                sqlx::query(
                    "INSERT INTO group_member (groupId, characterId, realmId, `index`, flags, positionDirty) \
                     VALUES (?, ?, ?, ?, ?, 0)",
                )
                .bind(group_id)
                .bind(member.character.character_id)
                .bind(member.character.realm_id)
                .bind(member.index)
                .bind(member.flags)
                .execute(&mut *tx)
                .await?;
                sqlx::query("INSERT INTO character_group (characterId, realmId, groupId, `index`) VALUES (?, ?, ?, 0)")
                    .bind(member.character.character_id)
                    .bind(member.character.realm_id)
                    .bind(group_id)
                    .execute(&mut *tx)
                    .await?;
            }
            GroupWrite::SetMemberFlags { group_id, character, flags } => {
                sqlx::query("UPDATE group_member SET flags = ? WHERE groupId = ? AND characterId = ? AND realmId = ?")
                    .bind(flags)
                    .bind(group_id)
                    .bind(character.character_id)
                    .bind(character.realm_id)
                    .execute(&mut *tx)
                    .await?;
            }
            GroupWrite::RemoveMember { group_id, character } => {
                // The member's `character_group` link, and the group's `group_leader` row if it led, go with it.
                sqlx::query("DELETE FROM group_member WHERE groupId = ? AND characterId = ? AND realmId = ?")
                    .bind(group_id)
                    .bind(character.character_id)
                    .bind(character.realm_id)
                    .execute(&mut *tx)
                    .await?;
            }
            GroupWrite::SetLeader { group_id, leader } => {
                sqlx::query(
                    "INSERT INTO group_leader (groupId, characterId, realmId) VALUES (?, ?, ?) \
                     ON DUPLICATE KEY UPDATE characterId = VALUES(characterId), realmId = VALUES(realmId)",
                )
                .bind(group_id)
                .bind(leader.character_id)
                .bind(leader.realm_id)
                .execute(&mut *tx)
                .await?;
            }
            GroupWrite::SetMarker { group_id, marker, unit_id } => {
                // Not `ON DUPLICATE KEY UPDATE`: the unit is unique in the group too, and a clash there would update
                // the other marker instead of failing.
                let exists: i64 =
                    sqlx::query_scalar("SELECT COUNT(*) FROM group_marker WHERE groupId = ? AND marker = ?")
                        .bind(group_id)
                        .bind(marker)
                        .fetch_one(&mut *tx)
                        .await?;
                let sql = if exists == 0 {
                    "INSERT INTO group_marker (unitId, groupId, marker) VALUES (?, ?, ?)"
                } else {
                    "UPDATE group_marker SET unitId = ? WHERE groupId = ? AND marker = ?"
                };
                sqlx::query(sql).bind(unit_id).bind(group_id).bind(marker).execute(&mut *tx).await?;
            }
            GroupWrite::RemoveMarker { group_id, marker } => {
                sqlx::query("DELETE FROM group_marker WHERE groupId = ? AND marker = ?")
                    .bind(group_id)
                    .bind(marker)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }
}

impl CharacterDatabase {
    /// How many live guilds there are, and members of them.
    pub async fn guild_counts(&self) -> Result<(i64, i64), DbError> {
        let guilds =
            sqlx::query_scalar("SELECT COUNT(*) FROM guild WHERE deleteTime IS NULL").fetch_one(&self.pool).await?;
        let members = sqlx::query_scalar(
            "SELECT COUNT(*) FROM guild_member m JOIN guild g ON g.id = m.id WHERE g.deleteTime IS NULL",
        )
        .fetch_one(&self.pool)
        .await?;
        Ok((guilds, members))
    }
}

/// A `guild` row: id, type, name, flags, leader and creation time.
type GuildTuple = (u64, u8, Option<String>, u32, Option<u64>, NaiveDateTime);
/// A `guild_rank` row.
type GuildRankTuple = (u64, u8, Option<String>, u32, u64, u64, u64);
/// A `guild_guild_data` row.
type GuildDataTuple = (u64, Option<String>, Option<String>, u16, u16, u16);
/// A guild member's `character` row, with its `Level` stat.
type GuildCharacterTuple = (u64, Option<String>, u8, u8, u32, u16, u8, Option<NaiveDateTime>, Option<u64>, Option<f32>);

impl GuildStore for CharacterDatabase {
    async fn guild_rows(&self) -> Result<GuildRows, DbError> {
        let guilds: Vec<GuildTuple> = sqlx::query_as(
            "SELECT id, type, name, flags, leaderId, createTime FROM guild WHERE deleteTime IS NULL ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
        let max_guild_id: u64 = sqlx::query_scalar("SELECT CAST(COALESCE(MAX(id), 0) AS UNSIGNED) FROM guild")
            .fetch_one(&self.pool)
            .await?;
        let ranks: Vec<GuildRankTuple> = sqlx::query_as(
            "SELECT r.id, r.`index`, r.name, r.permission, r.bankWithdrawPermission, r.moneyWithdrawalLimit, \
             r.repairLimit FROM guild_rank r JOIN guild g ON g.id = r.id WHERE g.deleteTime IS NULL \
             ORDER BY r.id, r.`index`",
        )
        .fetch_all(&self.pool)
        .await?;
        let members: Vec<(u64, u64, u8, Option<String>, i32)> = sqlx::query_as(
            "SELECT m.id, m.characterId, m.`rank`, m.note, m.communityPlotReservation FROM guild_member m \
             JOIN guild g ON g.id = m.id WHERE g.deleteTime IS NULL ORDER BY m.id, m.characterId",
        )
        .fetch_all(&self.pool)
        .await?;
        let data: Vec<GuildDataTuple> = sqlx::query_as(
            "SELECT d.id, d.motd, d.additionalInfo, d.backgroundIconPartId, d.foregroundIconPartId, \
             d.scanLinesPartId FROM guild_guild_data d JOIN guild g ON g.id = d.id WHERE g.deleteTime IS NULL",
        )
        .fetch_all(&self.pool)
        .await?;
        let characters: Vec<GuildCharacterTuple> = sqlx::query_as(
            "SELECT c.id, c.name, c.sex, c.class, c.activePath, c.factionId, c.level, c.lastOnline, c.guildAffiliation, s.value \
             FROM `character` c LEFT JOIN character_stats s ON s.id = c.id AND s.stat = 10 \
             WHERE c.deleteTime IS NULL AND (c.guildAffiliation IS NOT NULL OR c.id IN \
             (SELECT m.characterId FROM guild_member m JOIN guild g ON g.id = m.id WHERE g.deleteTime IS NULL)) \
             ORDER BY c.id",
        )
        .fetch_all(&self.pool)
        .await?;

        let mut guilds: Vec<GuildRow> = guilds
            .into_iter()
            .map(|(id, guild_type, name, flags, leader_id, create_time)| GuildRow {
                id,
                guild_type,
                name: name.unwrap_or_default(),
                flags,
                leader_id,
                create_time,
                ..Default::default()
            })
            .collect();
        let at: HashMap<u64, usize> = guilds.iter().enumerate().map(|(i, g)| (g.id, i)).collect();
        for (id, index, name, permission, bank, money, repair) in ranks {
            if let Some(&i) = at.get(&id) {
                guilds[i].ranks.push(GuildRankRow {
                    index,
                    name: name.unwrap_or_default(),
                    permission,
                    bank_withdraw_permission: bank,
                    money_withdrawal_limit: money,
                    repair_limit: repair,
                });
            }
        }
        for (id, character_id, rank, note, plot) in members {
            if let Some(&i) = at.get(&id) {
                guilds[i].members.push(GuildMemberRow {
                    character_id,
                    rank,
                    note: note.unwrap_or_default(),
                    community_plot_reservation: plot,
                });
            }
        }
        for (id, motd, info, background, foreground, scan_lines) in data {
            if let Some(&i) = at.get(&id) {
                guilds[i].data = Some(GuildDataRow {
                    message_of_the_day: motd.unwrap_or_default(),
                    additional_info: info.unwrap_or_default(),
                    background_icon_part_id: background,
                    foreground_icon_part_id: foreground,
                    scan_lines_part_id: scan_lines,
                });
            }
        }
        let characters = characters
            .into_iter()
            .map(|(character_id, name, sex, class, path, faction, level, last_online, guild_affiliation, stat)| {
                GuildCharacterRow {
                    character_id,
                    name: name.unwrap_or_default(),
                    sex,
                    class,
                    path: path as u8,
                    faction,
                    level: stat.map_or(level, |value| value as u8),
                    last_online,
                    guild_affiliation,
                }
            })
            .collect();
        Ok(GuildRows { guilds, max_guild_id, characters })
    }

    async fn write(&self, write: &GuildWrite) -> Result<(), DbError> {
        let mut tx = self.pool.begin().await?;
        match write {
            GuildWrite::AddGuild(guild) => {
                sqlx::query(
                    "INSERT INTO guild (id, type, name, flags, leaderId, createTime) VALUES (?, ?, ?, ?, ?, ?)",
                )
                .bind(guild.id)
                .bind(guild.guild_type)
                .bind(&guild.name)
                .bind(guild.flags)
                .bind(guild.leader_id)
                .bind(guild.create_time)
                .execute(&mut *tx)
                .await?;
                if let Some(data) = &guild.data {
                    sqlx::query(
                        "INSERT INTO guild_guild_data (id, motd, additionalInfo, backgroundIconPartId, \
                         foregroundIconPartId, scanLinesPartId) VALUES (?, ?, ?, ?, ?, ?)",
                    )
                    .bind(guild.id)
                    .bind(&data.message_of_the_day)
                    .bind(&data.additional_info)
                    .bind(data.background_icon_part_id)
                    .bind(data.foreground_icon_part_id)
                    .bind(data.scan_lines_part_id)
                    .execute(&mut *tx)
                    .await?;
                }
                for rank in &guild.ranks {
                    set_guild_rank(&mut tx, guild.id, rank).await?;
                }
                for member in &guild.members {
                    set_guild_member(&mut tx, guild.id, member).await?;
                }
            }
            GuildWrite::DeleteGuild { id, delete_time } => {
                sqlx::query(
                    "UPDATE guild SET deleteTime = ?, originalName = name, name = NULL, \
                     originalLeaderId = leaderId, leaderId = NULL WHERE id = ? AND deleteTime IS NULL",
                )
                .bind(delete_time)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            }
            GuildWrite::SetLeader { id, leader_id } => {
                sqlx::query("UPDATE guild SET leaderId = ? WHERE id = ?")
                    .bind(leader_id)
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
            GuildWrite::SetFlags { id, flags } => {
                sqlx::query("UPDATE guild SET flags = ? WHERE id = ?").bind(flags).bind(id).execute(&mut *tx).await?;
            }
            GuildWrite::SetMessageOfTheDay { id, message } => {
                sqlx::query("UPDATE guild_guild_data SET motd = ? WHERE id = ?")
                    .bind(message)
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
            GuildWrite::SetAdditionalInfo { id, info } => {
                sqlx::query("UPDATE guild_guild_data SET additionalInfo = ? WHERE id = ?")
                    .bind(info)
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
            GuildWrite::SetRank { id, rank } => set_guild_rank(&mut tx, *id, rank).await?,
            GuildWrite::RemoveRank { id, index } => {
                sqlx::query("DELETE FROM guild_rank WHERE id = ? AND `index` = ?")
                    .bind(id)
                    .bind(index)
                    .execute(&mut *tx)
                    .await?;
            }
            GuildWrite::SetMember { id, member } => set_guild_member(&mut tx, *id, member).await?,
            GuildWrite::RemoveMember { id, character_id } => {
                sqlx::query("DELETE FROM guild_member WHERE id = ? AND characterId = ?")
                    .bind(id)
                    .bind(character_id)
                    .execute(&mut *tx)
                    .await?;
            }
            GuildWrite::SetAffiliation { character_id, guild_id } => {
                sqlx::query("UPDATE `character` SET guildAffiliation = ? WHERE id = ?")
                    .bind(guild_id)
                    .bind(character_id)
                    .execute(&mut *tx)
                    .await?;
            }
            GuildWrite::SetCharacterFlags { character_id, flags } => {
                sqlx::query("UPDATE `character` SET flags = ? WHERE id = ?")
                    .bind(flags)
                    .bind(character_id)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }
}

async fn set_guild_rank(tx: &mut MySqlConnection, id: u64, rank: &GuildRankRow) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO guild_rank (id, `index`, name, permission, bankWithdrawPermission, moneyWithdrawalLimit, \
         repairLimit) VALUES (?, ?, ?, ?, ?, ?, ?) ON DUPLICATE KEY UPDATE name = VALUES(name), \
         permission = VALUES(permission), bankWithdrawPermission = VALUES(bankWithdrawPermission), \
         moneyWithdrawalLimit = VALUES(moneyWithdrawalLimit), repairLimit = VALUES(repairLimit)",
    )
    .bind(id)
    .bind(rank.index)
    .bind(&rank.name)
    .bind(rank.permission)
    .bind(rank.bank_withdraw_permission)
    .bind(rank.money_withdrawal_limit)
    .bind(rank.repair_limit)
    .execute(tx)
    .await?;
    Ok(())
}

async fn set_guild_member(tx: &mut MySqlConnection, id: u64, member: &GuildMemberRow) -> Result<(), DbError> {
    sqlx::query(
        "INSERT INTO guild_member (id, characterId, `rank`, note, communityPlotReservation) VALUES (?, ?, ?, ?, ?) \
         ON DUPLICATE KEY UPDATE `rank` = VALUES(`rank`), note = VALUES(note), \
         communityPlotReservation = VALUES(communityPlotReservation)",
    )
    .bind(id)
    .bind(member.character_id)
    .bind(member.rank)
    .bind(&member.note)
    .bind(member.community_plot_reservation)
    .execute(tx)
    .await?;
    Ok(())
}
