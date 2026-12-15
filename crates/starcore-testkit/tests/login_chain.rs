//! The whole login, over TCP on ephemeral ports: STS (SRP6, RC4, game token), then Auth (realm and session key), with
//! a listener standing in for the world server.

use chrono::{Duration as Days, Local};
use starcore_auth::AuthConfig;
use starcore_crypto::srp6::generate_salt_and_verifier;
use starcore_database::{AuthStore, MemoryAuthStore, Realm, RealmMessageRow, Suspension};
use starcore_protocol::messages::auth::{LoginResult, RealmType};
use starcore_sts::StsConfig;
use starcore_testkit::{AuthClient, AuthOutcome, ClientError, StsClient};
use std::net::SocketAddr;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const EMAIL: &str = "player@example.com";
const PASSWORD: &str = "correct horse battery staple";

struct Servers {
    store: MemoryAuthStore,
    account_id: u32,
    sts: SocketAddr,
    auth: SocketAddr,
    shutdown: CancellationToken,
    // Kept open so that the realm is online.
    _world: TcpListener,
}

impl Servers {
    async fn start() -> Self {
        let store = MemoryAuthStore::new();
        let (salt, verifier) = generate_salt_and_verifier(EMAIL, PASSWORD).unwrap();
        let account_id = store.add_account(EMAIL, &salt, &verifier);

        let world = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let world_port = world.local_addr().unwrap().port();
        store.add_realm(Realm {
            id: 1,
            name: "StarCore".into(),
            host: "127.0.0.1".into(),
            port: world_port,
            realm_type: 1,
        });
        store.add_realm_message(RealmMessageRow { index: 0, language: 0, message: "Welcome".into() });
        store.add_realm_message(RealmMessageRow { index: 0, language: 2, message: "Bienvenue".into() });

        let shutdown = CancellationToken::new();
        let sts_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let auth_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (sts, auth) = (sts_listener.local_addr().unwrap(), auth_listener.local_addr().unwrap());
        tokio::spawn(starcore_sts::serve(sts_listener, store.clone(), StsConfig::default(), shutdown.clone()));
        tokio::spawn(starcore_auth::serve(auth_listener, store.clone(), AuthConfig::default(), shutdown.clone()));
        Self { store, account_id, sts, auth, shutdown, _world: world }
    }

    async fn game_token(&self) -> String {
        StsClient::connect(self.sts).await.unwrap().login(EMAIL, PASSWORD).await.unwrap()
    }
}

impl Drop for Servers {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

#[tokio::test]
async fn sts_then_auth_hands_over_a_realm_and_session_key() {
    let servers = Servers::start().await;
    // The login name is used as typed; the account lookup ignores case.
    let token = StsClient::connect(servers.sts).await.unwrap().login("Player@Example.com", PASSWORD).await.unwrap();

    let mut auth = AuthClient::connect(servers.auth).await.unwrap();
    assert_eq!(auth.server_hello().auth_version, 16042);
    assert_eq!(auth.server_hello().connection_type, 3);

    let AuthOutcome::Accepted { messages, realm } = auth.login(EMAIL, &token).await.unwrap() else {
        panic!("login denied");
    };
    assert_eq!(messages.messages.len(), 1);
    assert_eq!(messages.messages[0].messages, ["Welcome", "", "Bienvenue", "", ""]);
    assert_eq!(realm.address, 0x7F00_0001);
    assert_eq!(realm.port, servers._world.local_addr().unwrap().port());
    assert_eq!(realm.account_id, servers.account_id);
    assert_eq!(realm.realm_name, "StarCore");
    assert_eq!(realm.realm_type, RealmType::Pvp);

    // The world server will find the account by this key.
    let stored = servers.store.account(servers.account_id).unwrap();
    assert_eq!(stored.session_key, starcore_protocol::Guid(realm.session_key).to_hex());
    assert!(servers.store.account_by_session_key(EMAIL, &stored.session_key).await.unwrap().is_some());
}

#[tokio::test]
async fn wrong_password_is_refused_over_the_wire() {
    let servers = Servers::start().await;
    let mut sts = StsClient::connect(servers.sts).await.unwrap();
    assert!(matches!(sts.login(EMAIL, "wrong").await, Err(ClientError::Refused)));
    // The connection stays usable, as with NexusForever.
    assert!(sts.login(EMAIL, PASSWORD).await.is_ok());
}

#[tokio::test]
async fn auth_denials() {
    let servers = Servers::start().await;
    let denied = |outcome| match outcome {
        AuthOutcome::Denied(denied) => denied,
        AuthOutcome::Accepted { .. } => panic!("login accepted"),
    };

    // Unknown token.
    let mut auth = AuthClient::connect(servers.auth).await.unwrap();
    let result = denied(auth.login(EMAIL, "00000000-0000-0000-0000-000000000000").await.unwrap());
    assert_eq!(result.result, LoginResult::ErrorInvalidToken);

    // Suspended for about two days, then banned.
    let token = servers.game_token().await;
    let now = Local::now().naive_local();
    servers.store.add_suspension(servers.account_id, Suspension { start: now, end: Some(now + Days::hours(48)) });
    let result = denied(AuthClient::connect(servers.auth).await.unwrap().login(EMAIL, &token).await.unwrap());
    assert_eq!(result.result, LoginResult::AccountSuspended);
    assert!((1.9..=2.0).contains(&result.suspended_days), "{}", result.suspended_days);
    servers.store.add_suspension(servers.account_id, Suspension { start: now, end: None });
    let result = denied(AuthClient::connect(servers.auth).await.unwrap().login(EMAIL, &token).await.unwrap());
    assert_eq!(result.result, LoginResult::ErrorAccountBanned);
}

#[tokio::test]
async fn no_realm_online_and_wrong_build() {
    let servers = Servers::start().await;
    let token = servers.game_token().await;

    let mut hello = starcore_protocol::messages::auth::ClientHelloAuth {
        build: 16041,
        account: EMAIL.into(),
        game_token: token.parse().unwrap(),
        ..Default::default()
    };
    let mut auth = AuthClient::connect(servers.auth).await.unwrap();
    let AuthOutcome::Denied(result) = auth.login_with(&hello).await.unwrap() else { panic!("login accepted") };
    assert_eq!(result.result, LoginResult::ClientServerVersionMismatch);

    // Point the only realm at a closed port.
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_port = closed.local_addr().unwrap().port();
    drop(closed);
    let store = MemoryAuthStore::new();
    let (salt, verifier) = generate_salt_and_verifier(EMAIL, PASSWORD).unwrap();
    let id = store.add_account(EMAIL, &salt, &verifier);
    store.set_game_token(id, &hello.game_token.to_hex()).await.unwrap();
    store.add_realm(Realm { id: 1, name: "Down".into(), host: "127.0.0.1".into(), port: closed_port, realm_type: 0 });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let shutdown = CancellationToken::new();
    tokio::spawn(starcore_auth::serve(listener, store, AuthConfig::default(), shutdown.clone()));

    hello.build = 16042;
    let AuthOutcome::Denied(result) = AuthClient::connect(address).await.unwrap().login_with(&hello).await.unwrap()
    else {
        panic!("login accepted")
    };
    assert_eq!(result.result, LoginResult::NoRealmsAvailableAtThisTime);
    shutdown.cancel();
}
