//! Character deletion (NexusForever's `CharacterDeleteHandler`).
//!
//! A character is refused deletion while mail addressed to it holds attachments, or while it leads a guild (the
//! answer then carries the number of guilds it leads). Deletion keeps the row: `deleteTime` is set and the name moves
//! to `originalName`, which frees it for new characters.
//!
//! Not ported: NexusForever also drops the character's residence from its in-memory housing registry; StarCore has
//! no housing yet. Deliberate difference: a database error is answered with `DeleteFailed` (NexusForever sends
//! nothing).

use crate::session::World;
use chrono::Utc;
use starcore_database::{AuthStore, CharacterStore, DbError};
use starcore_protocol::messages::world::{CharacterModifyResult, ServerCharacterDeleteResult};

/// Handles a `ClientCharacterDelete`; the answer is always a `ServerCharacterDeleteResult`.
pub async fn delete<A: AuthStore, C: CharacterStore>(
    world: &World<A, C>,
    account_id: u32,
    character_id: u64,
) -> ServerCharacterDeleteResult {
    match try_delete(world, account_id, character_id).await {
        Ok(answer) => answer,
        Err(error) => {
            tracing::error!(%error, character = character_id, "character deletion failed");
            ServerCharacterDeleteResult { result: CharacterModifyResult::DeleteFailed, data: 0 }
        }
    }
}

async fn try_delete<A: AuthStore, C: CharacterStore>(
    world: &World<A, C>,
    account_id: u32,
    character_id: u64,
) -> Result<ServerCharacterDeleteResult, DbError> {
    let failed = |data| ServerCharacterDeleteResult { result: CharacterModifyResult::DeleteFailed, data };
    let Some(blockers) = world.characters.deletion_blockers(account_id, character_id).await? else {
        tracing::info!(character = character_id, "character deletion refused: not a character of the account");
        return Ok(failed(0));
    };
    if blockers.mail_with_attachments {
        tracing::info!(character = character_id, "character deletion refused: mail with attachments");
        return Ok(failed(0));
    }
    // NexusForever quirk kept: a guild leader gets `DeleteFailed` (not `DeleteFailedGuildMaster`), with the number
    // of guilds it leads as data.
    if blockers.guilds_led > 0 {
        tracing::info!(
            character = character_id,
            guilds = blockers.guilds_led,
            "character deletion refused: guild leader"
        );
        return Ok(failed(blockers.guilds_led));
    }
    if !world.characters.delete_character(account_id, character_id, Utc::now().naive_utc()).await? {
        return Ok(failed(0));
    }
    tracing::info!(character = character_id, "character deleted");
    Ok(ServerCharacterDeleteResult { result: CharacterModifyResult::DeleteOk, data: 0 })
}
