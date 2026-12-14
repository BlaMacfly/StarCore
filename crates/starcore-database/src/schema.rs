//! The NexusForever schema versions StarCore was written against.
//!
//! Each database records the EF Core migrations applied to it in `__EFMigrationsHistory`. StarCore reads that table
//! (never writes it) to make sure the schema is the one its queries expect.

use sqlx::MySqlPool;

/// Latest migration of NexusForever's auth database at commit 65773cff (`game_rework`).
pub const AUTH_MIGRATION: &str = "20241129224234_AccountExternalReferenceMultiple";
/// Latest migration of the character database at the same commit.
pub const CHARACTER_MIGRATION: &str = "20260726061619_StatData";
/// Latest migration of the world database at the same commit.
pub const WORLD_MIGRATION: &str = "20261006101007_LootTableGenerationUpdates";
/// Latest migration of the chat database (NexusForever's chat server) at the same commit.
pub const CHAT_MIGRATION: &str = "20250804092512_HelloWorld";
/// Latest migration of the friendship database (NexusForever's friendship server) at the same commit.
pub const FRIENDSHIP_MIGRATION: &str = "20260508031521_HelloWorld";
/// Latest migration of the group database (NexusForever's group server) at the same commit.
pub const GROUP_MIGRATION: &str = "20250713123550_HelloWorld";

/// Result of a schema check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaStatus {
    /// The expected migration is the latest one applied.
    Expected,
    /// The expected migration is applied, followed by newer ones StarCore does not know (NexusForever was updated):
    /// usually harmless, worth a warning.
    Newer { latest: String },
    /// The expected migration is missing: the schema is too old (or not NexusForever's).
    Missing { latest: Option<String> },
}

/// Compares the migrations applied to a database with the one StarCore expects.
pub async fn check(pool: &MySqlPool, expected: &str) -> Result<SchemaStatus, sqlx::Error> {
    let applied: Option<(String,)> =
        sqlx::query_as("SELECT MigrationId FROM __EFMigrationsHistory WHERE MigrationId = ?")
            .bind(expected)
            .fetch_optional(pool)
            .await?;
    let latest: Option<(String,)> =
        sqlx::query_as("SELECT MigrationId FROM __EFMigrationsHistory ORDER BY MigrationId DESC LIMIT 1")
            .fetch_optional(pool)
            .await?;
    let latest = latest.map(|(id,)| id);
    Ok(match (applied, latest) {
        (None, latest) => SchemaStatus::Missing { latest },
        (Some(_), Some(latest)) if latest != expected => SchemaStatus::Newer { latest },
        _ => SchemaStatus::Expected,
    })
}
