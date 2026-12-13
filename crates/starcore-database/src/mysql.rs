//! MariaDB implementation of the auth database, on NexusForever's `nexus_forever_auth` schema.

use crate::model::{Account, AccountSummary, Realm, RealmMessageRow, Suspension};
use crate::schema::{self, SchemaStatus};
use crate::{AuthStore, DatabaseConfig, DbError};
use chrono::NaiveDateTime;
use sqlx::Connection;
use sqlx::mysql::{MySqlConnection, MySqlPool, MySqlPoolOptions};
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

impl AuthDatabase {
    /// Opens a connection pool. Fails if the database cannot be reached.
    pub async fn connect(config: &DatabaseConfig) -> Result<Self, DbError> {
        let options = config.connect_options();
        // One plain connection first: when the server is down or refuses the login, the pool would only report a
        // timeout and hide the reason.
        MySqlConnection::connect_with(&options).await?.close().await?;
        let pool = MySqlPoolOptions::new()
            .max_connections(config.max_connections)
            .acquire_timeout(Duration::from_secs(10))
            .connect_with(options)
            .await?;
        Ok(Self { pool })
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
}
