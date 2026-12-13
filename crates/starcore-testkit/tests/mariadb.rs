//! StarCore against a real MariaDB carrying NexusForever's auth and character schemas: every query of `AuthDatabase`
//! and `CharacterDatabase`, then the whole login (STS, Auth, World) backed by them.
//!
//! Needs MariaDB binaries: set `STARCORE_TEST_MARIADB_BIN` (e.g. `..\Server\Database\mariadb\bin`) and run
//! `cargo test -p starcore-testkit --test mariadb -- --include-ignored`. The server is a disposable instance on an
//! ephemeral port, never StarHome's.

use starcore_auth::AuthConfig;
use starcore_crypto::srp6::generate_salt_and_verifier;
use starcore_database::rbac::permission;
use starcore_database::schema::SchemaStatus;
use starcore_database::{
    AuthDatabase, AuthStore, CharacterDatabase, CharacterStore, DatabaseConfig, DbError, EquippedItem, Realm,
};
use starcore_protocol::messages::auth::LoginResult;
use starcore_protocol::messages::world::AccountTier;
use starcore_sts::StsConfig;
use starcore_testkit::mariadb::{BIN_VARIABLE, DisposableMariaDb};
use starcore_testkit::{AuthClient, AuthOutcome, StsClient, WorldClient};
use starcore_world::session::World;
use starcore_world::{GameData, WorldConfig};
use std::sync::Arc;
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

fn config(server: &DisposableMariaDb, name: &str) -> DatabaseConfig {
    DatabaseConfig {
        port: server.port(),
        user: server.user().into(),
        password: server.password().into(),
        name: name.into(),
        ..Default::default()
    }
}

