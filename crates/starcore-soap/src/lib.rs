//! SOAP remote commands, as TrinityCore (`TCSoap`) and AzerothCore (`ACSoap`) offer them: an HTTP endpoint with one
//! operation, `executeCommand(command) → result`, that runs a server command for an administrator. Web sites
//! (account registration, password pages), bots and panels written for those servers work unchanged.
//!
//! A request goes through, in TrinityCore's order:
//! 1. HTTP Basic credentials: the user name is the account's email, the password its password (checked against the
//!    account's SRP6 verifier). Missing or wrong: `401 Unauthorized`.
//! 2. The account must hold the `Administrator` role (TrinityCore requires `SEC_ADMINISTRATOR`): `403 Forbidden`.
//! 3. The SOAP envelope; an empty command is a fault, `Command can not be empty`.
//! 4. The command runs with the account's own RBAC permissions, in the language of `Accept-Language` (else the
//!    configured one). Its output is the `result`, each line ended by `\r\n`; a command that writes an error is
//!    answered with a fault whose `faultstring` and `detail` carry the whole output, as TrinityCore does.
//!
//! Additions: an optional list of allowed client addresses (AzerothCore's `SOAP.AllowedIPs`; others are disconnected
//! without an answer), a pause before answering wrong credentials (TrinityCore serves one request at a time, which
//! slows password guessing; StarCore serves several), size and time limits on requests.
//!
//! Plain HTTP carries the password readably: keep the endpoint on `127.0.0.1` (the default), or behind a TLS proxy.

mod envelope;
mod http;

use base64::Engine;
use envelope::{Call, FaultCode};
use http::{Request, Response, Status};
use starcore_command::{Commands, Context};
use starcore_database::rbac::role;
use starcore_database::{AuthStore, DbError};
use starcore_locale::Language;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tracing::Instrument;

/// TrinityCore's and AzerothCore's `SOAP.Port`.
pub const DEFAULT_PORT: u16 = 7878;

/// Requests served at once; more wait their turn.
const CONCURRENT_REQUESTS: usize = 8;

#[derive(Debug, Clone)]
pub struct SoapConfig {
    /// Role standing in for an account's roles when it has none (`RealmConfig.DefaultRole`).
    pub default_role: u32,
    /// Language of the command output when the request has no usable `Accept-Language`.
    pub language: Language,
    /// Client addresses allowed to connect; empty: any.
    pub allowed_ips: Vec<IpAddr>,
    /// Time allowed to send a request, and to take the answer.
    pub timeout: Duration,
    /// Pause before answering wrong credentials.
    pub auth_failure_delay: Duration,
}

impl Default for SoapConfig {
    fn default() -> Self {
        Self {
            default_role: role::PLAYER,
            language: Language::English,
            allowed_ips: Vec::new(),
            timeout: Duration::from_secs(10),
            auth_failure_delay: Duration::from_secs(1),
        }
    }
}

#[derive(Debug)]
struct Shared<A> {
    auth: A,
    commands: Commands<A>,
    config: SoapConfig,
    requests: Semaphore,
}

