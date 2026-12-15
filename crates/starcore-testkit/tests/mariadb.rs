//! StarCore against a real MariaDB carrying NexusForever's auth, character, world and chat schemas: every query of
//! `AuthDatabase`, `CharacterDatabase`, `WorldDatabase` and `ChatDatabase`, then the whole login (STS, Auth, World)
//! backed by them.
//!
//! Needs MariaDB binaries: set `STARCORE_TEST_MARIADB_BIN` (e.g. `..\Server\Database\mariadb\bin`) and run
//! `cargo test -p starcore-testkit --test mariadb -- --include-ignored`. The server is a disposable instance on an
//! ephemeral port, never StarHome's.

use starcore_auth::AuthConfig;
use starcore_command::{Commands, Shutdown};
use starcore_crypto::srp6::generate_salt_and_verifier;
use starcore_database::rbac::{permission, role};
use starcore_database::schema::SchemaStatus;
use starcore_database::{
    AccountFriendshipRow, AccountInviteRow, ActionShortcut, AuthDatabase, AuthStore, BaseProperty, CharacterDatabase,
    CharacterPosition, CharacterQuest, CharacterStore, ChatChannelRow, ChatCharacter, ChatDatabase, ChatMemberRow,
    ChatStore, ChatWrite, DatabaseConfig, DbError, DeletionBlockers, EquippedItem, ExtraCost, FriendAccountRow,
    FriendCharacterRow, FriendDatabase, FriendInviteRow, FriendRows, FriendStore, FriendWrite, FriendshipRow,
    GroupCharacter, GroupCharacterRow, GroupDatabase, GroupMemberRow, GroupRow, GroupRows, GroupSettings, GroupStore,
    GroupWrite, GuildCharacterRow, GuildDataRow, GuildMemberRow, GuildRankRow, GuildRow, GuildRows, GuildStore,
    GuildWrite, ItemChanges, Letter, LogoutSave, LootGroup, LootItem, LootTables, MailWrite, NewCharacter, NewItem,
    QuestChanges, Realm, Vendor, VendorCategory, VendorItem, WorldDatabase, WorldEntity, WorldStore,
};
use starcore_protocol::messages::auth::LoginResult;
use starcore_protocol::messages::world::AccountTier;
use starcore_soap::SoapConfig;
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