async fn start_server() -> DisposableMariaDb {
    let bin = DisposableMariaDb::bin_from_env().unwrap_or_else(|| panic!("set {BIN_VARIABLE}"));
    tokio::task::spawn_blocking(move || DisposableMariaDb::start(&bin)).await.unwrap().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs MariaDB binaries: set STARCORE_TEST_MARIADB_BIN and run with --include-ignored"]
async fn auth_database_and_login_on_mariadb() {
    let server = start_server().await;
    server.create_auth_database("nexus_forever_auth").unwrap();
    let db = AuthDatabase::connect(&config(&server, "nexus_forever_auth")).await.unwrap();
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

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs MariaDB binaries: set STARCORE_TEST_MARIADB_BIN and run with --include-ignored"]
async fn world_database_and_character_list_on_mariadb() {
    let server = start_server().await;
    server.create_auth_database("nexus_forever_auth").unwrap();
    server.create_character_database("nexus_forever_character").unwrap();
    let auth = AuthDatabase::connect(&config(&server, "nexus_forever_auth")).await.unwrap();
    let characters = CharacterDatabase::connect(&config(&server, "nexus_forever_character")).await.unwrap();
    assert_eq!(characters.check_schema().await.unwrap(), SchemaStatus::Expected);

    // Account data: currencies, entitlements, unlocks, permissions through roles and grants.
    let (salt, verifier) = generate_salt_and_verifier(EMAIL, PASSWORD).unwrap();
    let id = auth.create_account(EMAIL, &salt, &verifier, 1).await.unwrap();
    let auth_sql = |sql: String| server.sql(Some("nexus_forever_auth"), &sql).unwrap();
    auth_sql(format!(
        "INSERT INTO account_currency VALUES ({id}, 11, 5), ({id}, 6, 1500); \
         INSERT INTO account_entitlement VALUES ({id}, 12, 3); \
         INSERT INTO account_generic_unlock (id, entry) VALUES ({id}, 77), ({id}, 3);"
    ));
    let data = auth.account_data(id, 1).await.unwrap();
    assert_eq!(data.currencies, [(6, 1500), (11, 5)]);
    assert_eq!(data.entitlements, [(12, 3)]);
    assert_eq!(data.generic_unlocks, [3, 77]);
    assert!(data.permissions.is_empty(), "Player has no permission rows");
    auth_sql("INSERT INTO role_permission VALUES (1, 10001);".into());
    assert_eq!(auth.account_data(id, 1).await.unwrap().permissions, [permission::SIGNATURE].into());
    auth_sql(format!(
        "DELETE FROM role_permission; DELETE FROM account_role; INSERT INTO account_role VALUES ({id}, 3);"
    ));
    let admin = auth.account_data(id, 1).await.unwrap().permissions;
    assert_eq!(admin, [1, 2, permission::SIGNATURE, permission::GM_FLAG].into(), "exclusive role: every permission");
    auth_sql(format!("DELETE FROM account_role; INSERT INTO account_permission VALUES ({id}, 10003);"));
    assert_eq!(auth.account_data(id, 1).await.unwrap().permissions, [permission::GM_FLAG].into());
    assert_eq!(auth.account_data(id, 3).await.unwrap().permissions.len(), 4, "the default role applies");

    // Characters: live ones only, with appearance, bones, level stat and equipped items.
    server
        .sql(
            Some("nexus_forever_character"),
            &format!(
                "INSERT INTO `character` (id, accountId, name, originalName, sex, race, class, level, factionId, \
                 activePath, worldId, worldZoneId, locationX, locationY, locationZ, lastOnline) VALUES \
                 (20, {id}, 'Étoile', 'Étoile', 1, 4, 3, 1, 167, 2, 870, 1234, 1.5, 2.5, 3.5, '2026-01-02 03:04:05'), \
                 (10, {id}, 'Second', 'Second', 0, 1, 1, 3, 166, 0, 0, 0, 0, 0, 0, NULL), \
                 (30, {id}, 'Gone', 'Gone', 0, 1, 1, 3, 166, 0, 0, 0, 0, 0, 0, NULL), \
                 (40, {other}, 'Other', 'Other', 0, 1, 1, 3, 166, 0, 0, 0, 0, 0, 0, NULL); \
                 UPDATE `character` SET deleteTime = NOW() WHERE id = 30; \
                 INSERT INTO character_appearance VALUES (20, 101, 900), (20, 100, 800); \
                 INSERT INTO character_bone VALUES (20, 1, -0.5), (20, 0, 0.25); \
                 INSERT INTO character_stats VALUES (20, 10, 0, 15), (20, 1, 0, 99); \
                 INSERT INTO item (id, ownerId, location, bagIndex, itemId) VALUES \
                 (1, 20, 0, 2, 555), (2, 20, 0, 0, 444), (3, 20, 1, 0, 333);",
                other = id + 1
            ),
        )
        .unwrap();
    let list = characters.characters(id).await.unwrap();
    assert_eq!(list.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Second", "Étoile"]);
    let star = &list[1];
    assert_eq!((star.sex, star.race, star.class, star.level, star.faction_id, star.active_path), (1, 4, 3, 1, 167, 2));
    assert_eq!((star.world_id, star.world_zone_id, star.location), (870, 1234, [1.5, 2.5, 3.5]));
    assert_eq!(star.active_costume_index, -1);
    assert_eq!(star.last_online.unwrap().to_string(), "2026-01-02 03:04:05");
    assert_eq!(star.appearance, [(100, 800), (101, 900)]);
    assert_eq!(star.bones, [0.25, -0.5]);
    assert_eq!(star.level_stat, Some(15.0));
    let equipped = [EquippedItem { bag_index: 0, item_id: 444 }, EquippedItem { bag_index: 2, item_id: 555 }];
    assert_eq!(star.equipped, equipped);
    assert!(list[0].appearance.is_empty() && list[0].level_stat.is_none());

    // The whole chain down to the character screen.
    let shutdown = CancellationToken::new();
    let (sts_listener, auth_listener, world_listener) = (
        TcpListener::bind("127.0.0.1:0").await.unwrap(),
        TcpListener::bind("127.0.0.1:0").await.unwrap(),
        TcpListener::bind("127.0.0.1:0").await.unwrap(),
    );
    let (sts, auth_address, world) =
        (sts_listener.local_addr().unwrap(), auth_listener.local_addr().unwrap(), world_listener.local_addr().unwrap());
    auth_sql(format!("UPDATE server SET port = {} WHERE id = 1;", world.port()));
    tokio::spawn(starcore_sts::serve(sts_listener, auth.clone(), StsConfig::default(), shutdown.clone()));
    tokio::spawn(starcore_auth::serve(auth_listener, auth.clone(), AuthConfig::default(), shutdown.clone()));
    let state = World {
        auth: auth.clone(),
        characters: characters.clone(),
        game: Arc::new(GameData::default()),
        config: WorldConfig::default(),
    };
    tokio::spawn(starcore_world::serve(world_listener, state, shutdown.clone()));

    let token = StsClient::connect(sts).await.unwrap().login(EMAIL, PASSWORD).await.unwrap();
    let AuthOutcome::Accepted { realm, .. } =
        AuthClient::connect(auth_address).await.unwrap().login(EMAIL, &token).await.unwrap()
    else {
        panic!("login denied");
    };
    let mut client = WorldClient::connect(world).await.unwrap();
    client.hello_realm(realm.account_id, EMAIL, realm.session_key).await.unwrap();
    let screen = client.character_list().await.unwrap();
    assert_eq!(screen.list.characters.len(), 2);
    assert_eq!(screen.max_level.level, 15);
    assert_eq!(screen.tier.tier, AccountTier::Basic);
    assert_eq!(screen.entitlements.entitlements.len(), 1);
    assert_eq!(client.realm_list().await.unwrap().realms[0].realm_name, "NexusForever");
    shutdown.cancel();
    auth.pool().close().await;
    characters.pool().close().await;
}