/// Serves SOAP requests until `shutdown` is cancelled, then waits for the requests in progress.
pub async fn serve<A: AuthStore>(
    listener: TcpListener,
    auth: A,
    commands: Commands<A>,
    config: SoapConfig,
    shutdown: CancellationToken,
) {
    if let Ok(address) = listener.local_addr() {
        tracing::info!(%address, "SOAP server listening");
    }
    let shared = Arc::new(Shared { auth, commands, config, requests: Semaphore::new(CONCURRENT_REQUESTS) });
    let tracker = TaskTracker::new();
    loop {
        tokio::select! {
            () = shutdown.cancelled() => break,
            accepted = listener.accept() => match accepted {
                Ok((stream, peer)) => {
                    let allowed = &shared.config.allowed_ips;
                    if !allowed.is_empty() && !allowed.contains(&peer.ip().to_canonical()) {
                        tracing::warn!(%peer, "SOAP connection from an address that is not allowed: closed");
                        continue;
                    }
                    let connection = connection(stream, peer, Arc::clone(&shared), shutdown.clone());
                    tracker.spawn(connection.instrument(tracing::info_span!("soap", %peer)));
                }
                Err(error) => {
                    tracing::warn!(%error, "SOAP accept failed");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }
    tracker.close();
    tracker.wait().await;
    tracing::info!("SOAP server stopped");
}

async fn connection<A: AuthStore>(
    mut stream: TcpStream,
    peer: SocketAddr,
    shared: Arc<Shared<A>>,
    shutdown: CancellationToken,
) {
    let Ok(_permit) = shared.requests.acquire().await else { return };
    let timeout = shared.config.timeout;
    let response = match tokio::time::timeout(timeout, http::read_request(&mut stream)).await {
        Err(_) => {
            tracing::debug!("request not received in time");
            return;
        }
        Ok(Err(error)) => match error.status() {
            Some(status) => {
                tracing::debug!(%error, "invalid request");
                http_error(status)
            }
            None => return,
        },
        Ok(Ok(request)) => match handle(&shared, &request, peer, &shutdown).await {
            Ok(response) => response,
            Err(error) => {
                tracing::error!(%error, "SOAP request failed");
                Response {
                    status: Status::InternalServerError,
                    body: envelope::fault(FaultCode::Server, "Internal error", None),
                }
            }
        },
    };
    let written = tokio::time::timeout(timeout, async {
        http::write_response(&mut stream, &response).await?;
        stream.shutdown().await
    })
    .await;
    if let Ok(Err(error)) = written {
        tracing::debug!(%error, "answer not sent");
    }
}

fn http_error(status: Status) -> Response {
    Response { status, body: envelope::fault(FaultCode::Client, &format!("HTTP Error: {}", status.line()), None) }
}

fn client_fault(string: &str, detail: Option<&str>) -> Response {
    Response { status: Status::InternalServerError, body: envelope::fault(FaultCode::Client, string, detail) }
}

/// Email and password of an `Authorization: Basic` header.
fn basic_credentials(request: &Request) -> Option<(String, String)> {
    let encoded = request.header("Authorization")?.strip_prefix("Basic ")?.trim();
    let decoded = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
    let (user, password) = std::str::from_utf8(&decoded).ok()?.split_once(':')?;
    (!user.is_empty() && !password.is_empty()).then(|| (user.to_owned(), password.to_owned()))
}

/// Whether `password` is the account's: the verifier computed from it and the stored salt matches the stored one.
fn password_matches(salt: &str, verifier: &str, email: &str, password: &str) -> bool {
    let (Ok(salt), Ok(stored)) = (hex::decode(salt), hex::decode(verifier)) else { return false };
    let computed =
        starcore_crypto::srp6::generate_verifier(&salt, &starcore_crypto::srp6::normalise_identity(email), password);
    // compared in full whatever the first difference
    computed.len() == stored.len() && computed.iter().zip(&stored).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

async fn handle<A: AuthStore>(
    shared: &Shared<A>,
    request: &Request,
    peer: SocketAddr,
    shutdown: &CancellationToken,
) -> Result<Response, DbError> {
    if request.method != "POST" {
        return Ok(http_error(Status::MethodNotAllowed));
    }
    let Some((email, password)) = basic_credentials(request) else {
        tracing::info!("SOAP request without credentials");
        return Ok(http_error(Status::Unauthorized));
    };
    let account = shared.auth.account_by_email(&email).await?;
    let Some(account) = account.filter(|a| password_matches(&a.salt, &a.verifier, &a.email, &password)) else {
        tracing::warn!(%email, "SOAP request with wrong credentials");
        tokio::time::sleep(shared.config.auth_failure_delay).await;
        return Ok(http_error(Status::Unauthorized));
    };
    let data = shared.auth.account_data(account.id, shared.config.default_role).await?;
    if !data.roles.contains(&role::ADMINISTRATOR) {
        tracing::warn!(email = %account.email, "SOAP request from an account that is not an administrator");
        return Ok(http_error(Status::Forbidden));
    }
    let Call { namespace, command } = match envelope::parse(&request.body) {
        Ok(call) => call,
        Err(error) => return Ok(client_fault(&error.to_string(), None)),
    };
    let command = command.unwrap_or_default();
    if command.trim().is_empty() {
        return Ok(client_fault("Command can not be empty", Some("The supplied command was an empty string")));
    }
    let language =
        request.header("Accept-Language").and_then(Language::from_accept_language).unwrap_or(shared.config.language);
    let context = Context { permissions: &data.permissions, language, player: false };
    let output = tokio::select! {
        output = shared.commands.execute(context, &command) => output,
        () = shutdown.cancelled() => {
            return Ok(Response {
                status: Status::InternalServerError,
                body: envelope::fault(
                    FaultCode::Server,
                    "Server is shutting down",
                    Some("Command aborted: the server is shutting down"),
                ),
            });
        }
    };
    let text = output.text("\r\n");
    tracing::info!(email = %account.email, ip = %peer.ip(), command = %output.path, failed = output.failed(), "SOAP command");
    Ok(if output.failed() {
        client_fault(&text, Some(&text))
    } else {
        Response { status: Status::Ok, body: envelope::response(&namespace, &text) }
    })
}
