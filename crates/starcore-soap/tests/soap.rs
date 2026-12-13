//! The SOAP endpoint over TCP, with requests shaped like those of TrinityCore's and AzerothCore's tools.

use starcore_command::{Commands, Shutdown};
use starcore_database::rbac::role;
use starcore_database::{AuthStore, MemoryAuthStore};
use starcore_locale::Language;
use starcore_soap::SoapConfig;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

const ADMIN: (&str, &str) = ("admin@starhome.local", "Adm1n pass");
const PLAYER: (&str, &str) = ("player@starhome.local", "pl4yer");

struct Server {
    address: SocketAddr,
    store: MemoryAuthStore,
    stop: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

async fn start(config: SoapConfig) -> Server {
    let store = MemoryAuthStore::new();
    for ((email, password), role) in [(ADMIN, role::ADMINISTRATOR), (PLAYER, role::PLAYER)] {
        let (salt, verifier) = starcore_crypto::srp6::generate_salt_and_verifier(email, password).unwrap();
        let id = store.add_account(email, &salt, &verifier);
        store.add_account_role(id, role);
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let stop = CancellationToken::new();
    let commands = Commands::new(store.clone(), role::PLAYER, Shutdown::new(stop.clone()));
    let task = tokio::spawn(starcore_soap::serve(listener, store.clone(), commands, config, stop.clone()));
    Server { address, store, stop, task }
}

fn quick() -> SoapConfig {
    SoapConfig { auth_failure_delay: Duration::ZERO, ..SoapConfig::default() }
}

fn envelope(namespace: &str, command: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><SOAP-ENV:Envelope xmlns:SOAP-ENV="http://schemas.xmlsoap.org/soap/envelope/" xmlns:ns1="{namespace}" xmlns:xsd="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xmlns:SOAP-ENC="http://schemas.xmlsoap.org/soap/encoding/" SOAP-ENV:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><SOAP-ENV:Body><ns1:executeCommand><command xsi:type="xsd:string">{command}</command></ns1:executeCommand></SOAP-ENV:Body></SOAP-ENV:Envelope>"#
    )
}

fn basic((email, password): (&str, &str)) -> String {
    use base64::Engine;
    format!(
        "Authorization: Basic {}\r\n",
        base64::engine::general_purpose::STANDARD.encode(format!("{email}:{password}"))
    )
}

/// Sends raw bytes, returns the status code and the whole answer.
async fn exchange(address: SocketAddr, request: &[u8]) -> (u16, String) {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let mut answer = Vec::new();
    // a refused connection may be reset rather than closed: no answer either way
    if stream.write_all(request).await.is_ok() {
        let _ = stream.read_to_end(&mut answer).await;
    }
    let answer = String::from_utf8(answer).unwrap();
    let status = answer.split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    (status, answer)
}

async fn post(address: SocketAddr, headers: &str, body: &str) -> (u16, String) {
    let request = format!(
        "POST / HTTP/1.1\r\nHost: localhost\r\nContent-Type: text/xml; charset=utf-8\r\nSOAPAction: \"urn:TC#executeCommand\"\r\n{headers}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    exchange(address, request.as_bytes()).await
}

/// The text of the first element with this local name.
fn element(answer: &str, name: &str) -> Option<String> {
    let xml = &answer[answer.find("<?xml")?..];
    let document = roxmltree::Document::parse(xml).unwrap();
    document.descendants().find(|n| n.tag_name().name() == name).map(|n| n.text().unwrap_or_default().to_owned())
}

#[tokio::test]
async fn credentials_and_roles_are_checked_first() {
    let server = start(quick()).await;
    let body = envelope("urn:TC", "help");
    let (status, answer) = post(server.address, "", &body).await;
    assert_eq!(status, 401);
    assert!(answer.contains("WWW-Authenticate: Basic realm=\"StarCore\""));
    assert_eq!(post(server.address, &basic((ADMIN.0, "wrong")), &body).await.0, 401);
    assert_eq!(post(server.address, &basic(("nobody@starhome.local", "x")), &body).await.0, 401);
    assert_eq!(post(server.address, "Authorization: Basic !!!\r\n", &body).await.0, 401);
    assert_eq!(post(server.address, &basic(PLAYER), &body).await.0, 403, "not an administrator");
    let (status, answer) = post(server.address, &basic(("ADMIN@StarHome.local", ADMIN.1)), &body).await;
    assert_eq!(status, 200, "the email's case does not matter: {answer}");
    server.stop.cancel();
    server.task.await.unwrap();
}

#[tokio::test]
async fn commands_run_and_answer_in_the_request_namespace() {
    let server = start(quick()).await;
    let (status, answer) = post(server.address, &basic(ADMIN), &envelope("urn:TC", "help")).await;
    assert_eq!(status, 200);
    assert!(answer.contains("Content-Type: text/xml; charset=utf-8\r\n") && answer.contains("Connection: close\r\n"));
    assert!(answer.contains(r#"xmlns:ns1="urn:TC""#) && answer.contains("<ns1:executeCommandResponse>"));
    let result = element(&answer, "result").unwrap();
    assert!(
        result.starts_with("-----------------------------------------------\r\nShowing help for: help\r\n"),
        "{result}"
    );
    assert!(result.contains("Category: acc, account - A collection of commands to modify game accounts.\r\n"));

    // An AzerothCore-style request creating an account, answered in French.
    let headers = basic(ADMIN) + "Accept-Language: fr-FR,fr;q=0.9\r\n";
    let (status, answer) =
        post(server.address, &headers, &envelope("urn:AC", "account create New@Example.com &quot;pass word&quot;"))
            .await;
    assert_eq!((status, element(&answer, "result").as_deref()), (200, Some("Compte new@example.com créé.\r\n")));
    assert!(answer.contains(r#"xmlns:ns1="urn:AC""#));
    let account = server.store.account_by_email("new@example.com").await.unwrap().unwrap();
    assert_eq!(server.store.account_data(account.id, 1).await.unwrap().roles, [1]);
    server.stop.cancel();
    server.task.await.unwrap();
}

#[tokio::test]
async fn failures_are_soap_faults() {
    let server = start(quick()).await;
    let fault =
        |answer: &str| (element(answer, "faultcode"), element(answer, "faultstring"), element(answer, "detail"));

    let (status, answer) =
        post(server.address, &basic(ADMIN), &envelope("urn:TC", "account create player@starhome.local x")).await;
    assert_eq!(status, 500, "a command that writes an error fails");
    let text = "Account with that username already exists. Please try another.\r\n".to_owned();
    assert_eq!(fault(&answer), (Some("SOAP-ENV:Client".into()), Some(text.clone()), Some(text)));

    let (status, answer) = post(server.address, &basic(ADMIN), &envelope("urn:TC", "  ")).await;
    assert_eq!(status, 500);
    assert_eq!(
        fault(&answer),
        (
            Some("SOAP-ENV:Client".into()),
            Some("Command can not be empty".into()),
            Some("The supplied command was an empty string".into())
        )
    );

    let other = envelope("urn:TC", "help").replace("executeCommand", "shutdown");
    let (status, answer) = post(server.address, &basic(ADMIN), &other).await;
    assert_eq!(status, 500);
    assert_eq!(
        fault(&answer).1.as_deref(),
        Some("Method 'ns1:shutdown' not implemented: method name or namespace not recognized")
    );

    let (status, answer) = post(server.address, &basic(ADMIN), "<not xml").await;
    assert_eq!(status, 500);
    assert!(fault(&answer).1.unwrap().starts_with("invalid XML"));
    server.stop.cancel();
    server.task.await.unwrap();
}

#[tokio::test]
async fn http_requests_that_are_not_soap_calls() {
    let server = start(quick()).await;
    let (status, answer) = exchange(server.address, b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(status, 405);
    assert!(answer.contains("Allow: POST\r\n"));
    let (status, _) = exchange(server.address, b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n").await;
    assert_eq!(status, 411);
    let (status, _) = exchange(server.address, b"POST / HTTP/1.1\r\nContent-Length: 999999\r\n\r\n").await;
    assert_eq!(status, 413);
    let (status, _) = exchange(server.address, b"NONSENSE\r\n\r\n").await;
    assert_eq!(status, 400);

    // curl sends `Expect: 100-continue` before large bodies.
    let body = envelope("urn:TC", "help");
    let head =
        format!("POST / HTTP/1.1\r\n{}Expect: 100-continue\r\nContent-Length: {}\r\n\r\n", basic(ADMIN), body.len());
    let mut stream = TcpStream::connect(server.address).await.unwrap();
    stream.write_all(head.as_bytes()).await.unwrap();
    let mut interim = [0u8; 25];
    stream.read_exact(&mut interim).await.unwrap();
    assert_eq!(&interim, b"HTTP/1.1 100 Continue\r\n\r\n");
    stream.write_all(body.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"));
    server.stop.cancel();
    server.task.await.unwrap();
}

#[tokio::test]
async fn addresses_outside_the_allowed_list_get_no_answer() {
    let config = SoapConfig { allowed_ips: vec!["192.0.2.1".parse().unwrap()], ..quick() };
    let server = start(config).await;
    let (status, answer) = post(server.address, &basic(ADMIN), &envelope("urn:TC", "help")).await;
    assert_eq!((status, answer.as_str()), (0, ""));
    server.stop.cancel();
    server.task.await.unwrap();

    let config = SoapConfig { allowed_ips: vec!["127.0.0.1".parse().unwrap()], language: Language::French, ..quick() };
    let server = start(config).await;
    let (status, answer) = post(server.address, &basic(ADMIN), &envelope("urn:TC", "account")).await;
    assert_eq!(status, 200);
    assert_eq!(element(&answer, "result").unwrap().lines().next(), Some("Aide pour : account"), "configured language");
    server.stop.cancel();
    server.task.await.unwrap();
}

#[tokio::test]
async fn wrong_credentials_are_answered_late() {
    let server = start(SoapConfig { auth_failure_delay: Duration::from_millis(300), ..SoapConfig::default() }).await;
    let started = std::time::Instant::now();
    assert_eq!(post(server.address, &basic((ADMIN.0, "wrong")), &envelope("urn:TC", "help")).await.0, 401);
    assert!(started.elapsed() >= Duration::from_millis(300));
    let started = std::time::Instant::now();
    assert_eq!(post(server.address, "", &envelope("urn:TC", "help")).await.0, 401, "no credentials: no pause");
    assert!(started.elapsed() < Duration::from_millis(300));
    server.stop.cancel();
    server.task.await.unwrap();
}

#[tokio::test]
async fn a_scheduled_shutdown_stops_the_endpoint() {
    let server = start(quick()).await;
    let (status, answer) =
        post(server.address, &basic(ADMIN), &envelope("urn:TC", "realm shutdown start 00:00:00")).await;
    assert_eq!(status, 200, "{answer}");
    tokio::time::timeout(Duration::from_secs(5), server.task).await.expect("the SOAP server stops").unwrap();
    assert!(server.stop.is_cancelled());
    assert!(TcpStream::connect(server.address).await.is_err());
}
