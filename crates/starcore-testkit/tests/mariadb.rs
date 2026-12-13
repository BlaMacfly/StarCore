//! StarCore against a real MariaDB carrying NexusForever's auth schema: every query of `AuthDatabase`, then the whole
//! login (STS, then Auth) backed by it.
//!
//! Needs MariaDB binaries: set `STARCORE_TEST_MARIADB_BIN` (e.g. `..\Server\Database\mariadb\bin`) and run
//! `cargo test -p starcore-testkit --test mariadb -- --include-ignored`. The server is a disposable instance on an
//! ephemeral port, never StarHome's.

use starcore_auth::AuthConfig;
use starcore_crypto::srp6::generate_salt_and_verifier;
use starcore_database::schema::SchemaStatus;
use starcore_database::{AuthDatabase, AuthStore, DatabaseConfig, DbError, Realm};
use starcore_protocol::messages::auth::LoginResult;
use starcore_sts::StsConfig;
use starcore_testkit::mariadb::{BIN_VARIABLE, DisposableMariaDb};
use starcore_testkit::{AuthClient, AuthOutcome, StsClient};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const EMAIL: &str = "player@example.com";
const PASSWORD: &str = "correct horse battery staple";

async fn count(db: &AuthDatabase, table: &str) -> i64 {
    let sql = match table {
        "account_role" => "SELECT COUNT(*) FROM account_role",
        "account_suspension" => "SELECT COUNT(*) FROM account_suspension",
        _ => unreachable!(),
    };
    sqlx::query_scalar(sql).fetch_one(db.pool()).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs MariaDB binaries: set STARCORE_TEST_MARIADB_BIN and run with --include-ignored"]
async fn auth_database_and_login_on_mariadb() {
    let bin = DisposableMariaDb::bin_from_env().unwrap_or_else(|| panic!("set {BIN_VARIABLE}"));
    let server = tokio::task::spawn_blocking(move || DisposableMariaDb::start(&bin)).await.unwrap().unwrap();
    server.create_auth_database("nexus_forever_auth").unwrap();
    let config = DatabaseConfig {
        port: server.port(),
        user: server.user().into(),
        password: server.password().into(),
        ..Default::default()
    };
    let db = AuthDatabase::connect(&config).await.unwrap();
    assert_eq!(db.check_schema().await.unwrap(), SchemaStatus::Expected);

    // Accounts: creation, case-insensitive lookups and uniqueness (utf8mb4_general_ci).
    let (salt, verifier) = generate_salt_and_verifier(EMAIL, PASSWORD).unwrap();
    let id = db.create_account(EMAIL, &salt, &verifier, 1).await.unwrap();
    assert!(matches!(db.create_account("PLAYER@example.com", &salt, &verifier, 1).await, Err(DbError::Integrity(_))));
    let account = db.account_by_email("Player@Example.COM").await.unwrap().unwrap();
    assert_eq!((account.id, account.salt.as_str(), account.verifier.as_str()), (id, salt.as_str(), verifier.as_str()));
    assert!(db.account_by_email("nobody@example.com").await.unwrap().is_none());
    let listed = db.list_accounts().await.unwrap();
    assert_eq!((listed.len(), listed[0].roles.as_slice()), (1, [1].as_slice()));
    assert!(listed[0].created.is_some());

    // Tokens, keys and suspensions.
    db.set_game_token(id, "0123456789ABCDEF0123456789ABCDEF").await.unwrap();
    let (account, suspensions) =
        db.account_by_game_token(EMAIL, "0123456789abcdef0123456789abcdef").await.unwrap().unwrap();
    assert_eq!((account.id, suspensions.len()), (id, 0));
    server
        .sql(
            Some("nexus_forever_auth"),
            &format!("INSERT INTO account_suspension (id, endTime, Reason) VALUES ({id}, NULL, 'test');"),
        )
        .unwrap();
    let (_, suspensions) = db.account_by_game_token(EMAIL, "0123456789ABCDEF0123456789ABCDEF").await.unwrap().unwrap();
    assert_eq!(suspensions.len(), 1);
    assert_eq!(suspensions[0].end, None);
    db.set_session_key(id, "FEDCBA9876543210FEDCBA9876543210").await.unwrap();
    assert!(db.account_by_session_key(EMAIL, "FEDCBA9876543210FEDCBA9876543210").await.unwrap().is_some());

    // Realms and realm messages: NexusForever's seed rows.
    let realms = db.realms().await.unwrap();
    let seeded = Realm { id: 1, name: "NexusForever".into(), host: "127.0.0.1".into(), port: 24000, realm_type: 0 };
    assert_eq!(realms, [seeded]);
    let messages = db.realm_messages().await.unwrap();
    assert_eq!(messages.iter().map(|m| (m.index, m.language)).collect::<Vec<_>>(), [(0, 0), (0, 1)]);

    // The whole login against this database, with a listener standing in for the world server.
    let world = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let world_port = world.local_addr().unwrap().port();
    server.sql(Some("nexus_forever_auth"), &format!("UPDATE server SET port = {world_port} WHERE id = 1;")).unwrap();
    let shutdown = CancellationToken::new();
    let sts_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let auth_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (sts, auth) = (sts_listener.local_addr().unwrap(), auth_listener.local_addr().unwrap());
    tokio::spawn(starcore_sts::serve(sts_listener, db.clone(), StsConfig::default(), shutdown.clone()));
    tokio::spawn(starcore_auth::serve(auth_listener, db.clone(), AuthConfig::default(), shutdown.clone()));

    let token = StsClient::connect(sts).await.unwrap().login(EMAIL, PASSWORD).await.unwrap();
    match AuthClient::connect(auth).await.unwrap().login(EMAIL, &token).await.unwrap() {
        AuthOutcome::Denied(denied) => assert_eq!(denied.result, LoginResult::ErrorAccountBanned),
        AuthOutcome::Accepted { .. } => panic!("a banned account logged in"),
    }
    server.sql(Some("nexus_forever_auth"), "DELETE FROM account_suspension;").unwrap();
    let AuthOutcome::Accepted { messages, realm } =
        AuthClient::connect(auth).await.unwrap().login(EMAIL, &token).await.unwrap()
    else {
        panic!("login denied");
    };
    assert_eq!(messages.messages.len(), 1);
    assert!(messages.messages[0].messages[1].starts_with("Willkommen"));
    assert_eq!((realm.address, realm.port, realm.account_id), (0x7F00_0001, world_port, id));
    let stored = db.account_by_email(EMAIL).await.unwrap().unwrap();
    assert_eq!(stored.session_key, starcore_protocol::Guid(realm.session_key).to_hex());
    assert_eq!(stored.game_token, token.parse::<starcore_protocol::Guid>().unwrap().to_hex());
    shutdown.cancel();

    // Deletion takes the account's rows in other tables with it.
    server
        .sql(Some("nexus_forever_auth"), &format!("INSERT INTO account_suspension (id, Reason) VALUES ({id}, 'x');"))
        .unwrap();
    assert!(db.delete_account("PLAYER@EXAMPLE.COM").await.unwrap());
    assert!(!db.delete_account(EMAIL).await.unwrap());
    assert_eq!((count(&db, "account_role").await, count(&db, "account_suspension").await), (0, 0));
    db.pool().close().await;
}
