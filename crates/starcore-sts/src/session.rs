//! One STS connection's protocol state, without the socket: requests in, encoded replies out.
//!
//! The flow the client follows:
//!
//! 1. `/Sts/Connect` (no reply), then `/Auth/LoginStart` with the login name: the reply carries the account salt and
//!    the server's SRP6 public value B.
//! 2. `/Auth/KeyData` with the client's public value A and evidence M1: the reply carries the server evidence M2, sent
//!    in clear; from then on both directions are RC4-encrypted with the SRP6 session key.
//! 3. `/Auth/LoginFinish`, `/GameAccount/ListMyAccounts`, then `/Auth/RequestGameToken`: the reply carries a fresh game
//!    token, also stored in `account.gameToken`, that the client then presents to the Auth server.
//! 4. `/Sts/Ping` keeps the connection alive.

use crate::packet::{StsRequest, encode_reply};
use crate::reply::{self, INVALID_ACCOUNT_NAME_OR_PASSWORD};
use crate::request::{self, RequestError};
use starcore_crypto::srp6::Srp6Server;
use starcore_database::{Account, AuthStore, DbError};
use starcore_protocol::Guid;

/// Failed logins (unknown account or wrong password) allowed on one connection before it is closed. NexusForever has
/// no limit; StarCore stops password guessing on a single connection.
pub const MAX_FAILED_LOGINS: u32 = 5;

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error(transparent)]
    Request(#[from] RequestError),
    #[error(transparent)]
    Database(#[from] DbError),
    #[error("account {0} has an invalid salt or verifier")]
    AccountData(u32),
    #[error("{0} received before a successful login")]
    OutOfOrder(&'static str),
    #[error("too many failed logins")]
    TooManyFailedLogins,
    #[error("random number generator failure")]
    Random,
}

/// What to do after a request.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Output {
    /// The encoded reply, still in clear.
    pub reply: Option<Vec<u8>>,
    /// Once `reply` is sent (in clear), both directions switch to RC4 with this key, including any byte already received
    /// after this request.
    pub encryption_key: Option<Vec<u8>>,
}

enum Phase {
    Initial,
    LoginStarted { account: Account, srp: Box<Srp6Server> },
    Authenticated { account: Account },
}

/// The state of one STS connection.
pub struct Session<S> {
    store: S,
    phase: Phase,
    sequence: u32,
    failed_logins: u32,
}

impl<S> std::fmt::Debug for Session<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session").field("account_id", &self.account_id()).field("sequence", &self.sequence).finish()
    }
}

impl<S> Session<S> {
    /// The account, once its password has been verified.
    pub fn account_id(&self) -> Option<u32> {
        match &self.phase {
            Phase::Authenticated { account } => Some(account.id),
            _ => None,
        }
    }
}

impl<S: AuthStore> Session<S> {
    pub fn new(store: S) -> Self {
        Self { store, phase: Phase::Initial, sequence: 0, failed_logins: 0 }
    }

    /// Handles one request. An error means the connection must be closed.
    pub async fn handle(&mut self, request: StsRequest) -> Result<Output, SessionError> {
        const KNOWN: [&str; 7] = [
            "/Sts/Connect",
            "/Sts/Ping",
            "/Auth/LoginStart",
            "/Auth/KeyData",
            "/Auth/LoginFinish",
            "/GameAccount/ListMyAccounts",
            "/Auth/RequestGameToken",
        ];
        if !KNOWN.contains(&request.uri.as_str()) {
            // NexusForever logs and ignores unknown requests.
            tracing::info!(uri = %request.uri, "ignoring unknown STS request");
            return Ok(Output::default());
        }
        // Replies echo the sequence number of the last request that carried one; NexusForever reads it with
        // `uint.TryParse`, which yields 0 on a malformed value.
        if let Some(sequence) = request.headers.get("s") {
            self.sequence = sequence.parse().unwrap_or(0);
        }
        match request.uri.as_str() {
            "/Auth/LoginStart" => self.login_start(&request.body).await,
            "/Auth/KeyData" => self.key_data(&request.body),
            "/Auth/LoginFinish" => Ok(self.ok(&reply::login_finish())),
            "/GameAccount/ListMyAccounts" => Ok(self.ok(&reply::list_my_accounts())),
            "/Auth/RequestGameToken" => self.request_game_token().await,
            // /Sts/Connect and /Sts/Ping: no reply.
            _ => Ok(Output::default()),
        }
    }

