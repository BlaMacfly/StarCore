//! The STS login flow against an in-memory auth database, as the client performs it.

use starcore_crypto::srp6::{Srp6Client, generate_salt_and_verifier};
use starcore_database::{AuthStore, MemoryAuthStore};
use starcore_sts::packet::{StsReply, StsRequest, parse_reply};
use starcore_sts::request::{decode_key_data, encode_key_data};
use starcore_sts::session::MAX_FAILED_LOGINS;
use starcore_sts::{Session, SessionError};

const EMAIL: &str = "player@example.com";
const PASSWORD: &str = "correct horse";

fn store_with_account() -> (MemoryAuthStore, u32) {
    let store = MemoryAuthStore::new();
    let (salt, verifier) = generate_salt_and_verifier(EMAIL, PASSWORD).unwrap();
    let id = store.add_account(EMAIL, &salt, &verifier);
    (store, id)
}

fn request(uri: &str, sequence: u32, body: &str) -> StsRequest {
    let bytes = StsRequest::encode("POST", uri, sequence, body);
    let mut parser = starcore_sts::packet::RequestParser::default();
    parser.push(&bytes);
    parser.next_request().unwrap().unwrap()
}

fn reply(output: &starcore_sts::Output) -> StsReply {
    let bytes = output.reply.as_ref().expect("a reply");
    let (reply, used) = parse_reply(bytes).unwrap().unwrap();
    assert_eq!(used, bytes.len());
    reply
}

fn xml_text(body: &str, element: &str) -> String {
    let start = body.find(&format!("<{element}>")).unwrap() + element.len() + 2;
    let end = body.find(&format!("</{element}>")).unwrap();
    body[start..end].to_string()
}

/// Runs LoginStart and KeyData; returns the KeyData output.
async fn login(session: &mut Session<MemoryAuthStore>, login: &str, password: &str) -> starcore_sts::Output {
    let output = session
        .handle(request("/Auth/LoginStart", 2, &format!("<Request><LoginName>{login}</LoginName></Request>")))
        .await
        .unwrap();
    let start = reply(&output);
    assert_eq!(start.status_code, 200);
    let values = decode_key_data(&xml_text(&start.body, "KeyData"), 2).unwrap();
    let proof = Srp6Client::respond(login, password, &values[0], &values[1]).unwrap();
    let key_data = encode_key_data(&[&proof.public_value, &proof.evidence]);
    let output = session
        .handle(request("/Auth/KeyData", 3, &format!("<Request><KeyData>{key_data}</KeyData></Request>")))
        .await
        .unwrap();
    if output.encryption_key.is_some() {
        let m2 = decode_key_data(&xml_text(&reply(&output).body, "KeyData"), 1).unwrap();
        assert_eq!(m2[0], proof.expected_server_evidence);
        assert_eq!(output.encryption_key.as_deref(), Some(proof.session_key.as_slice()));
    }
    output
}

#[tokio::test]
async fn full_login_issues_a_game_token() {
    let (store, id) = store_with_account();
    let mut session = Session::new(store.clone());
    assert_eq!(
        session.handle(request("/Sts/Connect", 1, "<Connect><ConnType>400</ConnType></Connect>")).await.unwrap(),
        Default::default()
    );

    // The login name is used as typed; the account lookup ignores case.
    let output = login(&mut session, "Player@Example.com", PASSWORD).await;
    assert!(output.encryption_key.is_some());
    assert_eq!(reply(&output).headers["s"], "3R");
    assert_eq!(session.account_id(), Some(id));

    let finish = reply(&session.handle(request("/Auth/LoginFinish", 4, "")).await.unwrap());
    assert_eq!(finish.headers["s"], "4R");
    let accounts = reply(&session.handle(request("/GameAccount/ListMyAccounts", 5, "")).await.unwrap());
    assert!(accounts.body.contains("<Alias>lol</Alias>"));

    let token = reply(&session.handle(request("/Auth/RequestGameToken", 6, "")).await.unwrap());
    let token: starcore_protocol::Guid = xml_text(&token.body, "Token").parse().unwrap();
    assert_eq!(store.account(id).unwrap().game_token, token.to_hex());
    assert!(store.account_by_game_token(EMAIL, &token.to_hex()).await.unwrap().is_some());
}

#[tokio::test]
async fn wrong_password_and_unknown_account_get_error_3002() {
    let (store, _) = store_with_account();
    let mut session = Session::new(store);

    let output = login(&mut session, EMAIL, "wrong").await;
    let error = reply(&output);
    assert_eq!((error.status_code, error.status.as_str()), (400, "Bad Request"));
    assert!(error.body.starts_with("<Error code=\"3002\""));
    assert_eq!(output.encryption_key, None);
    assert_eq!(session.account_id(), None);

    let output = session
        .handle(request("/Auth/LoginStart", 7, "<Request><LoginName>nobody@example.com</LoginName></Request>"))
        .await;
    let error = reply(&output.unwrap());
    assert_eq!(error.status_code, 400);
    assert_eq!(error.headers["s"], "7R");

    // A failed attempt does not prevent a correct one.
    assert!(login(&mut session, EMAIL, PASSWORD).await.encryption_key.is_some());
}

#[tokio::test]
async fn game_token_requires_a_verified_password() {
    let (store, id) = store_with_account();
    let mut session = Session::new(store.clone());
    session
        .handle(request("/Auth/LoginStart", 2, &format!("<Request><LoginName>{EMAIL}</LoginName></Request>")))
        .await
        .unwrap();
    // NexusForever would hand out a token here.
    let result = session.handle(request("/Auth/RequestGameToken", 3, "")).await;
    assert!(matches!(result, Err(SessionError::OutOfOrder(_))));
    assert_eq!(store.account(id).unwrap().game_token, "");
}

#[tokio::test]
async fn too_many_failed_logins_close_the_connection() {
    let (store, _) = store_with_account();
    let mut session = Session::new(store);
    let unknown = "<Request><LoginName>nobody@example.com</LoginName></Request>";
    for _ in 0..MAX_FAILED_LOGINS {
        session.handle(request("/Auth/LoginStart", 2, unknown)).await.unwrap();
    }
    let result = session.handle(request("/Auth/LoginStart", 2, unknown)).await;
    assert!(matches!(result, Err(SessionError::TooManyFailedLogins)));
}

#[tokio::test]
async fn unknown_requests_are_ignored_and_bad_xml_closes() {
    let (store, _) = store_with_account();
    let mut session = Session::new(store);
    assert_eq!(session.handle(request("/Unknown/Thing", 9, "<x>")).await.unwrap(), Default::default());
    assert!(session.handle(request("/Auth/LoginStart", 2, "<Request>")).await.is_err());
    assert!(matches!(session.handle(request("/Auth/KeyData", 3, "")).await, Err(SessionError::OutOfOrder(_))));
}