/// One SOAP `executeCommand` call with HTTP Basic credentials (`email:password`); the raw answer.
async fn soap_request(address: std::net::SocketAddr, credentials: &str, command: &str) -> String {
    use base64::Engine;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let body = format!(
        r#"<?xml version="1.0"?><SOAP-ENV:Envelope xmlns:SOAP-ENV="http://schemas.xmlsoap.org/soap/envelope/" xmlns:ns1="urn:TC"><SOAP-ENV:Body><ns1:executeCommand><command>{command}</command></ns1:executeCommand></SOAP-ENV:Body></SOAP-ENV:Envelope>"#
    );
    let request = format!(
        "POST / HTTP/1.1\r\nAuthorization: Basic {}\r\nContent-Length: {}\r\n\r\n{body}",
        base64::engine::general_purpose::STANDARD.encode(credentials),
        body.len()
    );
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    answer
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
    let id = db.create_account(EMAIL, &salt, &verifier, 1).await.unwrap().unwrap();
    assert_eq!(db.create_account("PLAYER@example.com", &salt, &verifier, 1).await.unwrap(), None, "email taken");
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
    // NexusForever's table has English and German only: the French and Chinese clients find an empty text.
    assert_eq!(messages.messages[0].messages[2..], ["", "", ""]);
    assert_eq!((realm.address, realm.port, realm.account_id), (0x7F00_0001, world_port, id));
    let stored = db.account_by_email(EMAIL).await.unwrap().unwrap();
    assert_eq!(stored.session_key, starcore_protocol::Guid(realm.session_key).to_hex());
    assert_eq!(stored.game_token, token.parse::<starcore_protocol::Guid>().unwrap().to_hex());
    shutdown.cancel();
    let shutdown = CancellationToken::new();

    // Roles, the Console role's permissions and a SOAP command backed by this database.
    assert_eq!(db.account_data(id, 1).await.unwrap().roles, [1]);
    let console = db.role_permissions(role::CONSOLE).await.unwrap();
    assert!(console.contains(&permission::ACCOUNT) && console.contains(&permission::ACCOUNT_CREATE));
    assert!(db.role_permissions(role::PLAYER).await.unwrap().is_empty(), "no role_permission rows");
    let (salt, verifier) = generate_salt_and_verifier("admin@example.com", "admin pass").unwrap();
    let admin = db.create_account("admin@example.com", &salt, &verifier, role::ADMINISTRATOR).await.unwrap().unwrap();
    assert_eq!(db.account_data(admin, 1).await.unwrap().roles, [role::ADMINISTRATOR]);
    let soap_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let soap = soap_listener.local_addr().unwrap();
    let commands = Commands::new(db.clone(), 1, Shutdown::new(shutdown.clone()));
    let soap_task = tokio::spawn(starcore_soap::serve(
        soap_listener,
        db.clone(),
        commands,
        SoapConfig::default(),
        shutdown.clone(),
    ));
    let answer = soap_request(soap, "admin@example.com:admin pass", "account create Soap@Example.com secret").await;
    assert!(answer.starts_with("HTTP/1.1 200 OK"), "{answer}");
    assert!(answer.contains("<result>Account soap@example.com created successfully&#xD;\n</result>"), "{answer}");
    let created = db.account_by_email("soap@example.com").await.unwrap().unwrap();
    assert_eq!(db.account_data(created.id, 1).await.unwrap().roles, [1], "the default role");
    shutdown.cancel();
    soap_task.await.unwrap();

    // Deletion takes the account's rows in other tables with it.
    server
        .sql(Some("nexus_forever_auth"), &format!("INSERT INTO account_suspension (id, Reason) VALUES ({id}, 'x');"))
        .unwrap();
    assert!(db.delete_account("PLAYER@EXAMPLE.COM").await.unwrap());
    assert!(!db.delete_account(EMAIL).await.unwrap());
    assert_eq!((count(&db, "account_role").await, count(&db, "account_suspension").await), (2, 0), "the admins'");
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
    let id = auth.create_account(EMAIL, &salt, &verifier, 1).await.unwrap().unwrap();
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
    let state = World::new(auth.clone(), characters.clone(), Arc::new(GameData::default()), WorldConfig::default())
        .await
        .unwrap();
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

    // Creation: start locations (NexusForever's seed), ids, counts, names, one transaction for every row.
    let starts = characters.start_locations().await.unwrap();
    assert_eq!(starts.len(), 24);
    let novice = starts.iter().find(|l| (l.race, l.faction, l.creation_start) == (1, 167, 4)).unwrap();
    assert_eq!((novice.world_id, novice.position), (3460, [29.1286, -853.8716, -560.188]));
    assert_eq!(characters.max_ids().await.unwrap(), (40, 3));
    assert_eq!(characters.character_count(id).await.unwrap(), 2);
    assert!(characters.name_exists("étoile").await.unwrap(), "the collation ignores case");
    assert!(!characters.name_exists("Nobody").await.unwrap());
    let card = characters.character_card_by_name("étoile").await.unwrap().expect("found ignoring case");
    assert_eq!(card.name.to_lowercase(), "étoile");
    assert_eq!(characters.character_card(card.id).await.unwrap(), Some(card));
    assert_eq!(characters.character_card_by_name("Nobody").await.unwrap(), None);
    let new = NewCharacter {
        id: 41,
        account_id: id,
        name: "Nouvelle Étoile".into(),
        race: 1,
        sex: 0,
        class: 1,
        faction_id: 167,
        active_path: 2,
        total_xp: 0,
        world_id: 3460,
        location: [29.1286, -853.8716, -560.188],
        paths: (0..4).map(|p| (p, p == 2)).collect(),
        customisations: vec![(1, 5), (3, 0)],
        appearance: vec![(20, 77)],
        bones: vec![0.5, -0.25],
        spells: vec![(5000, 1)],
        shortcuts: vec![ActionShortcut { spec_index: 0, location: 0, shortcut_type: 4, object_id: 5000, tier: 1 }],
        stats: vec![(0, 800.0), (10, 1.0)],
        items: vec![NewItem {
            id: 4,
            item_id: 100,
            location: 0,
            bag_index: 0,
            stack_count: 1,
            durability: 1.0,
            ..Default::default()
        }],
    };
    characters.create_character(&new).await.unwrap();
    assert!(matches!(characters.create_character(&new).await, Err(DbError::Sql(_))), "same id: nothing written");
    let listed = characters.characters(id).await.unwrap();
    let created = listed.iter().find(|c| c.id == 41).unwrap();
    assert_eq!((created.name.as_str(), created.level, created.active_costume_index), ("Nouvelle Étoile", 0, -1));
    assert_eq!(
        (created.appearance.as_slice(), created.bones.as_slice()),
        ([(20, 77)].as_slice(), [0.5, -0.25].as_slice())
    );
    assert_eq!(
        (created.level_stat, created.equipped.as_slice()),
        (Some(1.0), [EquippedItem { bag_index: 0, item_id: 100 }].as_slice())
    );
    let character_sql = |sql: &str| server.sql(Some("nexus_forever_character"), sql).unwrap();
    character_sql(
        "CREATE TABLE counts AS SELECT \
         (SELECT COUNT(*) FROM character_path WHERE id = 41 AND unlocked = 1 AND path = 2) AS unlocked_path, \
         (SELECT COUNT(*) FROM character_path WHERE id = 41) AS paths, \
         (SELECT COUNT(*) FROM character_customisation WHERE id = 41) AS customisations, \
         (SELECT COUNT(*) FROM character_spell WHERE id = 41) AS spells, \
         (SELECT COUNT(*) FROM character_action_set_shortcut WHERE id = 41) AS shortcuts, \
         (SELECT COUNT(*) FROM `character` WHERE id = 41 AND activePath = 2 AND totalXp = 0 AND worldId = 3460) AS row_ok;",
    );
    let counts: (i64, i64, i64, i64, i64, i64) =
        sqlx::query_as("SELECT unlocked_path, paths, customisations, spells, shortcuts, row_ok FROM counts")
            .fetch_one(characters.pool())
            .await
            .unwrap();
    assert_eq!(counts, (1, 4, 2, 1, 1, 1));
    assert_eq!(characters.max_ids().await.unwrap(), (41, 4));

    // Everything needed to enter the world, read back as written.
    character_sql("INSERT INTO character_currency VALUES (41, 1, 250), (41, 3, 7);");
    let details = characters.character_details(id, 41).await.unwrap().unwrap();
    assert_eq!(details.character, new);
    assert_eq!(details.currencies, [(1, 250), (3, 7)]);
    assert_eq!((details.active_costume_index, details.rotation, details.world_zone_id), (-1, [0.0; 3], 0));
    assert_eq!(details.path_xp, [(0, 0), (1, 0), (2, 0), (3, 0)]);
    assert!(details.path_activated.is_some());
    assert_eq!(characters.character_details(id + 1, 41).await.unwrap(), None, "another account's");
    assert_eq!(characters.character_details(id, 30).await.unwrap(), None, "deleted");

    // Entering and leaving the world.
    let base = characters.base_properties().await.unwrap();
    assert_eq!(base.len(), 6);
    assert_eq!(
        base[5],
        BaseProperty { kind: 1, subtype: 1, property: 7, mod_type: 3, value: 20.5 },
        "ordered by type, subtype, property"
    );
    characters.set_online(41).await.unwrap();
    // A stack in the inventory, and another character's item.
    character_sql(
        "INSERT INTO item (id, ownerId, itemId, location, bagIndex, stackCount, durability) VALUES \
         (5, 41, 200, 1, 3, 10, 1), (7, 20, 300, 1, 0, 1, 1);",
    );
    let item = |id, item_id, location, bag_index, stack_count| NewItem {
        id,
        item_id,
        location,
        bag_index,
        stack_count,
        durability: 1.0,
        ..Default::default()
    };
    let save = LogoutSave {
        position: CharacterPosition {
            world_id: 870,
            world_zone_id: 1234,
            location: [1.5, -2.25, 300.125],
            rotation: [0.5, 0.0, 0.0],
        },
        time_played_total: 3600,
        time_played_level: 60,
        last_online: chrono::NaiveDate::from_ymd_opt(2026, 12, 13).unwrap().and_hms_opt(20, 30, 0).unwrap(),
        // The equipped item taken off, the stack destroyed, a new item; the other character's item is not touched.
        items: ItemChanges {
            created: vec![item(6, 200, 1, 1, 3)],
            changed: vec![item(4, 100, 1, 0, 1), item(7, 300, 1, 5, 1)],
            deleted: vec![5, 7],
        },
        level: 4,
        total_xp: 3210,
        rest_bonus_xp: 120,
        // Credits updated, war coins new; elder gems (3) as they were.
        currencies: vec![(1, 4_000_000_000_000), (3, 7), (15, 12)],
        // A quest under way with two objectives, a completed daily one; a quest that is not there to delete.
        quests: QuestChanges {
            saved: vec![
                CharacterQuest {
                    quest_id: 5123,
                    state: 1,
                    flags: 2,
                    timer: Some(90_000),
                    objectives: vec![(0, 3), (1, 1000)],
                    ..Default::default()
                },
                CharacterQuest {
                    quest_id: 12,
                    state: 3,
                    reset: chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap().and_hms_opt(10, 0, 0),
                    ..Default::default()
                },
            ],
            deleted: vec![77],
        },
    };
    characters.save_logout(41, &save).await.unwrap();
    let details = characters.character_details(id, 41).await.unwrap().unwrap();
    assert_eq!(
        (details.character.world_id, details.character.location, details.rotation, details.world_zone_id),
        (870, [1.5, -2.25, 300.125], [0.5, 0.0, 0.0], 1234)
    );
    assert_eq!((details.time_played_total, details.time_played_level), (3600, 60));
    assert_eq!(details.character.items, [item(4, 100, 1, 0, 1), item(6, 200, 1, 1, 3)]);
    let (other,): (u32,) = sqlx::query_as("SELECT bagIndex FROM item WHERE id = 7 AND ownerId = 20")
        .fetch_one(characters.pool())
        .await
        .unwrap();
    assert_eq!(other, 0, "another character's item is neither moved nor deleted");
    let (online, last_online): (i8, Option<chrono::NaiveDateTime>) =
        sqlx::query_as("SELECT isOnline, lastOnline FROM `character` WHERE id = 41")
            .fetch_one(characters.pool())
            .await
            .unwrap();
    assert_eq!((online, last_online), (0, Some(save.last_online)));
    assert_eq!((details.character.total_xp, details.rest_bonus_xp), (3210, 120));
    assert_eq!(details.last_online, Some(save.last_online));
    assert!(details.character.stats.contains(&(10, 4.0)), "the Level stat, created");
    assert_eq!(details.currencies, [(1, 4_000_000_000_000), (3, 7), (15, 12)]);
    assert_eq!(details.quests, [save.quests.saved[1].clone(), save.quests.saved[0].clone()], "by quest id");
    // Once more, a level up, the items as they are; the quest under way moves on, the completed one is dropped.
    let moved_on =
        CharacterQuest { state: 2, flags: 0, timer: None, objectives: vec![(0, 5)], ..save.quests.saved[0].clone() };
    let quests = QuestChanges { saved: vec![moved_on], deleted: vec![12] };
    let save = LogoutSave { level: 5, items: ItemChanges::default(), quests, ..save };
    characters.save_logout(41, &save).await.unwrap();
    let details = characters.character_details(id, 41).await.unwrap().unwrap();
    assert_eq!(
        details.quests,
        [CharacterQuest { quest_id: 5123, state: 2, objectives: vec![(0, 5), (1, 1000)], ..Default::default() }],
        "objectives updated one by one, the deleted quest gone with its objectives"
    );
    let (objectives,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM character_quest_objective WHERE id = 41")
        .fetch_one(characters.pool())
        .await
        .unwrap();
    assert_eq!(objectives, 2);
    assert_eq!(details.character.stats.iter().filter(|(stat, _)| *stat == 10).count(), 1);
    assert!(details.character.stats.contains(&(10, 5.0)), "the Level stat, updated");

    // Account currencies are spent only when there is enough.
    assert!(auth.spend_currency(id, 11, 3).await.unwrap());
    assert!(!auth.spend_currency(id, 11, 3).await.unwrap());
    assert!(!auth.spend_currency(id, 13, 1).await.unwrap(), "no such currency row");
    assert_eq!(auth.account_data(id, 1).await.unwrap().currencies, [(6, 1500), (11, 2)]);

    // Deletion: blockers, then NexusForever's soft delete.
    assert_eq!(characters.deletion_blockers(id, 20).await.unwrap(), Some(DeletionBlockers::default()));
    assert_eq!(characters.deletion_blockers(id, 40).await.unwrap(), None, "another account's character");
    assert_eq!(characters.deletion_blockers(id, 30).await.unwrap(), None, "already deleted");
    character_sql(
        "INSERT INTO character_mail (id, recipientId) VALUES (1, 20), (2, 10); \
         INSERT INTO item (id, itemId) VALUES (99, 1); \
         INSERT INTO character_mail_attachment VALUES (1, 0, 99); \
         INSERT INTO guild (id, leaderId, name) VALUES (1, 20, 'Led'), (2, 20, 'Gone'), (3, 10, 'Other'); \
         UPDATE guild SET deleteTime = NOW() WHERE id = 2; \
         INSERT INTO guild_member (id, characterId) VALUES (1, 20), (2, 20), (3, 20), (3, 10);",
    );
    let blocked = DeletionBlockers { mail_with_attachments: true, guilds_led: 1 };
    assert_eq!(characters.deletion_blockers(id, 20).await.unwrap(), Some(blocked));
    assert_eq!(
        characters.deletion_blockers(id, 10).await.unwrap(),
        Some(DeletionBlockers { mail_with_attachments: false, guilds_led: 1 })
    );
    let now = chrono::Utc::now().naive_utc();
    assert!(!characters.delete_character(id + 1, 10, now).await.unwrap(), "not the account's character");
    assert!(characters.delete_character(id, 10, now).await.unwrap());
    assert!(!characters.delete_character(id, 10, now).await.unwrap(), "already deleted");
    let (name, original): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT name, originalName FROM `character` WHERE id = 10")
            .fetch_one(characters.pool())
            .await
            .unwrap();
    assert_eq!((name, original.as_deref()), (None, Some("Second")));
    assert!(!characters.name_exists("Second").await.unwrap(), "the name is free again");
    assert_eq!(characters.character_card(10).await.unwrap(), None, "deleted");
    assert_eq!(characters.character_count(id).await.unwrap(), 2);

    auth.pool().close().await;
    characters.pool().close().await;
}

#[tokio::test]
#[ignore = "needs MariaDB binaries: set STARCORE_TEST_MARIADB_BIN and run with --include-ignored"]
async fn letters_on_mariadb() {
    let server = start_server().await;
    server.create_character_database("nexus_forever_character").unwrap();
    let db = CharacterDatabase::connect(&config(&server, "nexus_forever_character")).await.unwrap();
    server
        .sql(
            Some("nexus_forever_character"),
            "INSERT INTO `character` (id, accountId, name, deleteTime) VALUES (10, 1, 'Sender', NULL), \
             (20, 2, 'Recipient', NULL), (30, 1, NULL, '2026-01-01'); \
             INSERT INTO item (id, ownerId, itemId, location, bagIndex, stackCount, charges, durability) VALUES \
             (1, 10, 100, 1, 0, 5, 2, 0.5), (2, 10, 101, 1, 1, 1, 0, 1), (3, 20, 102, 1, 0, 1, 0, 1);",
        )
        .unwrap();
    let at = |day, hour| chrono::NaiveDate::from_ymd_opt(2026, 11, day).unwrap().and_hms_opt(hour, 0, 0).unwrap();
    let item = |id, item_id, location, bag_index| NewItem {
        id,
        item_id,
        location,
        bag_index,
        stack_count: 1,
        durability: 1.0,
        ..Default::default()
    };
    let nowhere = u16::MAX;
    let owner = async |id: u64| -> (Option<u64>, u16, u32) {
        sqlx::query_as("SELECT ownerId, location, bagIndex FROM item WHERE id = ?")
            .bind(id)
            .fetch_one(db.pool())
            .await
            .unwrap()
    };
    let credits = async |id: u64| -> u64 {
        sqlx::query_scalar("SELECT amount FROM character_currency WHERE id = ? AND currencyId = 1")
            .bind(id)
            .fetch_one(db.pool())
            .await
            .unwrap()
    };

    assert_eq!(db.max_mail_id().await.unwrap(), 0);
    assert_eq!(db.letters(20).await.unwrap(), []);

    // A letter with an item the database has and one got since: the sender pays in the same save, and stays online.
    let letter = Letter {
        id: 1,
        recipient_id: 20,
        sender_id: 10,
        subject: "Un colis".into(),
        message: "À bientôt !".into(),
        currency_type: 1,
        currency_amount: 250,
        cash_on_delivery: true,
        delivery_speed: 1,
        create_time: at(1, 12),
        items: vec![
            NewItem { stack_count: 5, charges: 2, durability: 0.5, ..item(1, 100, nowhere, 0) },
            item(4, 103, nowhere, 0),
        ],
        ..Default::default()
    };
    let sender = LogoutSave {
        currencies: vec![(1, 900)],
        items: ItemChanges { changed: vec![item(2, 101, 1, 7)], ..Default::default() },
        ..Default::default()
    };
    db.set_online(10).await.unwrap();
    db.save_mail(Some((10, &sender)), &[MailWrite::Create(letter.clone())]).await.unwrap();
    assert_eq!(db.letters(20).await.unwrap(), std::slice::from_ref(&letter));
    assert_eq!(db.max_mail_id().await.unwrap(), 1);
    assert_eq!((owner(1).await, owner(4).await), ((None, nowhere, 0), (None, nowhere, 0)));
    assert_eq!((owner(2).await, credits(10).await), ((Some(10), 1, 7), 900));
    let online: i8 =
        sqlx::query_scalar("SELECT isOnline FROM `character` WHERE id = 10").fetch_one(db.pool()).await.unwrap();
    assert_eq!(online, 1);
    let blocked = DeletionBlockers { mail_with_attachments: true, guilds_led: 0 };
    assert_eq!(db.deletion_blockers(2, 20).await.unwrap(), Some(blocked));

    // All or nothing: somebody else's item cannot be sent, and what came before it in the save is undone.
    let stolen = Letter { id: 2, recipient_id: 20, items: vec![item(3, 102, nowhere, 0)], ..Default::default() };
    let poorer = LogoutSave { currencies: vec![(1, 1)], ..Default::default() };
    let alone = Letter { id: 3, recipient_id: 20, ..Default::default() };
    db.save_mail(Some((10, &poorer)), &[MailWrite::Create(alone), MailWrite::Create(stolen)]).await.unwrap_err();
    assert_eq!((db.letters(20).await.unwrap().len(), credits(10).await), (1, 900));
    assert_eq!(owner(3).await, (Some(20), 1, 0));

    // Only the recipient changes its letters.
    let update = |recipient_id, flags, settled| MailWrite::Update { id: 1, recipient_id, flags, settled };
    db.save_mail(None, &[update(10, 2, false)]).await.unwrap_err();
    db.save_mail(None, &[MailWrite::Delete { id: 1, recipient_id: 20 }]).await.unwrap_err();
    // Paid, then an item taken into the bag with the save that places it.
    let taken = LogoutSave {
        currencies: vec![(1, 50)],
        items: ItemChanges { changed: vec![item(4, 103, 1, 3)], ..Default::default() },
        ..Default::default()
    };
    let take = |item_id| MailWrite::TakeItem { id: 1, recipient_id: 20, item_id };
    db.save_mail(Some((20, &taken)), &[update(20, 0x0A, true), take(4)]).await.unwrap();
    assert_eq!((owner(4).await, credits(20).await), ((Some(20), 1, 3), 50));
    db.save_mail(Some((20, &taken)), &[take(4)]).await.unwrap_err();
    let left = db.letters(20).await.unwrap().remove(0);
    assert_eq!(left, Letter { flags: 0x0A, settled: true, items: vec![letter.items[0]], ..letter.clone() });

    // Returned as it is: the items stay in it.
    let returned = Letter {
        recipient_id: 10,
        subject: "Retour : Un colis".into(),
        flags: 0x08,
        currency_amount: 0,
        cash_on_delivery: false,
        delivery_speed: 0,
        create_time: at(2, 12),
        ..left
    };
    db.save_mail(None, &[MailWrite::Return { from: 20, letter: returned.clone() }]).await.unwrap();
    assert_eq!(db.letters(20).await.unwrap(), []);
    assert_eq!(db.letters(10).await.unwrap(), [returned]);
    let empty = LogoutSave { currencies: vec![(1, 900)], ..Default::default() };
    let take = MailWrite::TakeItem { id: 1, recipient_id: 10, item_id: 1 };
    db.save_mail(Some((10, &empty)), &[take, MailWrite::Delete { id: 1, recipient_id: 10 }]).await.unwrap();
    assert_eq!((db.letters(10).await.unwrap().len(), owner(1).await.0), (0, Some(10)));

    // What is over: delivered before the date, with something to give back to a character that is still there, or
    // read and empty.
    let sent = |id, sender_id, flags, delivery_speed, hour| Letter {
        id,
        recipient_id: 20,
        sender_id,
        flags,
        delivery_speed,
        create_time: at(3, hour),
        ..Default::default()
    };
    let gives = |letter| Letter { currency_type: 1, currency_amount: 5, ..letter };
    let letters = [
        gives(sent(11, 10, 0, 0, 11)),
        gives(sent(12, 10, 0x08, 0, 11)),                             // not returnable
        gives(sent(13, 30, 0, 0, 11)),                                // its sender is deleted
        gives(sent(14, 10, 0x20, 0, 11)),                             // does not expire
        Letter { sender_type: 2, ..gives(sent(15, 0, 0, 0, 11)) },    // from a game master
        sent(16, 10, 0, 0, 11),                                       // empty, never read
        sent(17, 10, 0x0A, 0, 11),                                    // empty and read
        gives(sent(18, 10, 0, 0, 13)),                                // too recent
        gives(sent(19, 10, 0, 1, 11)),                                // delivered at 12:00
        gives(sent(20, 10, 0, 2, 11)),                                // delivered the day after
        Letter { settled: true, ..gives(sent(21, 10, 0x0A, 0, 11)) }, // read, its credits taken
        Letter { items: vec![item(50, 100, nowhere, 0)], ..sent(22, 10, 0, 0, 11) },
    ];
    db.save_mail(None, &letters.clone().map(MailWrite::Create)).await.unwrap();
    let expired = async |before, after| -> Vec<u64> {
        db.expired_letters(before, after).await.unwrap().iter().map(|letter| letter.id).collect()
    };
    assert_eq!(expired(at(3, 12), 0).await, [11, 17, 21, 22]);
    assert_eq!(expired(at(3, 12), 11).await, [17, 21, 22], "from an id on");
    assert_eq!(expired(at(5, 12), 17).await, [18, 19, 20, 21, 22]);
    assert_eq!(expired(at(3, 11), 0).await, [0; 0]);
    assert_eq!(db.expired_letters(at(3, 12), 21).await.unwrap(), letters[11..]);

    db.pool().close().await;
}

#[tokio::test]
#[ignore = "needs MariaDB binaries: set STARCORE_TEST_MARIADB_BIN and run with --include-ignored"]
async fn world_entities_on_mariadb() {
    let server = start_server().await;
    server.create_world_database("nexus_forever_world").unwrap();
    let world = WorldDatabase::connect(&config(&server, "nexus_forever_world")).await.unwrap();
    assert_eq!(world.check_schema().await.unwrap(), SchemaStatus::Expected);

    server
        .sql(
            Some("nexus_forever_world"),
            "INSERT INTO entity (id, type, creature, world, area, x, y, z, rx, ry, rz, displayInfo, outfitInfo, \
             faction1, faction2, questChecklistIdx, activePropId, worldSocketId) VALUES \
             (20, 0, 23453, 870, 1234, 1.5, -2.5, 3.25, -1.5, 0, 0, 22283, 9032, 171, 171, 0, 0, 0), \
             (10, 4, 70000, 870, 1234, 4, 5, 6, 0, 0, 0, 1, 0, 0, 0, 3, 18446744073709551615, 16383), \
             (30, 0, 1, 870, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0), \
             (40, 0, 1, 22, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0); \
             INSERT INTO entity_stats VALUES (20, 15, 2), (20, 10, 8), (20, 0, 2372), (30, 10, 1); \
             INSERT INTO entity_emote VALUES (20, 418); \
             INSERT INTO entity_vendor (id, sellPriceMultiplier) VALUES (20, 0.5); \
             INSERT INTO entity_vendor_category VALUES (20, 1, 579), (20, 0, 578), (10, 0, 1); \
             INSERT INTO entity_vendor_item VALUES (20, 1, 0, 12, 2, 250, 15, 0, 0, 0), \
               (20, 0, 1, 34, 0, 0, 0, 0, 0, 0), (10, 0, 0, 56, 0, 0, 0, 0, 0, 0); \
             INSERT INTO entity_event VALUES (30, 1, 0);",
        )
        .unwrap();
    assert_eq!(
        world.entities(870).await.unwrap(),
        [
            WorldEntity {
                id: 10,
                entity_type: 4,
                creature: 70000,
                world: 870,
                area: 1234,
                position: [4.0, 5.0, 6.0],
                display_info: 1,
                quest_checklist_idx: 3,
                active_prop_id: u64::MAX,
                world_socket_id: 16383,
                ..Default::default()
            },
            WorldEntity {
                id: 20,
                entity_type: 0,
                creature: 23453,
                world: 870,
                area: 1234,
                position: [1.5, -2.5, 3.25],
                rotation: [-1.5, 0.0, 0.0],
                display_info: 22283,
                outfit_info: 9032,
                faction1: 171,
                faction2: 171,
                stats: vec![(0, 2372.0), (10, 8.0), (15, 2.0)],
                emote: Some(418),
                vendor: Some(Vendor {
                    buy_price_multiplier: 1.0,
                    sell_price_multiplier: 0.5,
                    categories: vec![
                        VendorCategory { index: 0, localised_text_id: 578 },
                        VendorCategory { index: 1, localised_text_id: 579 },
                    ],
                    items: vec![
                        VendorItem { index: 0, category_index: 1, item_id: 34, ..Default::default() },
                        VendorItem {
                            index: 1,
                            category_index: 0,
                            item_id: 12,
                            extra_costs: [
                                ExtraCost { cost_type: 2, quantity: 250, item_or_currency_id: 15 },
                                ExtraCost::default(),
                            ],
                        },
                    ],
                }),
                ..Default::default()
            },
        ],
        "by id, with stats by stat; event entities (30) and other worlds (40) left out; categories and items of \
         entities without a vendor row (10) ignored"
    );

    assert_eq!(world.loot().await.unwrap(), LootTables::default());
    server
        .sql(
            Some("nexus_forever_world"),
            "INSERT INTO loot_group (id, parentId, probability, minCount, maxCount, conditionType, `condition`) VALUES \
             (1, NULL, 100, 0, 0, 0, 0), (2, 1, 25.5, 1, 2, 1, 5); \
             INSERT INTO loot_item (id, type, staticId, probability, minCount, maxCount) VALUES \
             (2, 0, 12, 50, 1, 3), (1, 2, 1, 100, 10, 20); \
             INSERT INTO entity_loot (id, lootGroupId) VALUES (23453, 1), (100, 2);",
        )
        .unwrap();
    assert_eq!(
        world.loot().await.unwrap(),
        LootTables {
            groups: vec![
                LootGroup {
                    id: 1,
                    parent_id: None,
                    probability: 100.0,
                    min_count: 0,
                    max_count: 0,
                    condition_type: 0,
                    condition: 0
                },
                LootGroup {
                    id: 2,
                    parent_id: Some(1),
                    probability: 25.5,
                    min_count: 1,
                    max_count: 2,
                    condition_type: 1,
                    condition: 5
                },
            ],
            items: vec![
                LootItem { group_id: 1, item_type: 2, static_id: 1, probability: 100.0, min_count: 10, max_count: 20 },
                LootItem { group_id: 2, item_type: 0, static_id: 12, probability: 50.0, min_count: 1, max_count: 3 },
            ],
            creatures: vec![(100, 2), (23453, 1)],
        }
    );
    assert!(world.entities(1).await.unwrap().is_empty());
    assert_eq!(world.entity_count().await.unwrap(), 3, "every world, without the event's");

    world.pool().close().await;
}

#[tokio::test]
#[ignore = "needs MariaDB binaries: set STARCORE_TEST_MARIADB_BIN and run with --include-ignored"]
async fn chat_channels_on_mariadb() {
    let server = start_server().await;
    server.create_chat_database("nexus_forever_chat").unwrap();
    let chat = ChatDatabase::connect(&config(&server, "nexus_forever_chat")).await.unwrap();
    assert_eq!(chat.check_schema().await.unwrap(), SchemaStatus::Expected);
    assert!(chat.chat_channels().await.unwrap().is_empty());

    let (a, b) = (ChatCharacter { character_id: 7, realm_id: 1 }, ChatCharacter { character_id: 9, realm_id: 1 });
    let character = |character, name: &str| ChatWrite::Character {
        character,
        name: name.into(),
        realm_name: "StarCore".into(),
        faction: 166,
        online: true,
    };
    let writes = [
        character(a, "Étoile"),
        character(b, "Bavard"),
        ChatWrite::CreateChannel { chat_id: 1, channel_type: 11, name: None, password: None, reference: Some((0, 1)) },
        ChatWrite::CreateChannel {
            chat_id: 5,
            channel_type: 18,
            name: Some("Rôlistes".into()),
            password: Some("secret".into()),
            reference: None,
        },
        ChatWrite::AddMember { chat_id: 5, character: a, flags: 1 },
        ChatWrite::SetOwner { chat_id: 5, owner: Some(a) },
        ChatWrite::AddMember { chat_id: 5, character: b, flags: 0 },
        ChatWrite::SetFlags { chat_id: 5, character: b, flags: 2 | 4 },
        ChatWrite::SetPassword { chat_id: 5, password: None },
        ChatWrite::Offline { character: b },
    ];
    for write in &writes {
        chat.write(write).await.unwrap();
    }
    let online: Vec<(u64, bool)> = sqlx::query_as("SELECT characterId, isOnline FROM `character` ORDER BY characterId")
        .fetch_all(chat.pool())
        .await
        .unwrap();
    assert_eq!(online, [(7, true), (9, false)]);
    let member = |character, flags, name: &str| ChatMemberRow { character, flags, name: name.into() };
    let realm_channel = ChatChannelRow {
        chat_id: 1,
        channel_type: 11,
        name: None,
        password: None,
        reference: Some((0, 1)),
        owner: None,
        members: vec![],
    };
    assert_eq!(
        chat.chat_channels().await.unwrap(),
        [
            realm_channel.clone(),
            ChatChannelRow {
                chat_id: 5,
                channel_type: 18,
                name: Some("Rôlistes".into()),
                password: None,
                reference: None,
                owner: Some(a),
                members: vec![member(a, 1, "Étoile"), member(b, 6, "Bavard")],
            },
        ]
    );
    let custom: i64 = chat.custom_channel_count().await.unwrap();
    assert_eq!(custom, 1);
    let pool = chat.pool().clone();
    let rows = |table: &'static str| {
        let pool = pool.clone();
        async move {
            let sql = match table {
                "character_chat_channel" => "SELECT COUNT(*) FROM character_chat_channel",
                "chat_channel_owner" => "SELECT COUNT(*) FROM chat_channel_owner",
                "chat_channel_member" => "SELECT COUNT(*) FROM chat_channel_member",
                _ => unreachable!(),
            };
            sqlx::query_scalar::<_, i64>(sql).fetch_one(&pool).await.unwrap()
        }
    };
    assert_eq!(rows("character_chat_channel").await, 2);

    // The owner leaves: its rows go, the owner row with them, and the next owner takes over.
    chat.write(&ChatWrite::RemoveMember { chat_id: 5, character: a }).await.unwrap();
    assert_eq!((rows("character_chat_channel").await, rows("chat_channel_owner").await), (1, 0));
    chat.write(&ChatWrite::SetFlags { chat_id: 5, character: b, flags: 1 | 2 | 4 }).await.unwrap();
    chat.write(&ChatWrite::SetOwner { chat_id: 5, owner: Some(b) }).await.unwrap();
    assert_eq!(chat.chat_channels().await.unwrap()[1].owner, Some(b));
    // A name is unique among the channels of a type (ignoring case, like the database compares).
    let same = ChatWrite::CreateChannel {
        chat_id: 6,
        channel_type: 18,
        name: Some("RÔLISTES".into()),
        password: None,
        reference: None,
    };
    assert!(chat.write(&same).await.is_err(), "duplicate name");
    // Deleting the channel takes its members and owner with it.
    chat.write(&ChatWrite::DeleteChannel { chat_id: 5 }).await.unwrap();
    assert_eq!(chat.chat_channels().await.unwrap(), [realm_channel]);
    assert_eq!(
        (rows("chat_channel_member").await, rows("character_chat_channel").await, rows("chat_channel_owner").await),
        (0, 0, 0)
    );

    chat.realm_offline(1).await.unwrap();
    let online: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM `character` WHERE isOnline = 1").fetch_one(chat.pool()).await.unwrap();
    assert_eq!(online, 0);
    chat.pool().close().await;
}

