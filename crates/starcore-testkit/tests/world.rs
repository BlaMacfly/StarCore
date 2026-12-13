//! The whole login down to the character screen, over TCP on ephemeral ports: STS, Auth, then the world server.

use starcore_auth::AuthConfig;
use starcore_crypto::srp6::generate_salt_and_verifier;
use starcore_database::rbac::{permission, role};
use starcore_database::{CharacterSummary, MemoryAuthStore, MemoryCharacterStore, Realm, RealmMessageRow};
use starcore_protocol::messages::auth::ServerRealmInfo;
use starcore_protocol::messages::world::{AccountTier, RealmStatus};
use starcore_sts::StsConfig;
use starcore_testkit::{AuthClient, AuthOutcome, StsClient, WorldClient};
use starcore_world::session::World;
use starcore_world::{GameData, WorldConfig};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const EMAIL: &str = "player@example.com";
const PASSWORD: &str = "correct horse battery staple";

struct Servers {
    store: MemoryAuthStore,
    characters: MemoryCharacterStore,
    account_id: u32,
    sts: SocketAddr,
    auth: SocketAddr,
    world: SocketAddr,
    shutdown: CancellationToken,
}

impl Servers {
    async fn start() -> Self {
        let store = MemoryAuthStore::new();
        let (salt, verifier) = generate_salt_and_verifier(EMAIL, PASSWORD).unwrap();
        let account_id = store.add_account(EMAIL, &salt, &verifier);
        let characters = MemoryCharacterStore::new();

        let shutdown = CancellationToken::new();
        let bind = || TcpListener::bind("127.0.0.1:0");
        let (sts_listener, auth_listener, world_listener) =
            (bind().await.unwrap(), bind().await.unwrap(), bind().await.unwrap());
        let (sts, auth, world) = (
            sts_listener.local_addr().unwrap(),
            auth_listener.local_addr().unwrap(),
            world_listener.local_addr().unwrap(),
        );
        store.add_realm(Realm {
            id: 1,
            name: "StarCore".into(),
            host: "127.0.0.1".into(),
            port: world.port(),
            realm_type: 0,
        });
        // A second realm nobody listens to.
        let closed = bind().await.unwrap().local_addr().unwrap().port();
        store.add_realm(Realm {
            id: 2,
            name: "Elsewhere".into(),
            host: "127.0.0.1".into(),
            port: closed,
            realm_type: 1,
        });
        store.add_realm_message(RealmMessageRow { index: 0, language: 0, message: "Welcome".into() });

        tokio::spawn(starcore_sts::serve(sts_listener, store.clone(), StsConfig::default(), shutdown.clone()));
        tokio::spawn(starcore_auth::serve(auth_listener, store.clone(), AuthConfig::default(), shutdown.clone()));
        let world_state = World {
            auth: store.clone(),
            characters: characters.clone(),
            game: Arc::new(GameData::default()),
            config: WorldConfig { realm_check_timeout: std::time::Duration::from_millis(500), ..Default::default() },
        };
        tokio::spawn(starcore_world::serve(world_listener, world_state, shutdown.clone()));
        Self { store, characters, account_id, sts, auth, world, shutdown }
    }

    /// STS then Auth: the realm hand-off.
    async fn realm_info(&self) -> ServerRealmInfo {
        let token = StsClient::connect(self.sts).await.unwrap().login(EMAIL, PASSWORD).await.unwrap();
        match AuthClient::connect(self.auth).await.unwrap().login(EMAIL, &token).await.unwrap() {
            AuthOutcome::Accepted { realm, .. } => realm,
            AuthOutcome::Denied(denied) => panic!("login denied: {denied:?}"),
        }
    }

    async fn world_client(&self) -> WorldClient {
        let realm = self.realm_info().await;
        assert_eq!(realm.port, self.world.port());
        let mut world = WorldClient::connect(self.world).await.unwrap();
        world.hello_realm(realm.account_id, EMAIL, realm.session_key).await.unwrap();
        world
    }
}