    async fn login_start(&mut self, body: &str) -> Result<Output, SessionError> {
        self.phase = Phase::Initial;
        let login_name = request::login_start(body)?.unwrap_or_default();
        let account = match self.store.account_by_email(&login_name).await? {
            Some(account) if !login_name.is_empty() => account,
            _ => {
                tracing::info!(login = %login_name, "login refused: unknown account");
                return self.failed_login();
            }
        };
        let salt = hex::decode(&account.salt).map_err(|_| SessionError::AccountData(account.id))?;
        let verifier = hex::decode(&account.verifier).map_err(|_| SessionError::AccountData(account.id))?;
        // NexusForever builds the exchange with the login name as typed, not the stored email.
        let srp = Srp6Server::new(&login_name, &salt, &verifier).map_err(|_| SessionError::Random)?;
        let key_data = request::encode_key_data(&[&salt, &srp.public_value()]);
        self.phase = Phase::LoginStarted { account, srp: Box::new(srp) };
        Ok(self.ok(&reply::key_data(&key_data)))
    }

    fn key_data(&mut self, body: &str) -> Result<Output, SessionError> {
        let Phase::LoginStarted { account, mut srp } = std::mem::replace(&mut self.phase, Phase::Initial) else {
            // NexusForever would throw here (no exchange in progress).
            return Err(SessionError::OutOfOrder("/Auth/KeyData"));
        };
        let (client_public, client_evidence) = request::key_data(body)?;
        let verified = srp
            .process_client_public_value(&client_public)
            .and_then(|key| Ok((key, srp.verify_client_proof(&client_evidence)?)));
        let session_key = match verified {
            Ok((key, true)) => key,
            Ok((_, false)) | Err(_) => {
                tracing::info!(account = account.id, "login refused: wrong password");
                return self.failed_login();
            }
        };
        let server_evidence = srp.server_proof().map_err(|_| SessionError::OutOfOrder("/Auth/KeyData"))?;
        tracing::info!(account = account.id, "login succeeded");
        self.phase = Phase::Authenticated { account };
        let mut output = self.ok(&reply::key_data(&request::encode_key_data(&[&server_evidence])));
        output.encryption_key = Some(session_key);
        Ok(output)
    }

    async fn request_game_token(&mut self) -> Result<Output, SessionError> {
        // NexusForever only needs `/Auth/LoginStart` here, so a client that skips the password proof still gets a
        // token. StarCore requires a verified password.
        let Phase::Authenticated { account } = &self.phase else {
            return Err(SessionError::OutOfOrder("/Auth/RequestGameToken"));
        };
        let token = Guid(starcore_crypto::random_bytes::<16>().map_err(|_| SessionError::Random)?);
        // Stored as the hex of the GUID's bytes, sent as .NET formats the GUID.
        self.store.set_game_token(account.id, &token.to_hex()).await?;
        tracing::debug!(account = account.id, "game token issued");
        Ok(self.ok(&reply::game_token(&token.to_string())))
    }

    fn failed_login(&mut self) -> Result<Output, SessionError> {
        self.failed_logins += 1;
        if self.failed_logins > MAX_FAILED_LOGINS {
            return Err(SessionError::TooManyFailedLogins);
        }
        Ok(Output {
            reply: Some(encode_reply(
                400,
                "Bad Request",
                &reply::error(INVALID_ACCOUNT_NAME_OR_PASSWORD),
                self.sequence,
            )),
            encryption_key: None,
        })
    }

    fn ok(&self, body: &str) -> Output {
        Output { reply: Some(encode_reply(200, "OK", body, self.sequence)), encryption_key: None }
    }
}