#[tokio::test]
#[ignore = "needs MariaDB binaries: set STARCORE_TEST_MARIADB_BIN"]
async fn friendships_on_mariadb() {
    let server = start_server().await;
    server.create_friendship_database("nexus_forever_friendship").unwrap();
    let friends = FriendDatabase::connect(&config(&server, "nexus_forever_friendship")).await.unwrap();
    assert_eq!(friends.check_schema().await.unwrap(), SchemaStatus::Expected);
    assert_eq!(friends.friend_rows().await.unwrap(), FriendRows::default());

    let at = |h| chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap().and_hms_micro_opt(h, 30, 0, 250).unwrap();
    let account = |account_id, email: &str| FriendAccountRow {
        account_id,
        email: Some(email.into()),
        nickname: None,
        status: None,
        presence: 0,
        block_requests: false,
        invites_suspended: false,
        active_character: None,
        last_online: Some(at(8)),
    };
    let (a, b) = (ChatCharacter { character_id: 7, realm_id: 1 }, ChatCharacter { character_id: 9, realm_id: 1 });
    let character = |character, account_id, name: &str| FriendCharacterRow {
        character,
        realm_name: Some("StarCore".into()),
        name: Some(name.into()),
        account_id,
        race: 16,
        class: 4,
        path: 3,
        faction: 167,
        world_zone_id: 0x1234,
        world_id: 3460,
        last_online: None,
        level: Some(12.0),
    };
    let alice = FriendAccountRow { active_character: Some(a), last_online: None, ..account(1, "alice@starhome.local") };
    let rival = FriendshipRow { id: 3, inviter: a, friend: b, note: Some("rivale".into()), friendship_type: 3 };
    let invite = FriendInviteRow { id: 4, invitee: a, inviter: b, seen: false, note: None, expiration: at(9) };
    let account_friend = AccountFriendshipRow { id: 5, inviter: 1, invitee: 2, note: None };
    let account_invite = AccountInviteRow {
        id: 6,
        invitee: 2,
        inviter: 1,
        seen: false,
        note: Some("coucou".into()),
        expiration: at(10),
    };
    let writes = [
        FriendWrite::Account(account(1, "alice@starhome.local")),
        FriendWrite::Account(account(2, "bob@starhome.local")),
        FriendWrite::Account(alice.clone()),
        FriendWrite::Character(character(a, 1, "Étoile")),
        FriendWrite::Character(character(b, 2, "Bavard")),
        FriendWrite::AddFriendship(rival.clone()),
        FriendWrite::SetFriendship { id: 3, note: Some("amie".into()), friendship_type: 4 },
        FriendWrite::AddInvite(invite.clone()),
        FriendWrite::SeenInvite { id: 4 },
        FriendWrite::AddAccountFriendship(account_friend.clone()),
        FriendWrite::SetAccountFriendshipNote { id: 5, note: Some("privée".into()) },
        FriendWrite::AddAccountInvite(account_invite.clone()),
        FriendWrite::SeenAccountInvite { id: 6 },
    ];
    for write in &writes {
        friends.write(write).await.unwrap();
    }
    let rows = friends.friend_rows().await.unwrap();
    assert_eq!(rows.accounts, [alice.clone(), account(2, "bob@starhome.local")]);
    assert_eq!(rows.characters, [character(a, 1, "Étoile"), character(b, 2, "Bavard")]);
    assert_eq!(rows.friendships, [FriendshipRow { note: Some("amie".into()), friendship_type: 4, ..rival }]);
    assert_eq!(rows.invites, [FriendInviteRow { seen: true, ..invite }]);
    assert_eq!(rows.account_friendships, [AccountFriendshipRow { note: Some("privée".into()), ..account_friend }]);
    assert_eq!(rows.account_invites, [AccountInviteRow { seen: true, ..account_invite }]);
    assert_eq!(friends.friendship_counts().await.unwrap(), (1, 1));
    let pool = friends.pool().clone();
    let links = || {
        let pool = pool.clone();
        async move {
            let mut counts = Vec::new();
            for sql in [
                "SELECT COUNT(*) FROM character_friend WHERE characterId = 7 AND friendId = 3",
                "SELECT COUNT(*) FROM character_friend_inverse WHERE characterId = 9 AND friendId = 3",
                "SELECT COUNT(*) FROM character_friend_invite WHERE characterId = 7 AND friendInviteId = 4",
                "SELECT COUNT(*) FROM character_friend_invite_pending WHERE characterId = 9 AND friendInviteId = 4",
                "SELECT COUNT(*) FROM account_friend WHERE accountId = 1 AND friendAccountId = 5",
                "SELECT COUNT(*) FROM account_friend_inverse WHERE accountId = 2 AND friendAccountId = 5",
                "SELECT COUNT(*) FROM account_friend_invite WHERE accountId = 2 AND friendAccountInviteId = 6",
                "SELECT COUNT(*) FROM account_friend_invite_pending WHERE accountId = 1 AND friendAccountInviteId = 6",
            ] {
                counts.push(sqlx::query_scalar::<_, i64>(sql).fetch_one(&pool).await.unwrap());
            }
            counts
        }
    };
    assert_eq!(links().await, [1; 8], "each row is linked like NexusForever links it");

    // Unique keys and foreign keys hold.
    assert!(friends.write(&FriendWrite::Account(account(3, "alice@starhome.local"))).await.is_err(), "email");
    let stranger = ChatCharacter { character_id: 99, realm_id: 1 };
    let orphan = FriendshipRow { id: 8, inviter: a, friend: stranger, note: None, friendship_type: 0 };
    assert!(friends.write(&FriendWrite::AddFriendship(orphan)).await.is_err(), "unknown character");
    assert!(friends.write(&FriendWrite::Character(character(stranger, 42, "Nul"))).await.is_err(), "unknown account");

    // The level stays in `character_stat`; removing rows takes their links with them.
    friends
        .write(&FriendWrite::Character(FriendCharacterRow { level: Some(13.0), ..character(a, 1, "Étoile") }))
        .await
        .unwrap();
    for id in [3, 4] {
        let write = if id == 3 { FriendWrite::RemoveFriendship { id } } else { FriendWrite::RemoveInvite { id } };
        friends.write(&write).await.unwrap();
    }
    friends.write(&FriendWrite::RemoveAccountFriendship { id: 5 }).await.unwrap();
    friends.write(&FriendWrite::RemoveAccountInvite { id: 6 }).await.unwrap();
    assert_eq!(links().await, [0; 8]);
    let rows = friends.friend_rows().await.unwrap();
    assert_eq!(rows.characters[0].level, Some(13.0));
    assert!(rows.friendships.is_empty() && rows.invites.is_empty());
    assert!(rows.account_friendships.is_empty() && rows.account_invites.is_empty());
    friends.pool().close().await;
}

