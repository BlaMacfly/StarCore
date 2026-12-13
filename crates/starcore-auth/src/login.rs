//! The auth server's one job: answer `ClientHelloAuth` (NexusForever's `HelloAuthHandler`).
//!
//! The client presents the game token the STS server gave it. If the token matches its account, the account is not
//! banned or suspended and a realm is online, the server answers `ServerAuthAccepted`, `ServerRealmMessages` and
//! `ServerRealmInfo`; the last one carries a fresh session key, also stored in `account.sessionKey`, that the client
//! presents to the world server. Otherwise it answers `ServerAuthDenied` with the reason.

use crate::realm;
use chrono::NaiveDateTime;
use starcore_crypto::PacketCrypt;
use starcore_crypto::packet_crypt::AUTH_MESSAGE;
use starcore_database::{AuthStore, DbError, Suspension};
use starcore_protocol::frame::Frame;
use starcore_protocol::message::encrypted_frame;
use starcore_protocol::messages::auth::{
    ClientHelloAuth, LoginResult, RealmType, ServerAuthAccepted, ServerAuthDenied, ServerRealmInfo, ServerRealmMessages,
};
use starcore_protocol::messages::shared::ServerHello;
use starcore_protocol::{CLIENT_BUILD, Opcode, ServerMessage};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct AuthConfig {
    /// A connection that sends nothing for this long is closed (NexusForever: 300 seconds).
    pub idle_timeout: Duration,
    /// How long a realm's world server may take to accept the online check connection.
    pub realm_check_timeout: Duration,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self { idle_timeout: Duration::from_secs(300), realm_check_timeout: Duration::from_secs(2) }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LoginError {
    #[error(transparent)]
    Database(#[from] DbError),
    #[error("random number generator failure")]
    Random,
}

/// The first message, sent in clear as soon as the client connects.
pub fn server_hello() -> ServerHello {
    ServerHello { auth_version: CLIENT_BUILD, auth_message: AUTH_MESSAGE, connection_type: 3, ..Default::default() }
}

/// The key that encrypts the auth server's traffic: derived from the build, the same for every client.
pub fn packet_crypt() -> PacketCrypt {
    PacketCrypt::for_build(CLIENT_BUILD, AUTH_MESSAGE)
}

/// Why an account may not log in now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Restriction {
    /// A suspension without end.
    Banned,
    /// Suspended for this many more days.
    Suspended(f32),
}

/// NexusForever's rule: any suspension without end time is a ban; otherwise the latest end time counts, compared with
/// the server's local time (the column holds local times).
pub fn restriction(suspensions: &[Suspension], now: NaiveDateTime) -> Option<Restriction> {
    if suspensions.iter().any(|s| s.end.is_none()) {
        return Some(Restriction::Banned);
    }
    let latest = suspensions.iter().filter_map(|s| s.end).max()?;
    (latest > now).then(|| {
        let remaining = latest - now;
        Restriction::Suspended((remaining.num_milliseconds() as f64 / 86_400_000.0) as f32)
    })
}

fn encrypt<M: ServerMessage>(message: &M, crypt: &PacketCrypt) -> Frame {
    encrypted_frame(message, crypt, Opcode::ServerAuthEncrypted)
}

fn denied(result: LoginResult, suspended_days: f32, crypt: &PacketCrypt) -> Vec<Frame> {
    vec![encrypt(&ServerAuthDenied { result, error_value: 0, suspended_days }, crypt)]
}

/// Answers `ClientHelloAuth`; returns the frames to send, in order. `now` is the server's local time.
pub async fn hello_auth<S: AuthStore>(
    store: &S,
    hello: &ClientHelloAuth,
    config: &AuthConfig,
    crypt: &PacketCrypt,
    now: NaiveDateTime,
) -> Result<Vec<Frame>, LoginError> {
    if hello.build != CLIENT_BUILD {
        tracing::info!(build = hello.build, "login refused: client build mismatch");
        return Ok(denied(LoginResult::ClientServerVersionMismatch, 0.0, crypt));
    }
    // Tokens are stored as the hex of the GUID's bytes (see the STS server).
    let Some((account, suspensions)) = store.account_by_game_token(&hello.account, &hello.game_token.to_hex()).await?
    else {
        tracing::info!("login refused: invalid game token");
        return Ok(denied(LoginResult::ErrorInvalidToken, 0.0, crypt));
    };
    match restriction(&suspensions, now) {
        Some(Restriction::Banned) => {
            tracing::info!(account = account.id, "login refused: account banned");
            return Ok(denied(LoginResult::ErrorAccountBanned, 0.0, crypt));
        }
        Some(Restriction::Suspended(days)) => {
            tracing::info!(account = account.id, days, "login refused: account suspended");
            return Ok(denied(LoginResult::AccountSuspended, days, crypt));
        }
        None => {}
    }
    let Some(online) = realm::first_online(store.realms().await?, config.realm_check_timeout).await else {
        tracing::info!(account = account.id, "login refused: no realm online");
        return Ok(denied(LoginResult::NoRealmsAvailableAtThisTime, 0.0, crypt));
    };
    let messages = realm::realm_messages(&store.realm_messages().await?);

    let session_key = starcore_crypto::random_bytes::<16>().map_err(|_| LoginError::Random)?;
    store.set_session_key(account.id, &hex::encode_upper(session_key)).await?;
    tracing::info!(account = account.id, realm = online.realm.id, "login accepted");

    let realm_info = ServerRealmInfo {
        // The address as a big-endian integer: 127.0.0.1 is 0x7F000001.
        address: u32::from(online.address),
        port: online.realm.port,
        session_key,
        account_id: account.id,
        realm_name: online.realm.name,
        flags: 0,
        realm_type: if online.realm.realm_type == 1 { RealmType::Pvp } else { RealmType::Pve },
        note_text_id: 0,
    };
    Ok(vec![
        encrypt(&ServerAuthAccepted::default(), crypt),
        encrypt(&ServerRealmMessages { messages }, crypt),
        encrypt(&realm_info, crypt),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn at(day: u32, hour: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, day).unwrap().and_hms_opt(hour, 0, 0).unwrap()
    }

    #[test]
    fn suspension_rules_match_nexusforever() {
        let now = at(10, 12);
        let ended = Suspension { start: at(1, 0), end: Some(at(5, 0)) };
        let running = Suspension { start: at(1, 0), end: Some(at(12, 0)) };
        let ban = Suspension { start: at(1, 0), end: None };
        assert_eq!(restriction(&[], now), None);
        assert_eq!(restriction(std::slice::from_ref(&ended), now), None);
        assert_eq!(restriction(&[ended.clone(), running.clone()], now), Some(Restriction::Suspended(1.5)));
        assert_eq!(restriction(&[running, ban], now), Some(Restriction::Banned));
    }
}