impl Drop for Servers {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

fn character(id: u64, account_id: u32, name: &str, level: u8) -> CharacterSummary {
    CharacterSummary {
        id,
        account_id,
        name: name.into(),
        race: 1,
        class: 1,
        level,
        faction_id: 166,
        ..Default::default()
    }
}

#[tokio::test]
async fn from_sts_to_the_character_list() {
    let servers = Servers::start().await;
    servers.characters.add_character(character(7, servers.account_id, "Second", 4));
    servers.characters.add_character(character(3, servers.account_id, "Étoile", 12));
    servers.characters.add_character(character(9, servers.account_id + 1, "SomeoneElse", 50));
    servers.characters.add_character(character(11, servers.account_id, "Deleted", 50));
    servers.characters.mark_deleted(11);
    servers.store.set_currency(servers.account_id, 6, 1500);
    servers.store.add_generic_unlock(servers.account_id, 42);

    let realm = servers.realm_info().await;
    let mut world = WorldClient::connect(servers.world).await.unwrap();
    let hello = world.server_hello().clone();
    assert_eq!((hello.auth_version, hello.connection_type, hello.realm_id, hello.realm_group_id), (16042, 11, 1, 21));
    world.hello_realm(realm.account_id, EMAIL, realm.session_key).await.unwrap();

    let screen = world.character_list().await.unwrap();
    let names: Vec<&str> = screen.list.characters.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["Étoile", "Second"], "the account's live characters, by id");
    assert_eq!(screen.max_level.level, 12);
    assert_eq!(screen.list.max_number_characters, 0, "two slots, two characters");
    assert_eq!(screen.list.additional_count, 2);
    assert_eq!(screen.tier.tier, AccountTier::Basic);
    assert_eq!(screen.currencies.currencies.len(), 1);
    assert_eq!(screen.generic_unlocks.entry_ids, [42]);

    // Asked again (back from the realm list), the same screen comes back.
    let realms = world.realm_list().await.unwrap();
    assert_eq!(realms.realms.len(), 2);
    assert_eq!((realms.realms[0].realm_name.as_str(), realms.realms[0].status), ("StarCore", RealmStatus::Up));
    assert_eq!((realms.realms[1].realm_name.as_str(), realms.realms[1].status), ("Elsewhere", RealmStatus::Down));
    assert_eq!(realms.messages[0].messages, ["Welcome"]);
    assert_eq!(world.character_list().await.unwrap().list.characters.len(), 2);
}

#[tokio::test]
async fn signature_accounts_and_extra_slots() {
    let servers = Servers::start().await;
    servers.store.grant_permission(servers.account_id, permission::SIGNATURE);
    let screen = servers.world_client().await.character_list().await.unwrap();
    assert_eq!(screen.tier.tier, AccountTier::Signature);

    // Administrators hold every permission, Signature included.
    let servers = Servers::start().await;
    servers.store.add_account_role(servers.account_id, role::ADMINISTRATOR);
    assert_eq!(servers.world_client().await.character_list().await.unwrap().tier.tier, AccountTier::Signature);
}

#[tokio::test]
async fn a_wrong_session_key_is_disconnected() {
    let servers = Servers::start().await;
    let realm = servers.realm_info().await;
    let mut wrong_key = realm.session_key;
    wrong_key[0] ^= 1;
    let mut world = WorldClient::connect(servers.world).await.unwrap();
    world.hello_realm(realm.account_id, EMAIL, wrong_key).await.unwrap();
    world.closed().await.unwrap();

    // Nothing is answered before the realm login.
    let mut world = WorldClient::connect(servers.world).await.unwrap();
    let answer = tokio::time::timeout(std::time::Duration::from_millis(300), world.character_list()).await;
    assert!(answer.is_err(), "no character list before ClientHelloRealm");
}