#[tokio::test]
#[ignore = "needs MariaDB binaries: set STARCORE_TEST_MARIADB_BIN"]
async fn groups_on_mariadb() {
    let server = start_server().await;
    server.create_group_database("nexus_forever_group").unwrap();
    let groups = GroupDatabase::connect(&config(&server, "nexus_forever_group")).await.unwrap();
    assert_eq!(groups.check_schema().await.unwrap(), SchemaStatus::Expected);
    assert_eq!(groups.group_rows().await.unwrap(), GroupRows::default());

    let (a, b) = (GroupCharacter { character_id: 7, realm_id: 1 }, GroupCharacter { character_id: 9, realm_id: 1 });
    let character = |character, name: &str| GroupCharacterRow {
        character,
        realm_name: "StarCore".into(),
        name: name.into(),
        sex: 1,
        race: 16,
        class: 4,
        path: 3,
        faction: 167,
        current_realm: 1,
        world_zone_id: 0x1234,
        map_id: 870,
        position: [1.5, -2.25, 3.0],
        stats: vec![(0, 120.0), (10, 12.0)],
        properties: vec![(7, 200.0)],
    };
    let settings = GroupSettings {
        group_id: 5,
        flags: 1,
        loot_rule: 2,
        loot_rule_threshold: 2,
        loot_threshold: 3,
        loot_rule_harvest: 0,
    };
    let member = |character, index, flags| GroupMemberRow { character, index, flags };
    let writes = [
        GroupWrite::Character(character(a, "Étoile")),
        GroupWrite::Character(character(b, "Bavard")),
        GroupWrite::AddGroup(settings),
        GroupWrite::AddMember { group_id: 5, member: member(a, 1, 0x1a) },
        GroupWrite::SetLeader { group_id: 5, leader: a },
        GroupWrite::AddMember { group_id: 5, member: member(b, 2, 8) },
        GroupWrite::SetMemberFlags { group_id: 5, character: b, flags: 0x8008 },
        GroupWrite::SetGroup(GroupSettings { flags: 0x11, loot_threshold: 4, ..settings }),
        GroupWrite::SetMarker { group_id: 5, marker: 1, unit_id: 40 },
        GroupWrite::SetMarker { group_id: 5, marker: 1, unit_id: 41 },
        GroupWrite::SetMarker { group_id: 5, marker: 2, unit_id: 42 },
    ];
    for write in &writes {
        groups.write(write).await.unwrap();
    }
    let rows = groups.group_rows().await.unwrap();
    assert_eq!(rows.characters, [character(a, "Étoile"), character(b, "Bavard")]);
    let group = GroupRow {
        settings: GroupSettings { flags: 0x11, loot_threshold: 4, ..settings },
        in_match: false,
        leader: Some(a),
        members: vec![member(a, 1, 0x1a), member(b, 2, 0x8008)],
        markers: vec![(1, 41), (2, 42)],
    };
    assert_eq!(rows.groups, std::slice::from_ref(&group));
    assert_eq!(groups.group_counts().await.unwrap(), (1, 2));
    let pool = groups.pool().clone();
    let count = |sql: &'static str| {
        let pool = pool.clone();
        async move { sqlx::query_scalar::<_, i64>(sql).fetch_one(&pool).await.unwrap() }
    };
    assert_eq!(count("SELECT COUNT(*) FROM character_group WHERE groupId = 5 AND `index` = 0").await, 2);

    // Unique keys and foreign keys hold.
    let stranger = GroupCharacter { character_id: 99, realm_id: 1 };
    assert!(groups.write(&GroupWrite::AddMember { group_id: 5, member: member(stranger, 3, 8) }).await.is_err());
    let marked = GroupWrite::SetMarker { group_id: 5, marker: 3, unit_id: 42 };
    assert!(groups.write(&marked).await.is_err(), "a unit has one marker");
    let twice = GroupWrite::AddMember { group_id: 5, member: member(b, 3, 8) };
    assert!(groups.write(&twice).await.is_err(), "a member once");

    // Stats are merged, the leader goes with its member row, and removing the group takes everything with it.
    let updated = GroupCharacterRow { stats: vec![(10, 13.0)], properties: Vec::new(), ..character(a, "Étoile") };
    groups.write(&GroupWrite::Character(updated)).await.unwrap();
    groups.write(&GroupWrite::RemoveMarker { group_id: 5, marker: 2 }).await.unwrap();
    groups.write(&GroupWrite::RemoveMember { group_id: 5, character: a }).await.unwrap();
    let rows = groups.group_rows().await.unwrap();
    assert_eq!(rows.characters[0].stats, [(0, 120.0), (10, 13.0)]);
    assert_eq!(rows.characters[0].properties, [(7, 200.0)]);
    let left = GroupRow { leader: None, members: vec![member(b, 2, 0x8008)], markers: vec![(1, 41)], ..group };
    assert_eq!(rows.groups, [left]);
    groups.write(&GroupWrite::SetLeader { group_id: 5, leader: b }).await.unwrap();
    groups.write(&GroupWrite::RemoveGroup { group_id: 5 }).await.unwrap();
    let rows = groups.group_rows().await.unwrap();
    assert!(rows.groups.is_empty());
    assert_eq!(count("SELECT COUNT(*) FROM character_group").await, 0);
    assert_eq!(count("SELECT COUNT(*) FROM group_leader").await, 0);
    assert_eq!(rows.characters.len(), 2, "the characters stay");
    groups.pool().close().await;
}

#[tokio::test]
#[ignore = "needs MariaDB binaries: set STARCORE_TEST_MARIADB_BIN"]
async fn guilds_on_mariadb() {
    let server = start_server().await;
    server.create_character_database("nexus_forever_character").unwrap();
    let db = CharacterDatabase::connect(&config(&server, "nexus_forever_character")).await.unwrap();
    assert_eq!(db.guild_rows().await.unwrap(), GuildRows::default());
    assert_eq!(db.guild_counts().await.unwrap(), (0, 0));

    // Three characters: a leader with a Level stat, a member, and a deleted one.
    let sql = |sql: &str| server.sql(Some("nexus_forever_character"), sql).unwrap();
    sql("INSERT INTO `character` (id, accountId, name, sex, class, activePath, factionId, level, lastOnline) VALUES \
         (7, 1, 'Étoile', 1, 4, 3, 166, 2, '2026-12-01 10:00:00'), (9, 1, 'Bavard', 0, 1, 0, 167, 5, NULL), \
         (11, 2, 'Parti', 0, 2, 1, 166, 3, NULL); \
         UPDATE `character` SET deleteTime = NOW() WHERE id = 11; \
         INSERT INTO character_stats (id, stat, value) VALUES (7, 10, 12);");
    let created = chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap().and_hms_opt(9, 30, 0).unwrap();
    let rank = |index, name: &str, permission| GuildRankRow {
        index,
        name: name.into(),
        permission,
        bank_withdraw_permission: u64::MAX,
        money_withdrawal_limit: 0,
        repair_limit: 7,
    };
    let member = |character_id, rank, note: &str| GuildMemberRow {
        character_id,
        rank,
        note: note.into(),
        community_plot_reservation: -1,
    };
    let data = GuildDataRow {
        message_of_the_day: String::new(),
        additional_info: String::new(),
        background_icon_part_id: 4,
        foreground_icon_part_id: 105,
        scan_lines_part_id: 200,
    };
    let guild = GuildRow {
        id: 3,
        guild_type: 1,
        name: "Les Étoiles".into(),
        flags: 0,
        leader_id: Some(7),
        create_time: created,
        ranks: vec![rank(0, "Maître", 0xFFFF_FFFE), rank(1, "Conseil", 0x1BC0), rank(9, "Membre", 0x800)],
        members: vec![member(7, 0, "")],
        data: Some(data.clone()),
    };
    let circle = GuildRow {
        id: 5,
        guild_type: 2,
        name: "Cercle".into(),
        leader_id: Some(9),
        create_time: created,
        ranks: vec![rank(0, "Chef", 0xFFFF_FFFE)],
        members: vec![member(9, 0, ""), member(11, 9, "")],
        ..Default::default()
    };
    let writes = [
        GuildWrite::AddGuild(guild.clone()),
        GuildWrite::AddGuild(circle.clone()),
        GuildWrite::SetMember { id: 3, member: member(9, 9, "") },
        GuildWrite::SetMember { id: 3, member: member(9, 1, "Note") },
        GuildWrite::SetRank { id: 3, rank: rank(2, "Recrue", 0x800) },
        GuildWrite::SetRank { id: 3, rank: rank(2, "Novice", 0x801) },
        GuildWrite::SetFlags { id: 3, flags: 3 },
        GuildWrite::SetMessageOfTheDay { id: 3, message: "Bienvenue !".into() },
        GuildWrite::SetAdditionalInfo { id: 3, info: "Une guilde.".into() },
        GuildWrite::SetAffiliation { character_id: 7, guild_id: Some(3) },
        GuildWrite::SetCharacterFlags { character_id: 7, flags: 0x2A0 },
    ];
    for write in &writes {
        db.write(write).await.unwrap();
    }
    let rows = db.guild_rows().await.unwrap();
    let guild = GuildRow {
        flags: 3,
        ranks: vec![
            rank(0, "Maître", 0xFFFF_FFFE),
            rank(1, "Conseil", 0x1BC0),
            rank(2, "Novice", 0x801),
            rank(9, "Membre", 0x800),
        ],
        members: vec![member(7, 0, ""), member(9, 1, "Note")],
        data: Some(GuildDataRow {
            message_of_the_day: "Bienvenue !".into(),
            additional_info: "Une guilde.".into(),
            ..data
        }),
        ..guild
    };
    assert_eq!(rows.guilds, [guild.clone(), circle.clone()]);
    assert_eq!(rows.max_guild_id, 5);
    let at = |hour| chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap().and_hms_opt(hour, 0, 0).unwrap();
    let character = |character_id, name: &str, (sex, class, path, faction), level, last_online, guild_affiliation| {
        let name = String::from(name);
        GuildCharacterRow { character_id, name, sex, class, path, faction, level, last_online, guild_affiliation }
    };
    assert_eq!(
        rows.characters,
        [
            character(7, "Étoile", (1, 4, 3, 166), 12, Some(at(10)), Some(3)),
            character(9, "Bavard", (0, 1, 0, 167), 5, None, None)
        ],
        "with the Level stat, without the deleted character"
    );
    assert_eq!(db.guild_counts().await.unwrap(), (2, 4));
    let pool = db.pool().clone();
    let flags: u32 = sqlx::query_scalar("SELECT flags FROM `character` WHERE id = 7").fetch_one(&pool).await.unwrap();
    assert_eq!(flags, 0x2A0);

    // Keys hold: a guild id once, ranks and members of an existing guild.
    assert!(db.write(&GuildWrite::AddGuild(circle.clone())).await.is_err());
    assert!(db.write(&GuildWrite::SetMember { id: 99, member: member(9, 9, "") }).await.is_err());
    assert!(db.write(&GuildWrite::SetRank { id: 99, rank: rank(9, "Membre", 0x800) }).await.is_err());

    // Leader, members and ranks change; a deleted guild keeps its id, frees its name and keeps its rows.
    db.write(&GuildWrite::SetLeader { id: 3, leader_id: 9 }).await.unwrap();
    db.write(&GuildWrite::RemoveMember { id: 3, character_id: 7 }).await.unwrap();
    db.write(&GuildWrite::RemoveRank { id: 3, index: 2 }).await.unwrap();
    db.write(&GuildWrite::SetAffiliation { character_id: 7, guild_id: None }).await.unwrap();
    let deleted = at(11);
    db.write(&GuildWrite::DeleteGuild { id: 5, delete_time: deleted }).await.unwrap();
    let rows = db.guild_rows().await.unwrap();
    let guild = GuildRow {
        leader_id: Some(9),
        ranks: vec![rank(0, "Maître", 0xFFFF_FFFE), rank(1, "Conseil", 0x1BC0), rank(9, "Membre", 0x800)],
        members: vec![member(9, 1, "Note")],
        ..guild
    };
    assert_eq!(rows.guilds, [guild]);
    assert_eq!(rows.max_guild_id, 5);
    assert_eq!(rows.characters, [character(9, "Bavard", (0, 1, 0, 167), 5, None, None)]);
    type Deleted = (Option<String>, Option<String>, Option<u64>, Option<u64>, Option<chrono::NaiveDateTime>);
    let row: Deleted =
        sqlx::query_as("SELECT name, originalName, leaderId, originalLeaderId, deleteTime FROM guild WHERE id = 5")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(row, (None, Some("Cercle".into()), None, Some(9), Some(deleted)));
    let kept: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM guild_member WHERE id = 5").fetch_one(&pool).await.unwrap();
    assert_eq!(kept, 2, "NexusForever keeps the members of a deleted guild");
    assert_eq!(db.guild_counts().await.unwrap(), (1, 1));
    pool.close().await;
}
