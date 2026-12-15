//! The whole login down to the character screen, over TCP on ephemeral ports: STS, Auth, then the world server;
//! then character creation and deletion, two players meeting in the game, the creatures of the world database, a
//! player's items, a fight, creatures fighting back, death and resurrection, experience and levels, loot and vendors,
//! quests, whispers, chat channels and `/who`, friends, groups, guilds and mail.

use starcore_auth::AuthConfig;
use starcore_command::{Commands, Shutdown, letter_counter};
use starcore_crypto::srp6::generate_salt_and_verifier;
use starcore_database::rbac::{permission, role};
use starcore_database::{
    AuthStore, CharacterSummary, ChatCharacter, DeletionBlockers, FriendRows, GroupRows, GuildRows, Letter, LogoutSave,
    LootGroup, LootItem, LootTables, MemoryAuthStore, MemoryCharacterStore, MemoryChatStore, MemoryFriendStore,
    MemoryGroupStore, MemoryGuildStore, MemoryWorldStore, Realm, RealmMessageRow, StartLocation, Vendor, VendorItem,
    WorldEntity,
};
use starcore_protocol::Opcode;
use starcore_protocol::message::{Packet, ServerMessageRead};
use starcore_protocol::messages::auth::ServerRealmInfo;
use starcore_protocol::messages::chat::{
    Channel, ChatFormatModel, ClientChat, ClientChatJoin, ClientChatKick, ClientChatList, ClientChatWhisper,
    ServerChat, ServerChatAccept, ServerChatAction, ServerChatJoin, ServerChatJoinResult, ServerChatLeave,
    ServerChatList, ServerChatResult, ServerChatWhisperFail, chat_action, chat_result, leave_reason, member_flags,
};
use starcore_protocol::messages::combat::{
    ClientEntitySelect, ServerEntityAggroSwitch, ServerEntityDeathState, ServerPlayerHealthUpdate,
    ServerUnitEnteredCombat,
};
use starcore_protocol::messages::entity::{
    ClientCommands, ClientEntityCommand, EntityCommand, EntityModel, PackedVector3, ServerEntityCommand,
    ServerEntityCreate, ServerEntityDestroy, ServerEntityPropertiesUpdate, ServerEntityStatUpdateInteger,
    ServerEntityVisualUpdate, ServerMovementControl, ServerSetUnitPathType, entity_type,
};
use starcore_protocol::messages::friendship::{
    AccountFriend, ClientFriendshipAccountAddByEmail, ClientFriendshipAccountInviteResponse,
    ClientFriendshipAccountPersonalPresenceChange, ClientFriendshipAccountSetPrivateData,
    ClientFriendshipAccountSetPublicDisplayName, ClientFriendshipAccountSetPublicNote, ClientFriendshipAddByName,
    ClientFriendshipBlock, ClientFriendshipGetLocations, ClientFriendshipInviteMarkSeen,
    ClientFriendshipInviteResponse, ClientFriendshipRemoveByIdentity, ClientFriendshipSetNoteByIdentity,
    ServerFriendshipAccountDisplayNameUpdate, ServerFriendshipAccountInviteList, ServerFriendshipAccountInviteRemove,
    ServerFriendshipAccountLastOnlineUpdate, ServerFriendshipAccountList, ServerFriendshipAccountPersonalStatus,
    ServerFriendshipAccountPresenceUpdate, ServerFriendshipAccountPrivateNote, ServerFriendshipAccountPublicNote,
    ServerFriendshipAccountUpdate, ServerFriendshipAdd, ServerFriendshipInviteList, ServerFriendshipInviteRemove,
    ServerFriendshipLastOnlineUpdate, ServerFriendshipList, ServerFriendshipLocationUpdate, ServerFriendshipRemove,
    ServerFriendshipResult, ServerFriendshipSetNote, ServerFriendshipTypeUpdate, friendship_response,
    friendship_result, friendship_type, presence,
};
use starcore_protocol::messages::group::{
    ClientGroupInvite, ClientGroupInviteResponse, ClientGroupLeave, ClientGroupPromote, ServerEntityGroupAssociation,
    ServerGroupActionResult, ServerGroupInviteReceived, ServerGroupInviteResult, ServerGroupJoin, ServerGroupLeave,
    ServerGroupMemberFlagsChanged, ServerGroupPromote, action_result, invite_result,
    member_flags as group_member_flags, remove_reason,
};
use starcore_protocol::messages::guild::{
    ClientGuildInviteResponse, ClientGuildOperation, ClientGuildRegister, GuildStandard, ServerGuildInit,
    ServerGuildInvite, ServerGuildJoin, ServerGuildRemove, ServerGuildResult, ServerUnitGuildNameplateChanged,
    StandardPart, guild_result, guild_type, operation,
};
use starcore_protocol::messages::info::{
    ClientPlayerInfoRequest, ServerPlayerInfoBasicResponse, ServerPlayerInfoFullResponse, request_type,
};
use starcore_protocol::messages::item::{
    ClientItemDelete, ClientItemMove, ClientItemSplit, ServerItemDelete, ServerItemStackCountUpdate, ServerItemSwap,
};
use starcore_protocol::messages::loot::{
    ClientLootItem, ClientLootVacuum, ServerLootGrant, ServerLootNotify, ServerLootRemove, loot_type,
};
use starcore_protocol::messages::mail::{
    ClientMailDelete, ClientMailOpen, ClientMailPayCod, ClientMailReturn, ClientMailSend,
    ClientMailTakeAllFromSelection, ClientMailTakeAttachment, ClientMailTakeCash, MailEntry, ServerMailAvailable,
    ServerMailResult, ServerMailTakeAttachment, ServerMailUnavailable, action, delivery_speed, mail_error, mail_flags,
    sender_type,
};
use starcore_protocol::messages::player::{
    ClientEnteredWorld, ClientLogoutConfirm, ClientLogoutRequest, ClientResurrectAccept, ItemLocation,
    ServerChangeWorld, ServerExperienceGained, ServerItemAdd, ServerLogout, ServerLogoutUpdate, ServerPlayerCreate,
    ServerPlayerEnteredWorld, ServerQuestInit, ServerResurrectionShow, exp_reason, resurrection_type,
};
use starcore_protocol::messages::quest::{
    ClientQuestAccept, ClientQuestComplete, NO_ITEM_LOCATION, ServerCommunicatorMessage, ServerDialogStart,
    ServerQuestObjectiveUpdate, ServerQuestStateChange, quest_state,
};
use starcore_protocol::messages::spell::{ClientCastSpell, ServerSpellGo, ServerSpellStart};
use starcore_protocol::messages::vendor::{
    ClientBuybackItemFromVendor, ClientEntityInteract, ClientVendorPurchase, ClientVendorSell,
    ServerBuybackItemRemoved, ServerBuybackItemUpdated, ServerBuybackItems, ServerChannelUpdateLoot,
    ServerCombatReward, ServerGenericError, ServerVendorItemsUpdated, generic_error, interaction,
};
use starcore_protocol::messages::who::{ClientWhoRequest, ServerWhoResponse, WhoParameter, who_result};
use starcore_protocol::messages::world::{
    AccountTier, CharacterModifyResult, CharacterSelectResult, ClientCharacterCreate, Customisations, Identity,
    RealmStatus,
};
use starcore_sts::StsConfig;
use starcore_testkit::{AuthClient, AuthOutcome, StsClient, WorldClient};
use starcore_world::customisation::{Customisation, CustomisationEntry};
use starcore_world::game::channel;
use starcore_world::game_data::{
    CreationEntry, CreatureEntry, CurrencyEntry, GameFormula, ItemEntry, SlotModifiers, UnitProperty,
};
use starcore_world::names::NameFilter;
use starcore_world::quest_data::{
    CommunicatorEntry, ObjectiveEntry, QuestEntry, RewardEntry, objective_type, quest_flags, reward_type,
};
use starcore_world::session::World;
use starcore_world::spell_data::{Factions, SpellEffect, SpellEntry, TelegraphDamage, effect_type};
use starcore_world::telegraph::shape;
use starcore_world::{GameData, WorldConfig};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

const EMAIL: &str = "player@example.com";
const PASSWORD: &str = "correct horse battery staple";
/// A second account, for a second player.
const OTHER_EMAIL: &str = "other@example.com";
const MOTD: &str = "Bienvenue sur StarCore !";

struct Servers {
    store: MemoryAuthStore,
    characters: MemoryCharacterStore,
    /// The world database: empty until a test fills it, before the first player enters.
    world_entities: MemoryWorldStore,
    /// The chat database.
    chat: MemoryChatStore,
    /// The friendship database.
    friends: MemoryFriendStore,
    /// The group database.
    groups: MemoryGroupStore,
    /// The guilds of the character database.
    guilds: MemoryGuildStore,
    account_id: u32,
    other_account_id: u32,
    sts: SocketAddr,
    auth: SocketAddr,
    world: SocketAddr,
    shutdown: CancellationToken,
}

impl Servers {
    async fn start() -> Self {
        Self::start_with(game_data()).await
    }

    async fn start_with(game: GameData) -> Self {
        Self::start_with_loot(game, LootTables::default()).await
    }

    /// With the loot of the world database, which the world reads as it starts.
    async fn start_with_loot(game: GameData, loot: LootTables) -> Self {
        let store = MemoryAuthStore::new();
        let (salt, verifier) = generate_salt_and_verifier(EMAIL, PASSWORD).unwrap();
        let account_id = store.add_account(EMAIL, &salt, &verifier);
        let (salt, verifier) = generate_salt_and_verifier(OTHER_EMAIL, PASSWORD).unwrap();
        let other_account_id = store.add_account(OTHER_EMAIL, &salt, &verifier);
        let characters = MemoryCharacterStore::new();
        for creation_start in [4, 5] {
            characters.add_start_location(StartLocation {
                race: 1,
                faction: 167,
                creation_start,
                world_id: 3460,
                position: [29.1, -853.8, -560.1],
                rotation: [-2.75, 0.0, 0.0],
            });
        }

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
        let config = WorldConfig {
            realm_check_timeout: std::time::Duration::from_millis(500),
            motd: MOTD.into(),
            ..Default::default()
        };
        let (letters, orders) = letter_counter();
        let commands =
            Commands::new(store.clone(), role::PLAYER, Shutdown::new(shutdown.clone())).with_letters(letters);
        let world_entities = MemoryWorldStore::new();
        world_entities.set_loot(loot);
        let chat = MemoryChatStore::new();
        let friends = MemoryFriendStore::new();
        let groups = MemoryGroupStore::new();
        let guilds = MemoryGuildStore::new();
        let world_state = World::new(store.clone(), characters.clone(), Arc::new(game), config)
            .await
            .unwrap()
            .with_commands(commands)
            .with_letter_orders(orders)
            .with_world_store(world_entities.clone())
            .await
            .unwrap()
            .with_chat_store(chat.clone())
            .await
            .unwrap()
            .with_friend_store(friends.clone())
            .await
            .unwrap()
            .with_group_store(groups.clone())
            .await
            .unwrap()
            .with_guild_store(guilds.clone())
            .await
            .unwrap();
        tokio::spawn(starcore_world::serve(world_listener, world_state, shutdown.clone()));
        Self {
            store,
            characters,
            world_entities,
            chat,
            friends,
            groups,
            guilds,
            account_id,
            other_account_id,
            sts,
            auth,
            world,
            shutdown,
        }
    }

    /// STS then Auth: the realm hand-off.
    async fn realm_info(&self, email: &str) -> ServerRealmInfo {
        let token = StsClient::connect(self.sts).await.unwrap().login(email, PASSWORD).await.unwrap();
        match AuthClient::connect(self.auth).await.unwrap().login(email, &token).await.unwrap() {
            AuthOutcome::Accepted { realm, .. } => realm,
            AuthOutcome::Denied(denied) => panic!("login denied: {denied:?}"),
        }
    }

    async fn world_client(&self) -> WorldClient {
        self.world_client_for(EMAIL).await
    }

    async fn world_client_for(&self, email: &str) -> WorldClient {
        let realm = self.realm_info(email).await;
        assert_eq!(realm.port, self.world.port());
        let mut world = WorldClient::connect(self.world).await.unwrap();
        world.hello_realm(realm.account_id, email, realm.session_key).await.unwrap();
        world
    }
}

impl Drop for Servers {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

/// Game tables for one creation choice (exile human, male) and its level 50 variant; the chest it starts with,
/// another chest worth 50 maximum health, and potions in stacks of 20.
fn game_data() -> GameData {
    let item = ItemEntry {
        item2_type_id: 10,
        item_display_id: 321,
        item2_family_id: 1,
        max_stack_count: 1,
        ..Default::default()
    };
    let better = ItemEntry { item_display_id: 322, power_level: 30, ..item };
    let potion = ItemEntry { max_stack_count: 20, ..Default::default() };
    let entry = |start| CreationEntry {
        class_id: 1,
        race_id: 1,
        sex: 0,
        faction_id: 167,
        item_ids: vec![100],
        start,
        xp: 0,
        entitlement_id_required: 0,
    };
    let race = CustomisationEntry {
        race: 1,
        sex: 0,
        item_slot: 0,
        item_display_id: 0,
        flags: 6,
        labels: [30, 0],
        values: [1, 0],
    };
    let look = CustomisationEntry {
        race: 1,
        sex: 0,
        item_slot: 20,
        item_display_id: 77,
        flags: 2,
        labels: [1, 0],
        values: [1, 0],
    };
    GameData {
        items: HashMap::from([(100, item), (101, better), (200, potion)]),
        slot_modifiers: HashMap::from([(1, SlotModifiers { armor: 1.0, item_level: 1.0 })]),
        game_formulas: HashMap::from([(
            67,
            GameFormula { datafloat0: 10.0, datafloat02: 1.0, datafloat03: 2.0, ..Default::default() },
        )]),
        item_slots: HashMap::from([(10, 1)]),
        equipped_slot_flags: HashMap::from([(1, 1)]),
        item_family_flags: HashMap::from([(1, 0)]),
        creation: HashMap::from([(1, entry(4)), (2, entry(5))]),
        xp_per_level: vec![(1, 0), (2, 100)],
        level_one_spells: HashMap::from([(1, vec![5000, 5001])]),
        customisation: Customisation::new(&[(1, 0), (30, 167)], &[(2, 1, 1)], &[race, look]),
        names: NameFilter::new(&[("darn".into(), 0)]),
        world_assets: HashMap::from([(3460, "Map\\NewPlayerExperience".into())]),
        creatures: HashMap::from([(900, CreatureEntry::default())]),
        // `BaseHealth`: a character without health would die as it enters.
        unit_properties: HashMap::from([(7, UnitProperty { default_value: 200.0, ..Default::default() })]),
        // `ChatChannel.flags`: the server keeps custom channels; party lines show over the speaker's head. The trade
        // and nexus channels, which the real table also has the server keep, are left out: their `ServerChatJoin`
        // at every login would come in the way of the other tests.
        chat_channel_flags: HashMap::from([(18, 0x84), (7, 0x1c)]),
        ..Default::default()
    }
}

fn create(creation_id: u32, name: &str) -> ClientCharacterCreate {
    ClientCharacterCreate {
        character_creation_id: creation_id,
        name: name.into(),
        path: 1,
        customisations: Customisations(vec![(1, 1)]),
        bones: vec![0.5, -0.25],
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

    let realm = servers.realm_info(EMAIL).await;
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
    assert_eq!(realms.messages[0].messages, ["Welcome", "", "", "", ""]);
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
    let realm = servers.realm_info(EMAIL).await;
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

#[tokio::test]
async fn characters_are_created_listed_and_deleted() {
    use CharacterModifyResult::*;
    let servers = Servers::start().await;
    let mut world = servers.world_client().await;

    let created = world.create_character(&create(1, "Étoile Filante")).await.unwrap();
    assert_eq!((created.result, created.character_id, created.world_id), (CreateOk, 1, 3460));
    let stored = servers.characters.created(1).unwrap();
    assert_eq!(
        (stored.account_id, stored.race, stored.faction_id, stored.active_path),
        (servers.account_id, 1, 167, 1)
    );
    assert_eq!(stored.appearance, [(20, 77)]);
    assert_eq!(stored.spells, [(5000, 1), (5001, 1)]);
    assert_eq!(stored.items.iter().map(|i| (i.item_id, i.location, i.bag_index)).collect::<Vec<_>>(), [(100, 0, 0)]);

    let screen = world.character_list().await.unwrap();
    let listed = &screen.list.characters[0];
    assert_eq!((listed.name.as_str(), listed.level, listed.world_id), ("Étoile Filante", 1, 3460));
    assert_eq!(listed.gear.iter().map(|g| (g.slot, g.display_id)).collect::<Vec<_>>(), [(1, 321)]);
    assert_eq!(listed.appearance.iter().map(|a| (a.slot, a.display_id)).collect::<Vec<_>>(), [(20, 77)]);

    // Refusals. Results above 7 reach the client cut to 3 bits, as with NexusForever.
    let refused = |name: &str, id| create(id, name);
    assert_eq!(world.create_character(&refused("étoile filante", 1)).await.unwrap().result, CreateFailedUniqueName);
    assert_eq!(world.create_character(&refused("Darned Thing", 1)).await.unwrap().result, DeleteFailedGuildMaster);
    assert_eq!(world.create_character(&refused("Lonely", 1)).await.unwrap().result, DeleteFailedGuildMaster);
    assert_eq!(world.create_character(&refused("Gamma Ray", 2)).await.unwrap().result, DeleteFailed, "no token");
    assert_eq!(world.create_character(&refused("Gamma Ray", 9)).await.unwrap().result, CreateFailed, "unknown entry");
    let mut bad = create(1, "Gamma Ray");
    bad.customisations = Customisations(vec![(1, 2)]);
    assert_eq!(world.create_character(&bad).await.unwrap().result, CreateFailed, "invalid customisation");
    bad.customisations = Customisations(vec![(1, 1), (1, 1)]);
    assert_eq!(world.create_character(&bad).await.unwrap().result, CreateFailed, "a label twice");
    bad = create(1, "Gamma Ray");
    bad.path = 5;
    assert_eq!(world.create_character(&bad).await.unwrap().result, CreateFailed, "no such path");

    // A level 50 character spends a promotion token (read at realm login).
    servers.store.set_currency(servers.account_id, 13, 1);
    let mut world = servers.world_client().await;
    let created = world.create_character(&create(2, "Gamma Ray")).await.unwrap();
    assert_eq!((created.result, created.character_id), (CreateOk, 2));
    let tokens = servers.store.account_data(servers.account_id, 1).await.unwrap().currencies;
    assert_eq!(tokens, [(13, 0)]);
    // Two slots, two characters.
    assert_eq!(world.create_character(&create(1, "Third Wheel")).await.unwrap().result, CreateFailed, "account full");

    // Deletion: not someone else's character, not a guild leader, not with mail attachments.
    servers.characters.add_character(character(50, servers.account_id + 1, "Someone Else", 1));
    assert_eq!(world.delete_character(50).await.unwrap().result, DeleteFailed);
    servers.characters.set_deletion_blockers(2, DeletionBlockers { mail_with_attachments: false, guilds_led: 2 });
    let answer = world.delete_character(2).await.unwrap();
    assert_eq!((answer.result, answer.data), (DeleteFailed, 2));
    servers.characters.set_deletion_blockers(2, DeletionBlockers { mail_with_attachments: true, guilds_led: 0 });
    assert_eq!(world.delete_character(2).await.unwrap().data, 0);

    let answer = world.delete_character(1).await.unwrap();
    assert_eq!((answer.result, answer.data), (DeleteOk, 0));
    assert!(servers.characters.delete_time(1).is_some());
    assert_eq!(world.delete_character(1).await.unwrap().result, DeleteFailed, "already deleted");
    let names: Vec<String> =
        world.character_list().await.unwrap().list.characters.into_iter().map(|c| c.name).collect();
    assert_eq!(names, ["Gamma Ray"]);
    // The name of a deleted character is free again; ids keep growing.
    let created = world.create_character(&create(1, "Étoile Filante")).await.unwrap();
    assert_eq!((created.result, created.character_id), (CreateOk, 3));

    // Not someone else's character, nor a deleted one.
    assert_eq!(world.select_character(50).await.unwrap().result, CharacterSelectResult::Failed);
    assert_eq!(world.select_character(1).await.unwrap().result, CharacterSelectResult::Failed);
}

fn opcodes(packets: &[Packet]) -> Vec<Opcode> {
    packets.iter().map(|p| Opcode::from_u16(p.opcode).unwrap()).collect()
}

fn find<M: ServerMessageRead>(packets: &[Packet]) -> M {
    let packet = packets.iter().find(|p| p.opcode == M::OPCODE as u16).expect("message not sent");
    packet.decode_server().unwrap()
}

/// What a client receives on entering the world, around the entities it sees.
fn entry_opcodes(seen: &[Opcode], ability_items: usize) -> Vec<Opcode> {
    use Opcode::*;
    let mut opcodes = vec![
        ServerChangeWorld,
        ServerCharacterFlagsUpdated,
        ServerEntityCreate,
        ServerSetUnitPathType,
        ServerPlayerChanged,
    ];
    opcodes.extend_from_slice(seen);
    opcodes.extend([
        ServerTimeOfDay,
        ServerPathInitialise,
        ServerHousingBasics,
        ServerHousingNeighbours,
        ServerInstanceSettings,
        ServerMovementControl,
        ServerCostumeList,
        ServerCostumeItemList,
        ServerPlayerCreate,
        ServerTitles,
    ]);
    opcodes.extend(std::iter::repeat_n(ServerItemAdd, ability_items));
    opcodes.extend([ServerAbilityBook, ServerAbilityPoints]);
    opcodes.extend([ServerActionSet; 4]);
    opcodes.extend([ServerAmpList; 4]);
    opcodes.extend([
        ServerCooldownList,
        ServerPetCustomisationList,
        ServerDatacubeUpdateList,
        ServerMailAvailable,
        ServerQuestInit,
        ServerAchievementInit,
        ServerPremiumRewards,
        ServerResurrectionState,
        ServerStanceChanged,
        ServerPhaseVisibilityWorldLocation,
        ServerChat,
        ServerGuildInit,
        ServerMatchingQueueStatus,
        // The friendship side's answer to the login.
        ServerFriendshipAccountList,
        ServerFriendshipAccountInviteList,
        ServerFriendshipAccountPersonalStatus,
        ServerFriendshipList,
        ServerFriendshipInviteList,
    ]);
    opcodes
}

fn say(text: &str, chat_message_id: u16) -> ClientChat {
    ClientChat {
        channel: Channel { channel_type: channel::SAY, chat_id: 0 },
        message: text.into(),
        chat_message_id,
        ..Default::default()
    }
}

#[tokio::test]
async fn two_players_meet_in_the_world() {
    let servers = Servers::start().await;
    servers.store.add_account_role(servers.account_id, role::ADMINISTRATOR);
    let mut first = servers.world_client().await;
    assert_eq!(first.create_character(&create(1, "Étoile Filante")).await.unwrap().character_id, 1);
    let mut second = servers.world_client_for(OTHER_EMAIL).await;
    assert_eq!(second.create_character(&create(1, "Gamma Ray")).await.unwrap().character_id, 2);
    assert_eq!(servers.characters.created(2).unwrap().account_id, servers.other_account_id);

    // The first player enters alone.
    let entry = first.enter_world(1).await.unwrap();
    assert_eq!(opcodes(&entry), entry_opcodes(&[], 2));
    let world: ServerChangeWorld = find(&entry);
    // NexusForever stores no rotation when it creates a character: new characters face yaw 0.
    assert_eq!((world.world_id, world.position, world.yaw), (3460, [29.1, -853.8, -560.1], 0.0));
    let own: ServerEntityCreate = find(&entry);
    let EntityModel::Player(model) = &own.model else { panic!("a player has a player model") };
    assert_eq!((model.id, model.name.as_str(), model.realm_id), (1, "Étoile Filante", 1));
    assert_eq!(own.visible_items.iter().map(|v| (v.slot, v.display_id)).collect::<Vec<_>>(), [(1, 321), (20, 77)]);
    let create_packet: ServerPlayerCreate = find(&entry);
    assert_eq!(create_packet.inventory.iter().map(|i| i.item.item2_id).collect::<Vec<_>>(), [100]);
    let motd: ServerChat =
        entry.iter().find(|p| p.opcode == Opcode::ServerChat as u16).unwrap().decode_server().unwrap();
    assert_eq!(
        (motd.channel.channel_type, motd.from_name.as_str(), motd.text.as_str()),
        (channel::REALM, "MOTD", MOTD)
    );
    assert!(servers.characters.is_online(1));
    first.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    first.expect::<ServerPlayerEnteredWorld>().await.unwrap();

    // The second sees the first on entering, and the first sees the second arrive.
    let entry = second.enter_world(2).await.unwrap();
    use Opcode::{ServerEntityCreate as Create, ServerSetUnitPathType as Path};
    assert_eq!(opcodes(&entry), entry_opcodes(&[Create, Path], 2));
    let seen: Vec<ServerEntityCreate> =
        entry.iter().filter(|p| p.opcode == Create as u16).map(|p| p.decode_server().unwrap()).collect();
    let (first_guid, second_guid) = (seen[1].guid, seen[0].guid);
    assert_ne!(first_guid, second_guid);
    assert_eq!(seen[1].commands.len(), 8);
    assert_eq!(
        seen[1].commands[6],
        EntityCommand::SetStateDefault { strafe: false },
        "the commands players start with"
    );
    let arrived: ServerEntityCreate = second_arrival(&mut first).await;
    assert_eq!(arrived.guid, second_guid);
    second.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    second.expect::<ServerPlayerEnteredWorld>().await.unwrap();

    // The second player moves: the first one's client is told.
    let moved = [29.5, -853.8, -561.0];
    let movement = ClientEntityCommand {
        time: 1000,
        commands: ClientCommands(vec![
            EntityCommand::SetPosition { position: moved, blend: true },
            EntityCommand::SetMove { movement: PackedVector3([0.0, 0.0, 1.0]), blend: false },
        ]),
    };
    second.send(&movement).await.unwrap();
    let command: ServerEntityCommand = first.expect().await.unwrap();
    assert_eq!(command.guid, second_guid);
    assert_eq!(command.commands[1], EntityCommand::SetPosition { position: moved, blend: true });

    // Local chat reaches the other player; a filtered word is refused.
    second.send(&say("Salut !", 7)).await.unwrap();
    let accepted: ServerChatAccept = second.expect().await.unwrap();
    assert_eq!(
        (accepted.sender_name.as_str(), accepted.unit_id, accepted.chat_message_id),
        ("Gamma Ray", second_guid, 7)
    );
    let heard: ServerChat = first.expect().await.unwrap();
    assert_eq!(
        (heard.channel.channel_type, heard.from_name.as_str(), heard.text.as_str(), heard.unit_id),
        (channel::SAY, "Gamma Ray", "Salut !", u64::from(second_guid))
    );
    second.send(&say("darn it", 8)).await.unwrap();
    let refused: ServerChatResult = second.expect().await.unwrap();
    assert_eq!(refused.chat_result, 17);

    // A command typed in the chat answers in the system channel, to its author only.
    first.send(&say("!help", 9)).await.unwrap();
    first.expect::<ServerChatAccept>().await.unwrap();
    let answer: ServerChat = first.expect().await.unwrap();
    assert_eq!((answer.channel.channel_type, answer.unit_id), (channel::SYSTEM, u64::from(first_guid)));
    assert!(!answer.text.is_empty());

    // The same account cannot enter twice.
    let mut again = servers.world_client().await;
    assert_eq!(again.select_character(1).await.unwrap().result, CharacterSelectResult::FailedCharacterInWorld);
    drop(again);

    // A player logs out after 30 seconds; an administrator at once.
    second.send(&ClientLogoutRequest { initiated: true }).await.unwrap();
    assert_eq!(second.expect::<ServerLogoutUpdate>().await.unwrap().time_till_logout, 30_000);
    second.send(&ClientLogoutConfirm).await.unwrap();
    second.send(&ClientLogoutRequest { initiated: false }).await.unwrap();
    while first.try_receive(Duration::from_millis(100)).await.unwrap().is_some() {}
    first.send(&ClientLogoutRequest { initiated: true }).await.unwrap();
    assert_eq!(first.expect::<ServerLogoutUpdate>().await.unwrap().time_till_logout, 0);
    first.send(&ClientLogoutConfirm).await.unwrap();
    assert!(first.expect::<ServerLogout>().await.unwrap().requested);
    let gone: ServerEntityDestroy = second.expect().await.unwrap();
    assert_eq!(gone.guid, first_guid);
    let save = saved(&servers.characters, 1).await;
    assert_eq!((save.position.world_id, save.position.location), (3460, [29.1, -853.8, -560.1]));
    assert!(!servers.characters.is_online(1));
    // Back on the character screen.
    assert_eq!(first.character_list().await.unwrap().list.characters.len(), 1);

    // A client that disconnects leaves the game too, saved where it was.
    drop(second);
    assert_eq!(saved(&servers.characters, 2).await.position.location, moved);
}

fn custom(chat_id: u64) -> Channel {
    Channel { channel_type: channel::CUSTOM, chat_id }
}

fn chat(channel: Channel, text: &str, chat_message_id: u16) -> ClientChat {
    ClientChat { channel, message: text.into(), chat_message_id, ..Default::default() }
}

fn join(name: &str, password: &str) -> ClientChatJoin {
    ClientChatJoin { channel_type: channel::CUSTOM, name: name.into(), password: password.into(), order: 1 }
}

/// What the chat database knows of a character, once the world has written it.
async fn chat_online(chat: &MemoryChatStore, character_id: u64, online: bool) {
    let character = ChatCharacter { character_id, realm_id: 1 };
    for _ in 0..250 {
        if chat.character(character).is_some_and(|c| c.online == online) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("character {character_id} not written online: {online}");
}

#[tokio::test]
async fn players_whisper_share_channels_and_find_each_other() {
    let servers = Servers::start().await;
    let mut first = servers.world_client().await;
    first.create_character(&create(1, "Étoile Filante")).await.unwrap();
    let mut second = servers.world_client_for(OTHER_EMAIL).await;
    second.create_character(&create(1, "Gamma Ray")).await.unwrap();
    first.enter_world(1).await.unwrap();
    first.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    first.expect::<ServerPlayerEnteredWorld>().await.unwrap();
    second.enter_world(2).await.unwrap();
    second_arrival(&mut first).await;
    second.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    second.expect::<ServerPlayerEnteredWorld>().await.unwrap();
    chat_online(&servers.chat, 2, true).await;
    let realm_channels: Vec<(u64, u16)> = servers.chat.channels().iter().map(|c| (c.chat_id, c.channel_type)).collect();
    assert_eq!(realm_channels, [(1, channel::TRADE), (2, channel::NEXUS)], "created as the world started");

    // A whisper, named after its recipient; nobody of that name.
    let whisper = |to: &str| ClientChatWhisper {
        to_name: to.into(),
        message: "Psst !".into(),
        chat_message_id: 4,
        ..Default::default()
    };
    second.send(&whisper("étoile filante")).await.unwrap();
    let accepted: ServerChatAccept = second.expect().await.unwrap();
    assert_eq!((accepted.sender_name.as_str(), accepted.chat_message_id), ("Étoile Filante", 4));
    let heard: ServerChat = first.expect().await.unwrap();
    assert_eq!(
        (heard.channel.channel_type, heard.from_name.as_str(), heard.text.as_str()),
        (channel::WHISPER, "Gamma Ray", "Psst !")
    );
    second.send(&whisper("Personne")).await.unwrap();
    let failed: ServerChatWhisperFail = second.expect().await.unwrap();
    assert_eq!((failed.character_to.as_str(), failed.chat_message_id), ("Personne", 4));

    // A custom channel with a password: created by the first player, who owns it.
    first.send(&join("Rôlistes", "secret")).await.unwrap();
    let joined: ServerChatJoin = first.expect().await.unwrap();
    assert_eq!(
        (joined.channel, joined.flags, joined.member_count, joined.order),
        (custom(3), member_flags::OWNER, 1, 1)
    );
    second.send(&join("rôlistes", "faux")).await.unwrap();
    let refused: ServerChatJoinResult = second.expect().await.unwrap();
    assert_eq!(refused.result, chat_result::BAD_PASSWORD);
    second.send(&join("rôlistes", "secret")).await.unwrap();
    let joined: ServerChatJoin = second.expect().await.unwrap();
    assert_eq!((joined.channel, joined.name.as_str(), joined.member_count), (custom(3), "Rôlistes", 2));

    // Its text, then the trade channel's, reach the other player.
    first.send(&chat(custom(3), "Bonjour", 5)).await.unwrap();
    assert_eq!(first.expect::<ServerChatAccept>().await.unwrap().chat_message_id, 5);
    let heard: ServerChat = second.expect().await.unwrap();
    assert_eq!(
        (heard.channel, heard.from_name.as_str(), heard.text.as_str()),
        (custom(3), "Étoile Filante", "Bonjour")
    );
    second.send(&chat(Channel { channel_type: channel::TRADE, chat_id: 0 }, "À vendre", 6)).await.unwrap();
    second.expect::<ServerChatAccept>().await.unwrap();
    let heard: ServerChat = first.expect().await.unwrap();
    assert_eq!((heard.channel.channel_type, heard.text.as_str()), (channel::TRADE, "À vendre"));
    // No map here, so no zone channel; and no party yet.
    for (channel_type, result) in
        [(channel::ZONE, chat_result::DOESNT_EXIST), (channel::PARTY, chat_result::NOT_IN_GROUP)]
    {
        first.send(&chat(Channel { channel_type, chat_id: 0 }, "Hé", 7)).await.unwrap();
        assert_eq!(first.expect::<ServerChatResult>().await.unwrap().chat_result, result);
    }

    // The members, then `/who`: everyone, then the level 1 characters whose name has "gamma".
    first.send(&ClientChatList { channel: custom(3) }).await.unwrap();
    let list: ServerChatList = first.expect().await.unwrap();
    assert_eq!(list.members.0, [("Étoile Filante".into(), member_flags::OWNER), ("Gamma Ray".into(), 0)]);
    first.send(&ClientWhoRequest::default()).await.unwrap();
    let who: ServerWhoResponse = first.expect().await.unwrap();
    let found: Vec<(&str, &str, u32)> =
        who.players.iter().map(|p| (p.name.as_str(), p.realm.as_str(), p.level)).collect();
    assert_eq!(
        (who.result, found),
        (who_result::OK, vec![("Étoile Filante", "StarCore", 1), ("Gamma Ray", "StarCore", 1)])
    );
    let request = ClientWhoRequest {
        parameters: vec![WhoParameter::Level { bottom: 1, top: 2 }, WhoParameter::Player("GAMMA".into())],
        parameter_group_counts: vec![],
    };
    first.send(&request).await.unwrap();
    let who: ServerWhoResponse = first.expect().await.unwrap();
    assert_eq!(who.players.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Gamma Ray"]);

    // The owner kicks the second player, who is told.
    first.send(&ClientChatKick { channel: custom(3), character_name: "gamma ray".into() }).await.unwrap();
    let kicked: ServerChatAction = first.expect().await.unwrap();
    assert_eq!((kicked.action, kicked.name_acted_on.as_str()), (chat_action::KICKED, "Gamma Ray"));
    assert_eq!(second.expect::<ServerChatLeave>().await.unwrap().leave, leave_reason::KICKED);

    // The chat database keeps the channel; the first player leaves and comes back into it.
    drop(first);
    chat_online(&servers.chat, 1, false).await;
    let channels = servers.chat.channels();
    let kept = channels.iter().find(|c| c.chat_id == 3).unwrap();
    assert_eq!((kept.name.as_deref(), kept.password.as_deref()), (Some("Rôlistes"), Some("secret")));
    assert_eq!(kept.owner.map(|o| o.character_id), Some(1));
    assert_eq!(kept.members.iter().map(|m| m.character.character_id).collect::<Vec<_>>(), [1]);
    assert!(channels.iter().filter(|c| c.channel_type != channel::CUSTOM).all(|c| c.members.is_empty()));
    let mut first = servers.world_client().await;
    first.enter_world(1).await.unwrap();
    let rejoined: ServerChatJoin = first.expect().await.unwrap();
    assert_eq!((rejoined.channel, rejoined.flags, rejoined.member_count), (custom(3), member_flags::OWNER, 1));
}

/// What the first player receives when the second one arrives: its entity, then its path.
async fn second_arrival(client: &mut WorldClient) -> ServerEntityCreate {
    let create = client.expect().await.unwrap();
    client.expect::<ServerSetUnitPathType>().await.unwrap();
    create
}

/// The character's save, once its connection has made it.
async fn saved(characters: &MemoryCharacterStore, character_id: u64) -> LogoutSave {
    for _ in 0..250 {
        if let Some(save) = characters.logout_save(character_id) {
            return save;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("character {character_id} not saved");
}

#[tokio::test]
async fn creatures_stand_in_the_world() {
    let servers = Servers::start().await;
    let start = [29.1, -853.8, -560.1];
    let entity = |id: u32, entity_type: u8, x: f32| WorldEntity {
        id,
        entity_type,
        creature: 900,
        world: 3460,
        position: [start[0] + x, start[1], start[2]],
        rotation: [1.25, 0.0, 0.0],
        display_info: 22283,
        faction1: 171,
        faction2: 171,
        ..Default::default()
    };
    let vendor =
        WorldEntity { vendor: Some(Vendor::default()), emote: Some(0), ..entity(10, entity_type::NON_PLAYER, 10.0) };
    servers.world_entities.add_entity(vendor);
    servers.world_entities.add_entity(entity(11, entity_type::DOOR, -20.0));
    servers.world_entities.add_entity(entity(12, entity_type::TAXI, 5.0));
    servers.world_entities.add_entity(entity(13, entity_type::HARVEST_UNIT, 400.0));
    servers.world_entities.add_entity(WorldEntity { world: 22, ..entity(14, entity_type::HARVEST_UNIT, 0.0) });

    let mut client = servers.world_client().await;
    assert_eq!(client.create_character(&create(1, "Étoile Filante")).await.unwrap().character_id, 1);
    let entry = client.enter_world(1).await.unwrap();
    use Opcode::ServerEntityCreate as Create;
    assert_eq!(opcodes(&entry), entry_opcodes(&[Create, Create], 2), "the vendor and the door; not the taxi");
    let seen: Vec<ServerEntityCreate> =
        entry.iter().filter(|p| p.opcode == Create as u16).map(|p| p.decode_server().unwrap()).collect();
    let (player, vendor, door) = (&seen[0], &seen[1], &seen[2]);
    assert_eq!(
        vendor.model,
        EntityModel::Creature { entity_type: entity_type::NON_PLAYER, creature_id: 900, quest_checklist_idx: 0 }
    );
    assert_eq!((vendor.create_flags, vendor.faction1, vendor.display_info), (0x04, 171, 22283));
    assert_eq!(vendor.commands[1], EntityCommand::SetPosition { position: [39.1, -853.8, -560.1], blend: false });
    assert_eq!(vendor.commands[4], EntityCommand::SetRotation { rotation: [1.25, 0.0, 0.0], blend: false });
    assert_eq!(door.model, EntityModel::Object { entity_type: entity_type::DOOR, creature_id: 900 });
    assert!(vendor.guid < door.guid && door.guid < player.guid, "the world's entities spawn before its first player");
    client.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    client.expect::<ServerPlayerEnteredWorld>().await.unwrap();

    // Walking to the harvest node: the vendor and the door go out of view, the node comes.
    let movement = ClientEntityCommand {
        time: 1000,
        commands: ClientCommands(vec![EntityCommand::SetPosition {
            position: [start[0] + 390.0, start[1], start[2]],
            blend: true,
        }]),
    };
    client.send(&movement).await.unwrap();
    let gone: [ServerEntityDestroy; 2] = [client.expect().await.unwrap(), client.expect().await.unwrap()];
    assert_eq!(gone.map(|d| d.guid), [vendor.guid, door.guid]);
    let node: ServerEntityCreate = client.expect().await.unwrap();
    assert_eq!(node.model, EntityModel::Object { entity_type: entity_type::HARVEST_UNIT, creature_id: 900 });
    assert_eq!(node.guid, door.guid + 1, "the taxi was left out");
}

fn at(location: u16, bag_index: u32) -> ItemLocation {
    ItemLocation { location, bag_index }
}

#[tokio::test]
async fn items_are_created_worn_split_destroyed_and_saved() {
    let servers = Servers::start().await;
    servers.store.add_account_role(servers.account_id, role::ADMINISTRATOR);
    let mut first = servers.world_client().await;
    assert_eq!(first.create_character(&create(1, "Étoile Filante")).await.unwrap().character_id, 1);
    let mut second = servers.world_client_for(OTHER_EMAIL).await;
    assert_eq!(second.create_character(&create(1, "Gamma Ray")).await.unwrap().character_id, 2);
    let entry = first.enter_world(1).await.unwrap();
    let chest = find::<ServerPlayerCreate>(&entry).inventory[0].item.guid;
    first.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    first.expect::<ServerPlayerEnteredWorld>().await.unwrap();
    let entry = second.enter_world(2).await.unwrap();
    let first_guid = entry
        .iter()
        .filter(|p| p.opcode == Opcode::ServerEntityCreate as u16)
        .map(|p| p.decode_server::<ServerEntityCreate>().unwrap().guid)
        .nth(1)
        .unwrap();
    second_arrival(&mut first).await;
    second.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    second.expect::<ServerPlayerEnteredWorld>().await.unwrap();

    // `!item add`: 25 potions make a full stack and one of 5, then a chest; nothing is written in the chat.
    first.send(&say("!item add 200 25", 1)).await.unwrap();
    first.expect::<ServerChatAccept>().await.unwrap();
    let full: ServerItemAdd = first.expect().await.unwrap();
    let five: ServerItemAdd = first.expect().await.unwrap();
    let placed = |added: &ServerItemAdd| (added.item.item.location, added.item.item.stack_count, added.item.reason);
    assert_eq!((placed(&full), placed(&five)), ((at(1, 0), 20, 4), (at(1, 1), 5, 4)), "the cheat reason");
    first.send(&say("!item add 101", 2)).await.unwrap();
    first.expect::<ServerChatAccept>().await.unwrap();
    let better: ServerItemAdd = first.expect().await.unwrap();
    assert_eq!((better.item.item.item2_id, better.item.item.location), (101, at(1, 2)));
    let better = better.item.item.guid;
    first.send(&say("!item add 4242", 3)).await.unwrap();
    first.expect::<ServerChatAccept>().await.unwrap();
    assert_eq!(first.expect::<ServerChat>().await.unwrap().text, "Invalid item id!");

    // The better chest in place of the worn one: both clients see the new look and the new maximum health.
    first.send(&ClientItemMove { from: at(1, 2), to: at(0, 0) }).await.unwrap();
    let swap: ServerItemSwap = first.expect().await.unwrap();
    assert_eq!((swap.to.item_guid, swap.from.item_guid), (better, chest));
    assert_eq!((swap.to.drag_drop.location, swap.from.drag_drop.location), (0, 1));
    for client in [&mut first, &mut second] {
        let looks: ServerEntityVisualUpdate = client.expect().await.unwrap();
        assert_eq!(looks.unit_id, first_guid);
        assert_eq!(looks.item_visuals.iter().map(|v| (v.slot, v.display_id)).collect::<Vec<_>>(), [(1, 322), (20, 77)]);
        let properties: ServerEntityPropertiesUpdate = client.expect().await.unwrap();
        assert_eq!((properties.properties[0].property, properties.properties[0].value), (7, 250.0), "50 more");
        // Health comes back up to the new maximum from now on.
        client.skip(&[Opcode::ServerPlayerHealthUpdate, Opcode::ServerEntityHealthUpdate]);
    }

    // 5 potions split off the full stack, and the other stack of 5 destroyed.
    first.send(&ClientItemSplit { item_guid: full.item.item.guid, location: at(1, 5), count: 5 }).await.unwrap();
    let split: ServerItemAdd = first.expect().await.unwrap();
    assert_eq!((split.item.item.location, split.item.item.stack_count), (at(1, 5), 5));
    let left: ServerItemStackCountUpdate = first.expect().await.unwrap();
    assert_eq!((left.item_guid, left.stack_count), (full.item.item.guid, 15));
    first.send(&ClientItemDelete { from: at(1, 1) }).await.unwrap();
    assert_eq!(first.expect::<ServerItemDelete>().await.unwrap().item_guid, five.item.item.guid);
    assert!(second.try_receive(Duration::from_millis(100)).await.unwrap().is_none(), "the others see nothing of it");

    // Saved on leaving; the inventory is the same on coming back.
    drop(first);
    let save = saved(&servers.characters, 1).await;
    let ids = |items: &[starcore_database::NewItem]| items.iter().map(|i| i.id).collect::<Vec<_>>();
    assert_eq!(ids(&save.items.created), [better, full.item.item.guid, split.item.item.guid]);
    assert_eq!(ids(&save.items.changed), [chest]);
    assert!(save.items.deleted.is_empty(), "the stack destroyed was never saved");
    let mut again = servers.world_client().await;
    let entry = again.enter_world(1).await.unwrap();
    let inventory: Vec<_> = find::<ServerPlayerCreate>(&entry)
        .inventory
        .iter()
        .map(|i| (i.item.item2_id, i.item.location, i.item.stack_count))
        .collect();
    assert_eq!(inventory, [(101, at(0, 0), 1), (200, at(1, 0), 15), (100, at(1, 2), 1), (200, at(1, 5), 5)]);
}

/// [`game_data`], with creatures of 1000 health and a first ability that hits for 380 to 408 around its caster.
fn fight_game_data() -> GameData {
    let mut game = game_data();
    game.unit_properties.insert(7, UnitProperty::default());
    // `DamageDealtMultiplierPhysical`, the same at every level.
    game.unit_properties.insert(141, UnitProperty { default_value: 1.0, flags: 1, ..Default::default() });
    let mut values = vec![0.0; 100];
    values[7] = 1000.0;
    game.creature_levels.insert(1, values);
    game.creature_level_count = 1;
    game.spells.spells.insert(6000, SpellEntry { id: 6000, base: 5000, tier: 1, ..Default::default() });
    game.spells.tiers.insert((5000, 1), 6000);
    game.spells.effects.insert(
        6000,
        vec![SpellEffect {
            id: 7000,
            target_flags: 4,
            effect_type: effect_type::DAMAGE,
            damage_type: 1,
            data_bits: [1.0f32.to_bits(), 400, 0, 0],
            ..Default::default()
        }],
    );
    let circle = TelegraphDamage { id: 77, shape: shape::CIRCLE, params: [10.0, 0.0, 0.0], ..Default::default() };
    game.spells.telegraphs.insert(6000, vec![circle]);
    game
}

#[tokio::test]
async fn a_player_fights_a_creature_until_it_dies() {
    let servers = Servers::start_with(fight_game_data()).await;
    let start = [29.1, -853.8, -560.1];
    servers.world_entities.add_entity(WorldEntity {
        id: 20,
        entity_type: entity_type::NON_PLAYER,
        creature: 900,
        world: 3460,
        position: [start[0] + 4.0, start[1], start[2]],
        faction1: 171,
        faction2: 171,
        stats: vec![(10, 1.0)],
        ..Default::default()
    });
    let mut client = servers.world_client().await;
    assert_eq!(client.create_character(&create(1, "Étoile Filante")).await.unwrap().character_id, 1);
    let entry = client.enter_world(1).await.unwrap();
    let seen: Vec<ServerEntityCreate> = entry
        .iter()
        .filter(|p| p.opcode == Opcode::ServerEntityCreate as u16)
        .map(|p| p.decode_server().unwrap())
        .collect();
    let (player, creature) = (seen[0].guid, seen[1].guid);
    client.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    client.expect::<ServerPlayerEnteredWorld>().await.unwrap();
    client.send(&ClientEntitySelect { guid: creature }).await.unwrap();

    let cast = ClientCastSpell {
        client_spell_cast_unique_id: 1,
        bag_index: 0,
        target_unit_id: creature,
        button_pressed: true,
    };
    client.send(&cast).await.unwrap();
    let started: ServerSpellStart = client.expect().await.unwrap();
    assert_eq!((started.spell4_id, started.root_spell4_id, started.caster_id), (6000, 6000, player));
    let packets = client.receive_until(Opcode::ServerSpellGo).await.unwrap();
    assert_eq!(
        opcodes(&packets),
        [
            // The creature, targeted by the player, shows it its threat list; it enters combat, then the player.
            Opcode::ServerEntityThreatListUpdate,
            Opcode::ServerUnitEnteredCombat,
            Opcode::ServerEntityStatUpdateInteger,
            Opcode::ServerEntityStandState,
            Opcode::ServerUnitEnteredCombat,
            Opcode::ServerEntityStatUpdateInteger,
            // The creature's shield and health.
            Opcode::ServerEntityStatUpdateInteger,
            Opcode::ServerEntityHealthUpdate,
            Opcode::ServerSpellGo,
        ]
    );
    let go: ServerSpellGo = find(&packets);
    assert_eq!((go.server_unique_id, go.phase), (started.server_unique_id, -1));
    let hit = &go.target_info_data[0];
    assert_eq!((hit.unit_id, hit.effect_info_data[0].spell4_effect_id), (creature, 7000));
    let damage = hit.effect_info_data[0].effect_result_data.adjusted_damage;
    assert!((380..=408).contains(&damage), "{damage}");

    // Two more hits kill it.
    let mut rest = Vec::new();
    for id in 2..=3 {
        client.send(&ClientCastSpell { client_spell_cast_unique_id: id, ..cast }).await.unwrap();
        rest.extend(client.receive_until(Opcode::ServerSpellGo).await.unwrap());
    }
    let death: ServerEntityDeathState = find(&rest);
    assert_eq!((death.unit_id, death.dead), (creature, true));
    let left: Vec<ServerUnitEnteredCombat> = rest
        .iter()
        .filter(|p| p.opcode == Opcode::ServerUnitEnteredCombat as u16)
        .map(|p| p.decode_server().unwrap())
        .collect();
    let out_of_combat = |unit_id| ServerUnitEnteredCombat { unit_id, in_combat: false };
    assert_eq!(left, [out_of_combat(creature), out_of_combat(player)], "nobody left to fight");
}

/// [`fight_game_data`], with the creatures' auto attack hitting their target for `damage`, creatures of faction 281
/// hostile to the players' 167, and three levels.
fn creature_fight_game_data(damage: u32) -> GameData {
    let mut game = fight_game_data();
    game.spells.spells.insert(5649, SpellEntry { id: 5649, base: 4947, tier: 1, ..Default::default() });
    game.spells.effects.insert(
        5649,
        vec![SpellEffect {
            id: 9000,
            target_flags: 2,
            effect_type: effect_type::DAMAGE,
            damage_type: 1,
            data_bits: [1.0f32.to_bits(), damage, 0, 0],
            ..Default::default()
        }],
    );
    game.spells.factions = Factions::new([(281, 0), (167, 0)].into(), &[(281, 167, 0)], &[281, 167]);
    game.xp_per_level = vec![(1, 0), (2, 100), (3, 300)];
    game.base_quest_xp = HashMap::from([(1, 400)]);
    game.level_differentials = (-4..=4).map(|d| (d, 1.0)).collect();
    game
}

fn creature_at(position: [f32; 3], faction: u16) -> WorldEntity {
    WorldEntity {
        id: 20,
        entity_type: entity_type::NON_PLAYER,
        creature: 900,
        world: 3460,
        position,
        faction1: faction,
        faction2: faction,
        stats: vec![(10, 1.0)],
        ..Default::default()
    }
}

#[tokio::test]
async fn hostile_creatures_kill_players_who_wake_up() {
    let servers = Servers::start_with(creature_fight_game_data(100_000)).await;
    let start = [29.1, -853.8, -560.1];
    servers.world_entities.add_entity(creature_at([start[0] + 8.0, start[1], start[2]], 281));
    let mut client = servers.world_client().await;
    assert_eq!(client.create_character(&create(1, "Étoile Filante")).await.unwrap().character_id, 1);
    let entry = client.enter_world(1).await.unwrap();
    let seen: Vec<u32> = entry
        .iter()
        .filter(|p| p.opcode == Opcode::ServerEntityCreate as u16)
        .map(|p| p.decode_server::<ServerEntityCreate>().unwrap().guid)
        .collect();
    let (player, creature) = (seen[0], seen[1]);
    client.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();

    // Eight metres away, the creature attacks: it runs to the player and kills it at the first hit.
    let packets = client.receive_until(Opcode::ServerResurrectionShow).await.unwrap();
    let aggro: ServerEntityAggroSwitch = find(&packets);
    assert_eq!((aggro.unit_id, aggro.target_id), (creature, player));
    let run: ServerEntityCommand = find(&packets);
    assert!(run.server_controlled && run.guid == creature);
    assert!(matches!(run.commands[1], EntityCommand::SetPositionPath(_)), "{:?}", run.commands);
    let attack: ServerSpellStart = find(&packets);
    assert_eq!((attack.spell4_id, attack.caster_id), (5649, creature));
    let death: ServerEntityDeathState = find(&packets);
    assert_eq!((death.unit_id, death.dead), (player, true));
    let ghost = packets
        .iter()
        .filter(|p| p.opcode == Opcode::ServerEntityCreate as u16)
        .map(|p| p.decode_server::<ServerEntityCreate>().unwrap())
        .find(|e| matches!(e.model, EntityModel::Ghost(_)))
        .expect("the ghost");
    let EntityModel::Ghost(model) = &ghost.model else { unreachable!() };
    assert_eq!(model.name, "Étoile Filante");
    let control: ServerMovementControl = find(&packets);
    assert_eq!(control.unit_id, ghost.guid, "the client moves the ghost");
    let show: ServerResurrectionShow = find(&packets);
    assert_eq!((show.ghost_id, show.dead, show.show_rez_flags), (ghost.guid, true, 65));

    // The ghost walks; then the player wakes up where it fell, with half its health.
    let walk = ClientEntityCommand {
        time: 2000,
        commands: ClientCommands(vec![EntityCommand::SetPosition {
            position: [start[0] - 5.0, start[1], start[2]],
            blend: true,
        }]),
    };
    client.send(&walk).await.unwrap();
    client
        .send(&ClientResurrectAccept {
            unit_id: player,
            unknown1: 0,
            rez_type: u32::from(resurrection_type::WAKE_HERE),
        })
        .await
        .unwrap();
    let packets = client.receive_until(Opcode::ServerMovementControl).await.unwrap();
    // The last health it was told of, as it died, was 0.
    let health: ServerPlayerHealthUpdate = packets
        .iter()
        .rev()
        .find(|p| p.opcode == Opcode::ServerPlayerHealthUpdate as u16)
        .unwrap()
        .decode_server()
        .unwrap();
    assert_eq!((health.unit_id, health.health), (player, 500));
    let alive: ServerEntityDeathState = find(&packets);
    assert_eq!((alive.unit_id, alive.dead, alive.rez_health), (player, false, 500));
    let gone: ServerEntityDestroy = find(&packets);
    assert_eq!(gone.guid, ghost.guid);
    let control: ServerMovementControl = find(&packets);
    assert_eq!(control.unit_id, player, "the client moves the body again");
}

#[tokio::test]
async fn kills_give_experience_and_levels() {
    let servers = Servers::start_with(creature_fight_game_data(1)).await;
    servers.store.add_account_role(servers.account_id, role::ADMINISTRATOR);
    let start = [29.1, -853.8, -560.1];
    // A creature of no faction: it fights back but does not attack first.
    servers.world_entities.add_entity(creature_at([start[0] + 4.0, start[1], start[2]], 171));
    let mut client = servers.world_client().await;
    assert_eq!(client.create_character(&create(1, "Étoile Filante")).await.unwrap().character_id, 1);
    let entry = client.enter_world(1).await.unwrap();
    let seen: Vec<u32> = entry
        .iter()
        .filter(|p| p.opcode == Opcode::ServerEntityCreate as u16)
        .map(|p| p.decode_server::<ServerEntityCreate>().unwrap().guid)
        .collect();
    let (player, creature) = (seen[0], seen[1]);
    client.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    client.expect::<ServerPlayerEnteredWorld>().await.unwrap();

    // Three hits kill it: 400 quest experience at its level, half of it for a kill, a quarter more for the
    // administrator's signature account: level 2.
    let cast = ClientCastSpell {
        client_spell_cast_unique_id: 1,
        bag_index: 0,
        target_unit_id: creature,
        button_pressed: true,
    };
    let mut packets = Vec::new();
    for id in 1..=3 {
        client.send(&ClientCastSpell { client_spell_cast_unique_id: id, ..cast }).await.unwrap();
        packets.extend(client.receive_until(Opcode::ServerSpellGo).await.unwrap());
    }
    // The reward comes as the creature dies, before it forgets who fought it.
    let death: ServerEntityDeathState = find(&packets);
    assert_eq!((death.unit_id, death.dead), (creature, true));
    let after_death =
        opcodes(&packets).into_iter().skip_while(|&o| o != Opcode::ServerEntityDeathState).collect::<Vec<_>>();
    assert_eq!(
        after_death[..5],
        [
            Opcode::ServerEntityDeathState,
            Opcode::ServerExperienceGained,
            Opcode::ServerEntityStatUpdateInteger,
            Opcode::ServerEntityPropertiesUpdate,
            Opcode::ServerEntityThreatUpdate,
        ]
    );
    let gained: ServerExperienceGained = find(&packets);
    assert_eq!(
        (gained.total_xp_gained, gained.signature_xp_amount, gained.rest_xp_amount, gained.reason, gained.unit_target),
        (250, 50, 0, exp_reason::KILL_CREATURE, creature)
    );
    let level = packets
        .iter()
        .filter(|p| p.opcode == Opcode::ServerEntityStatUpdateInteger as u16)
        .map(|p| p.decode_server::<ServerEntityStatUpdateInteger>().unwrap())
        .find(|s| s.stat == 10)
        .expect("the level");
    assert_eq!((level.unit_id, level.value), (player, 2));

    // `!character xp`: 150 more, and its signature bonus, level 3; `!character level` refuses to go down.
    client.send(&say("!character xp 150", 1)).await.unwrap();
    let packets = client.receive_until(Opcode::ServerEntityPropertiesUpdate).await.unwrap();
    let gained: ServerExperienceGained = find(&packets);
    assert_eq!((gained.total_xp_gained, gained.reason), (187, exp_reason::CHEAT));
    client.send(&say("!character level 2", 2)).await.unwrap();
    let refused = client.receive_until(Opcode::ServerChat).await.unwrap();
    let refused: ServerChat = find(&refused);
    assert_eq!(refused.text, "Level must be greater than your current level and less than max level.");

    // Saved on leaving.
    drop(client);
    let save = saved(&servers.characters, 1).await;
    assert_eq!((save.level, save.total_xp, save.rest_bonus_xp), (3, 437, 0));
}

/// The opcodes of loot, vendors, items and currencies among packets: combat and regeneration may come in between.
fn trade_opcodes(packets: &[Packet]) -> Vec<Opcode> {
    use Opcode::*;
    let trade = [
        ServerLootGrant,
        ServerLootRemove,
        ServerChannelUpdateLoot,
        ServerCombatReward,
        ServerItemAdd,
        ServerItemDelete,
        ServerItemStackCountUpdate,
        ServerBuybackItemUpdated,
        ServerBuybackItemRemoved,
        ServerGenericError,
        ServerVendorItemsUpdated,
    ];
    opcodes(packets).into_iter().filter(|o| trade.contains(o)).collect()
}

/// What a client received until a message, the packets it already has included.
async fn until(client: &mut WorldClient, mut packets: Vec<Packet>, opcode: Opcode) -> Vec<Packet> {
    if !packets.iter().any(|p| p.opcode == opcode as u16) {
        packets.extend(client.receive_until(opcode).await.unwrap());
    }
    packets
}

#[tokio::test]
async fn creatures_leave_loot_that_vendors_buy_back() {
    let mut game = creature_fight_game_data(1);
    game.currencies = HashMap::from([(1, CurrencyEntry::default())]);
    // Potions: 30 credits at vendors, which pay 5 for one.
    let potion = ItemEntry { buy_price: [(1, 30), (0, 0)], sell_price: [(1, 5), (0, 0)], ..game.items[&200] };
    game.items.insert(200, potion);
    let always = |item_type, static_id, count| LootItem {
        group_id: 1,
        item_type,
        static_id,
        probability: 100.0,
        min_count: count,
        max_count: count,
    };
    let loot = LootTables {
        groups: vec![LootGroup {
            id: 1,
            parent_id: None,
            probability: 100.0,
            min_count: 0,
            max_count: 0,
            condition_type: 0,
            condition: 0,
        }],
        items: vec![always(loot_type::STATIC_ITEM as u8, 200, 3), always(loot_type::CASH as u8, 1, 40)],
        creatures: vec![(900, 1)],
    };
    let servers = Servers::start_with_loot(game, loot).await;
    servers.store.add_account_role(servers.account_id, role::ADMINISTRATOR);
    let start = [29.1, -853.8, -560.1];
    servers.world_entities.add_entity(creature_at([start[0] + 4.0, start[1], start[2]], 171));
    // A vendor of potions, out of reach of the player's spell.
    let potions = VendorItem { index: 0, item_id: 200, ..Default::default() };
    servers.world_entities.add_entity(WorldEntity {
        id: 21,
        vendor: Some(Vendor { items: vec![potions], ..Vendor::default() }),
        ..creature_at([start[0], start[1], start[2] + 30.0], 171)
    });
    let mut client = servers.world_client().await;
    assert_eq!(client.create_character(&create(1, "Étoile Filante")).await.unwrap().character_id, 1);
    let entry = client.enter_world(1).await.unwrap();
    let seen: Vec<ServerEntityCreate> = entry
        .iter()
        .filter(|p| p.opcode == Opcode::ServerEntityCreate as u16)
        .map(|p| p.decode_server().unwrap())
        .collect();
    let vendor = seen[1..].iter().find(|e| e.create_flags != 0).expect("the vendor").guid;
    let creature = seen[1..].iter().find(|e| e.create_flags == 0).expect("the creature").guid;
    client.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    client.expect::<ServerPlayerEnteredWorld>().await.unwrap();

    // Three hits kill the creature, which leaves the loot of its group.
    let cast = ClientCastSpell {
        client_spell_cast_unique_id: 1,
        bag_index: 0,
        target_unit_id: creature,
        button_pressed: true,
    };
    let mut packets = Vec::new();
    for id in 1..=3 {
        client.send(&ClientCastSpell { client_spell_cast_unique_id: id, ..cast }).await.unwrap();
        packets.extend(client.receive_until(Opcode::ServerSpellGo).await.unwrap());
    }
    let packets = until(&mut client, packets, Opcode::ServerLootNotify).await;
    let notify: ServerLootNotify = find(&packets);
    assert_eq!((notify.owner_unit_id, notify.explosion), (creature, false));
    let loot: Vec<(u32, u32, u32, bool)> =
        notify.loot_items.iter().map(|i| (i.loot_type, i.static_id, i.amount, i.can_loot)).collect();
    assert_eq!(loot, [(loot_type::STATIC_ITEM, 200, 3, true), (loot_type::CASH, 1, 40, true)]);
    let (potions_id, credits_id) = (notify.loot_items[0].loot_unit_id, notify.loot_items[1].loot_unit_id);

    // The potions, then the rest at once.
    client.send(&ClientLootItem { owner_unit_id: creature, loot_unit_id: potions_id, request: false }).await.unwrap();
    let packets = client.receive_until(Opcode::ServerItemAdd).await.unwrap();
    assert_eq!(trade_opcodes(&packets), [Opcode::ServerLootGrant, Opcode::ServerItemAdd]);
    let grant: ServerLootGrant = find(&packets);
    assert_eq!(
        (grant.owner_unit_id, grant.loot_item.loot_unit_id, grant.loot_item.static_id),
        (creature, potions_id, 200)
    );
    let added: ServerItemAdd = find(&packets);
    assert_eq!((added.item.item.item2_id, added.item.item.stack_count), (200, 3));
    let potions_at = added.item.item.location;
    client.send(&ClientLootItem { owner_unit_id: creature, loot_unit_id: potions_id, request: false }).await.unwrap();
    client.send(&ClientLootVacuum).await.unwrap();
    let packets = client.receive_until(Opcode::ServerLootRemove).await.unwrap();
    assert_eq!(
        trade_opcodes(&packets),
        [
            Opcode::ServerLootGrant,
            Opcode::ServerChannelUpdateLoot,
            Opcode::ServerCombatReward,
            Opcode::ServerLootRemove
        ],
        "the potions are taken already"
    );
    assert_eq!(find::<ServerLootGrant>(&packets).loot_item.loot_unit_id, credits_id);
    let gained: ServerChannelUpdateLoot = find(&packets);
    assert_eq!((gained.currency_id, gained.amount), (1, 40));
    let credits: ServerCombatReward = find(&packets);
    assert_eq!((credits.stat, credits.new_value), (0, 40));
    assert_eq!(find::<ServerLootRemove>(&packets).owner_unit_id, creature);

    // The vendor's list; the potions sold, then bought back.
    client.send(&ClientEntityInteract { unit_id: vendor, interaction: interaction::VENDOR }).await.unwrap();
    let list: ServerVendorItemsUpdated = find(&client.receive_until(Opcode::ServerVendorItemsUpdated).await.unwrap());
    assert_eq!(list.vendor_unit_id, vendor);
    assert_eq!(list.vendor_items.iter().map(|i| (i.stock_unique_id, i.static_db_id)).collect::<Vec<_>>(), [(0, 200)]);
    client.send(&ClientVendorSell { item_location: potions_at, quantity: 3 }).await.unwrap();
    let packets = client.receive_until(Opcode::ServerBuybackItemUpdated).await.unwrap();
    assert_eq!(
        trade_opcodes(&packets),
        [Opcode::ServerCombatReward, Opcode::ServerItemDelete, Opcode::ServerBuybackItemUpdated]
    );
    assert_eq!(find::<ServerCombatReward>(&packets).new_value, 55);
    let buyback = find::<ServerBuybackItemUpdated>(&packets).buyback_item;
    assert_eq!(
        (buyback.unique_id, buyback.item2_id, buyback.quantity, buyback.currency_type_id, buyback.currency_amount),
        (0, 200, 3, [1, 0], [15, 0])
    );
    client.send(&ClientBuybackItemFromVendor { unique_id: 0 }).await.unwrap();
    let packets = client.receive_until(Opcode::ServerBuybackItemRemoved).await.unwrap();
    assert_eq!(
        trade_opcodes(&packets),
        [Opcode::ServerCombatReward, Opcode::ServerItemAdd, Opcode::ServerBuybackItemRemoved]
    );
    assert_eq!(find::<ServerCombatReward>(&packets).new_value, 40);
    assert_eq!(find::<ServerItemAdd>(&packets).item.item.stack_count, 3);
    assert_eq!(find::<ServerBuybackItemRemoved>(&packets).unique_id, 0);

    // A potion bought joins the stack; a second one cannot be paid.
    client.send(&ClientVendorPurchase { stock_unique_id: 0, purchase_quantity: 1 }).await.unwrap();
    let packets = client.receive_until(Opcode::ServerItemStackCountUpdate).await.unwrap();
    assert_eq!(find::<ServerCombatReward>(&packets).new_value, 10);
    assert_eq!(find::<ServerItemStackCountUpdate>(&packets).stack_count, 4);
    client.send(&ClientVendorPurchase { stock_unique_id: 0, purchase_quantity: 1 }).await.unwrap();
    let refused: ServerGenericError = find(&client.receive_until(Opcode::ServerGenericError).await.unwrap());
    assert_eq!(refused.error, generic_error::VENDOR_NOT_ENOUGH_CASH);

    // `!currency character add`, then the potions sold once more, to be bought back after a new login.
    client.send(&say("!currency character add 1 100", 1)).await.unwrap();
    let packets = client.receive_until(Opcode::ServerCombatReward).await.unwrap();
    assert_eq!(find::<ServerCombatReward>(&packets).new_value, 110);
    client.send(&ClientVendorSell { item_location: potions_at, quantity: 1 }).await.unwrap();
    let packets = client.receive_until(Opcode::ServerBuybackItemUpdated).await.unwrap();
    assert_eq!(find::<ServerCombatReward>(&packets).new_value, 115);
    assert_eq!(find::<ServerItemStackCountUpdate>(&packets).stack_count, 3, "part of the stack");
    drop(client);
    let save = saved(&servers.characters, 1).await;
    assert_eq!(save.currencies, [(1, 115)]);
    let potions: Vec<u32> = save.items.created.iter().filter(|i| i.item_id == 200).map(|i| i.stack_count).collect();
    assert_eq!(potions, [3]);

    let mut client = servers.world_client().await;
    let entry = client.enter_world(1).await.unwrap();
    let create: ServerPlayerCreate = find(&entry);
    assert_eq!(create.money[0], 115);
    let buybacks: ServerBuybackItems = find(&entry);
    assert_eq!(
        buybacks.buyback_items.iter().map(|b| (b.unique_id, b.item2_id, b.quantity)).collect::<Vec<_>>(),
        [(0, 200, 1)],
        "the list counts from 0 again once empty"
    );
    let order = opcodes(&entry);
    let at = order.iter().position(|&o| o == Opcode::ServerBuybackItems).unwrap();
    assert_eq!(order[at - 1], Opcode::ServerPathInitialise);
}

/// [`creature_fight_game_data`] with quests:
/// - 10, from creature 901, handed in to it: kill creature 900, collect the virtual item 77 its kind leaves, talk to
///   creature 902. It gives two potions to carry, and rewards a chest, 150 experience and a choice of 7 credits;
/// - 11, which a call (30) offers at level 3 once 10 is done, achieved as it is taken and handed in through the
///   communicator for 25 credits;
/// - 12, for the commands: kill creature 905 three times.
fn quest_game_data() -> GameData {
    let mut game = creature_fight_game_data(1);
    game.currencies = HashMap::from([(1, CurrencyEntry::default())]);
    game.creatures.extend([(901, CreatureEntry::default()), (902, CreatureEntry::default())]);
    let objective = |kind, data, count| ObjectiveEntry { kind, data, count, ..Default::default() };
    let quests = &mut game.quests;
    quests.entries.insert(
        10,
        QuestEntry {
            id: 10,
            con_level: 1,
            pushed_items: vec![(200, 2)],
            objectives: vec![
                objective(objective_type::KILL_CREATURE, 900, 1),
                objective(objective_type::VIRTUAL_COLLECT, 77, 1),
                objective(objective_type::TALK_TO, 902, 1),
            ],
            reward_xp_override: 150,
            ..Default::default()
        },
    );
    quests.entries.insert(
        11,
        QuestEntry {
            id: 11,
            flags: quest_flags::COMMUNICATOR_RECEIVED,
            con_level: 1,
            prerequisite_quests: vec![10],
            reward_cash_override: 25,
            ..Default::default()
        },
    );
    let kill = objective(objective_type::KILL_CREATURE, 905, 3);
    quests.entries.insert(12, QuestEntry { id: 12, con_level: 1, objectives: vec![kill], ..Default::default() });
    quests.givers.insert(10, vec![901]);
    quests.receivers.insert(10, vec![901]);
    let reward = |id, kind, object_id, amount, flags| RewardEntry { id, kind, object_id, amount, flags };
    quests.rewards.insert(10, vec![reward(4, reward_type::ITEM, 101, 1, 0), reward(5, reward_type::MONEY, 1, 7, 1)]);
    quests.communicator.push(CommunicatorEntry { id: 30, quest: 11, min_level: 3, ..Default::default() });
    quests.virtual_drops.insert(900, vec![77]);
    quests.max_active = 40;
    game
}

fn state_changes(packets: &[Packet]) -> Vec<(u16, u8)> {
    packets
        .iter()
        .filter(|p| p.opcode == Opcode::ServerQuestStateChange as u16)
        .map(|p| p.decode_server::<ServerQuestStateChange>().unwrap())
        .map(|change| (change.quest_id, change.quest_state as u8))
        .collect()
}

fn objective_updates(packets: &[Packet]) -> Vec<(u16, u32, u32)> {
    packets
        .iter()
        .filter(|p| p.opcode == Opcode::ServerQuestObjectiveUpdate as u16)
        .map(|p| p.decode_server::<ServerQuestObjectiveUpdate>().unwrap())
        .map(|update| (update.quest_id, update.quest_objective_index, update.completed))
        .collect()
}

/// What a client received until it has `count` messages of a kind.
async fn until_count(client: &mut WorldClient, opcode: Opcode, count: usize) -> Vec<Packet> {
    let mut packets = Vec::new();
    while packets.iter().filter(|p: &&Packet| p.opcode == opcode as u16).count() < count {
        packets.extend(client.receive_until(opcode).await.unwrap());
    }
    packets
}

#[tokio::test]
async fn quests_are_taken_done_handed_in_and_saved() {
    use quest_state::{ACCEPTED, ACHIEVED, COMPLETED, MENTIONED};
    let servers = Servers::start_with(quest_game_data()).await;
    servers.store.add_account_role(servers.account_id, role::ADMINISTRATOR);
    let start = [29.1, -853.8, -560.1];
    servers.world_entities.add_entity(creature_at([start[0] + 4.0, start[1], start[2]], 171));
    // The quest giver and the one to talk to, out of reach of the player's spell.
    let npc =
        |id, creature, dz: f32| WorldEntity { id, creature, ..creature_at([start[0], start[1], start[2] + dz], 171) };
    servers.world_entities.add_entity(npc(21, 901, 30.0));
    servers.world_entities.add_entity(npc(22, 902, -30.0));
    let mut client = servers.world_client().await;
    assert_eq!(client.create_character(&create(1, "Étoile Filante")).await.unwrap().character_id, 1);
    let entry = client.enter_world(1).await.unwrap();
    assert_eq!(find::<ServerQuestInit>(&entry), ServerQuestInit::default());
    let by_creature: HashMap<u32, u32> = entry
        .iter()
        .filter(|p| p.opcode == Opcode::ServerEntityCreate as u16)
        .map(|p| p.decode_server::<ServerEntityCreate>().unwrap())
        .filter_map(|e| match e.model {
            EntityModel::Creature { creature_id, .. } => Some((creature_id, e.guid)),
            _ => None,
        })
        .collect();
    let (creature, talker) = (by_creature[&900], by_creature[&902]);
    assert!(by_creature.contains_key(&901), "the quest giver is in sight");
    client.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    client.expect::<ServerPlayerEnteredWorld>().await.unwrap();

    // Quest 10 from its giver in sight: the potions to carry, then the quest under way. Quest 11 cannot be taken: no
    // giver, no call yet; nothing is answered.
    let no_item = ItemLocation { location: NO_ITEM_LOCATION, bag_index: 0 };
    client.send(&ClientQuestAccept { item_location: no_item, quest_id: 11 }).await.unwrap();
    client.send(&ClientQuestAccept { item_location: no_item, quest_id: 10 }).await.unwrap();
    let packets = client.receive_until(Opcode::ServerQuestStateChange).await.unwrap();
    assert_eq!(opcodes(&packets), [Opcode::ServerItemAdd, Opcode::ServerQuestStateChange]);
    let potions = find::<ServerItemAdd>(&packets).item.item;
    assert_eq!((potions.item2_id, potions.stack_count), (200, 2));
    assert_eq!(state_changes(&packets), [(10, ACCEPTED)]);

    // The creature killed: its objective, and the quest item its kind leaves to those whose quests want it.
    let cast = ClientCastSpell {
        client_spell_cast_unique_id: 1,
        bag_index: 0,
        target_unit_id: creature,
        button_pressed: true,
    };
    let mut packets = Vec::new();
    for id in 1..=3 {
        client.send(&ClientCastSpell { client_spell_cast_unique_id: id, ..cast }).await.unwrap();
        packets.extend(client.receive_until(Opcode::ServerSpellGo).await.unwrap());
    }
    let packets = until(&mut client, packets, Opcode::ServerLootNotify).await;
    assert_eq!(objective_updates(&packets), [(10, 0, 1)]);
    let notify: ServerLootNotify = find(&packets);
    let loot: Vec<(u32, u32, u32)> = notify.loot_items.iter().map(|i| (i.loot_type, i.static_id, i.amount)).collect();
    assert_eq!(loot, [(loot_type::VIRTUAL_ITEM, 77, 1)]);
    let item = notify.loot_items[0].loot_unit_id;
    client.send(&ClientLootItem { owner_unit_id: creature, loot_unit_id: item, request: false }).await.unwrap();
    let packets = client.receive_until(Opcode::ServerLootRemove).await.unwrap();
    let order = [Opcode::ServerLootGrant, Opcode::ServerQuestObjectiveUpdate, Opcode::ServerLootRemove];
    assert_eq!(opcodes(&packets).into_iter().filter(|o| order.contains(o)).collect::<Vec<_>>(), order);
    assert_eq!(objective_updates(&packets), [(10, 1, 1)]);

    // Talking to the last one achieves the quest, and opens its dialog.
    client.send(&ClientEntityInteract { unit_id: talker, interaction: interaction::TALK_TO }).await.unwrap();
    let packets = client.receive_until(Opcode::ServerDialogStart).await.unwrap();
    assert_eq!(objective_updates(&packets), [(10, 2, 1)]);
    assert_eq!(state_changes(&packets), [(10, ACHIEVED)]);
    assert_eq!(find::<ServerDialogStart>(&packets).dialog_unit_id, talker);

    // Handed in to the giver with the credits chosen: the potions go back, the chest, the credits and the experience
    // come (with the signature bonus), level 3; the call that waited for it rings.
    let complete = ClientQuestComplete { quest_id: 10, reward_selection: 5, is_communicator_msg: false };
    client.send(&complete).await.unwrap();
    let packets = client.receive_until(Opcode::ServerCommunicatorMessage).await.unwrap();
    let deleted: ServerItemDelete = find(&packets);
    assert_eq!(deleted.item_guid, potions.guid);
    assert_eq!(find::<ServerItemAdd>(&packets).item.item.item2_id, 101);
    assert_eq!(find::<ServerCombatReward>(&packets).new_value, 7);
    let gained: ServerExperienceGained = find(&packets);
    assert_eq!((gained.total_xp_gained, gained.reason), (187, exp_reason::QUEST));
    assert_eq!(state_changes(&packets), [(10, COMPLETED), (11, MENTIONED)]);
    let call: ServerCommunicatorMessage = find(&packets);
    assert_eq!((call.communicator_messages_id, call.check_conditions), (30, true));

    // Quest 11 through the call: achieved as it is taken, handed in through the communicator.
    client.send(&ClientQuestAccept { item_location: no_item, quest_id: 11 }).await.unwrap();
    let packets = until_count(&mut client, Opcode::ServerQuestStateChange, 2).await;
    assert_eq!(state_changes(&packets), [(11, ACCEPTED), (11, ACHIEVED)]);
    let complete = ClientQuestComplete { quest_id: 11, reward_selection: 0, is_communicator_msg: true };
    client.send(&complete).await.unwrap();
    let packets = client.receive_until(Opcode::ServerQuestStateChange).await.unwrap();
    assert_eq!(find::<ServerCombatReward>(&packets).new_value, 32);
    assert_eq!(state_changes(&packets), [(11, COMPLETED)]);

    // The commands: quest 12 added, two kills of three, the list, then the rest achieved.
    client.send(&say("!quest add 12", 1)).await.unwrap();
    let packets = client.receive_until(Opcode::ServerQuestStateChange).await.unwrap();
    assert_eq!(state_changes(&packets), [(12, ACCEPTED)]);
    client.send(&say("!quest kill 905 2", 2)).await.unwrap();
    let packets = client.receive_until(Opcode::ServerChat).await.unwrap();
    assert_eq!(objective_updates(&packets), [(12, 0, 667)], "a kill count, in thousandths");
    assert_eq!(find::<ServerChat>(&packets).text, "Success! You've killed 2 of Creature ID: 905");
    client.send(&say("!quest list", 3)).await.unwrap();
    let packets = until_count(&mut client, Opcode::ServerChat, 3).await;
    let lines: Vec<ServerChat> =
        packets.iter().filter(|p| p.opcode == Opcode::ServerChat as u16).map(|p| p.decode_server().unwrap()).collect();
    let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, ["Active quests for Étoile Filante", "=============================", "(12) [Q]"]);
    let link = &lines[2].formats[0];
    assert_eq!((link.start_index, link.stop_index, &link.model), (5, 8, &ChatFormatModel::QuestId { quest2_id: 12 }));
    client.send(&say("!quest achieve 12", 4)).await.unwrap();
    let packets = client.receive_until(Opcode::ServerQuestStateChange).await.unwrap();
    assert_eq!(objective_updates(&packets), [(12, 0, 1000)]);
    assert_eq!(state_changes(&packets), [(12, ACHIEVED)]);
    client.send(&say("!quest add 99", 5)).await.unwrap();
    let refused: ServerChat = find(&client.receive_until(Opcode::ServerChat).await.unwrap());
    assert_eq!(refused.text, "Quest id 99 is invalid!");

    // Saved on leaving, and back at the next login.
    drop(client);
    let save = saved(&servers.characters, 1).await;
    let mut quests: Vec<_> = save.quests.saved.iter().map(|q| (q.quest_id, q.state, q.objectives.clone())).collect();
    quests.sort();
    assert_eq!(
        quests,
        [(10, COMPLETED, vec![(0, 1), (1, 1), (2, 1)]), (11, COMPLETED, vec![]), (12, ACHIEVED, vec![(0, 1000)])]
    );
    assert_eq!(save.currencies, [(1, 32)]);
    let mut client = servers.world_client().await;
    let entry = client.enter_world(1).await.unwrap();
    let init: ServerQuestInit = find(&entry);
    let mut completed: Vec<u16> = init.completed.iter().map(|q| q.quest_id).collect();
    completed.sort();
    assert_eq!(completed, [10, 11]);
    assert_eq!(
        init.active.iter().map(|q| (q.quest_id, q.state, q.objectives[0].progress)).collect::<Vec<_>>(),
        [(12, ACHIEVED, 1000)]
    );
}

/// The friendship database, once the world has written what `done` waits for.
async fn friends_written(friends: &MemoryFriendStore, done: impl Fn(&FriendRows) -> bool) -> FriendRows {
    for _ in 0..250 {
        let rows = friends.snapshot();
        if done(&rows) {
            return rows;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("friendship database not written: {:?}", friends.snapshot());
}

/// Reads past what comes, and fails if it is a chat line.
async fn hears_nothing(client: &mut WorldClient) {
    while let Some(packet) = client.try_receive(Duration::from_millis(300)).await.unwrap() {
        assert_ne!(packet.opcode, Opcode::ServerChat as u16, "a line came through");
    }
}

#[tokio::test]
async fn players_befriend_ignore_and_meet_as_accounts() {
    let servers = Servers::start().await;
    let mut first = servers.world_client().await;
    first.create_character(&create(1, "Étoile Filante")).await.unwrap();
    let mut second = servers.world_client_for(OTHER_EMAIL).await;
    second.create_character(&create(1, "Gamma Ray")).await.unwrap();
    let entry = first.enter_world(1).await.unwrap();
    // Nobody yet, and available.
    assert!(find::<ServerFriendshipList>(&entry).friends.is_empty());
    let status: ServerFriendshipAccountPersonalStatus = find(&entry);
    assert_eq!((status.presence, status.block_stranger_requests), (presence::AVAILABLE, false));
    first.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    first.expect::<ServerPlayerEnteredWorld>().await.unwrap();
    second.enter_world(2).await.unwrap();
    second_arrival(&mut first).await;
    second.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    second.expect::<ServerPlayerEnteredWorld>().await.unwrap();
    let (me, them) = (Identity { realm_id: 1, id: 1 }, Identity { realm_id: 1, id: 2 });

    // A friend invite by name, which the other player receives; again, nobody, or oneself: refused.
    let add = |name: &str, friendship_type, note: &str| ClientFriendshipAddByName {
        name: name.into(),
        realm_name: String::new(),
        friendship_type,
        note: note.into(),
    };
    first.send(&add("gamma ray", friendship_type::FRIEND, "Salut")).await.unwrap();
    let invites: ServerFriendshipInviteList = second.expect().await.unwrap();
    let invite = &invites.invites[0];
    assert_eq!(
        (invite.invite_id, invite.identity, invite.name.as_str(), invite.note.as_str(), invite.seen, invite.level),
        (1, me, "Étoile Filante", "Salut", 0, 1)
    );
    assert!((6.99..=7.0).contains(&invite.expiry_in_days), "a week: {}", invite.expiry_in_days);
    for (name, result) in [
        ("Gamma Ray", friendship_result::PLAYER_QUEUED_REQUESTS),
        ("Personne", friendship_result::PLAYER_NOT_FOUND),
        ("ÉTOILE FILANTE", friendship_result::CANNOT_INVITE_SELF),
    ] {
        first.send(&add(name, friendship_type::FRIEND, "")).await.unwrap();
        assert_eq!(first.expect::<ServerFriendshipResult>().await.unwrap().result, result, "{name}");
    }

    // Seen, then accepted both ways: each has the other as a friend.
    second.send(&ClientFriendshipInviteMarkSeen { invite_ids: vec![1] }).await.unwrap();
    assert_eq!(second.expect::<ServerFriendshipInviteList>().await.unwrap().invites[0].seen, 1);
    let response = ClientFriendshipInviteResponse { invite_id: 1, response: friendship_response::MUTUAL };
    second.send(&response).await.unwrap();
    let added = first.expect::<ServerFriendshipAdd>().await.unwrap().friend;
    assert_eq!((added.friendship_id, added.identity, added.friendship_type), (1, them, friendship_type::FRIEND));
    let added = second.expect::<ServerFriendshipAdd>().await.unwrap().friend;
    assert_eq!((added.friendship_id, added.identity), (2, me));
    assert_eq!(second.expect::<ServerFriendshipInviteRemove>().await.unwrap().invite_id, 1);

    // A note, one too long; a rival too, then not any more; where the friend is.
    first.send(&ClientFriendshipSetNoteByIdentity { identity: them, note: "Mon pote".into() }).await.unwrap();
    let note: ServerFriendshipSetNote = first.expect().await.unwrap();
    assert_eq!((note.friendship_id, note.note.as_str()), (1, "Mon pote"));
    first.send(&ClientFriendshipSetNoteByIdentity { identity: them, note: "x".repeat(33) }).await.unwrap();
    assert_eq!(first.expect::<ServerFriendshipResult>().await.unwrap().result, friendship_result::INVALID_NOTE);
    first.send(&add("Gamma Ray", friendship_type::RIVAL, "")).await.unwrap();
    let rival: ServerFriendshipTypeUpdate = first.expect().await.unwrap();
    assert_eq!((rival.friendship_id, rival.friendship_type), (1, friendship_type::FRIEND_AND_RIVAL));
    let remove = |identity, friendship_type| ClientFriendshipRemoveByIdentity { identity, friendship_type };
    first.send(&remove(them, friendship_type::RIVAL)).await.unwrap();
    assert_eq!(first.expect::<ServerFriendshipTypeUpdate>().await.unwrap().friendship_type, friendship_type::FRIEND);
    first.send(&ClientFriendshipGetLocations { friends: vec![them], account_friend_ids: vec![] }).await.unwrap();
    let locations: ServerFriendshipLocationUpdate = first.expect().await.unwrap();
    assert_eq!(locations.locations.0.iter().map(|&(id, _)| id).collect::<Vec<_>>(), [1]);

    // Ignored (StarCore): the ignored player's whispers fail and its lines do not come through.
    second.send(&add("Étoile Filante", friendship_type::IGNORE, "")).await.unwrap();
    let ignored: ServerFriendshipTypeUpdate = second.expect().await.unwrap();
    assert_eq!((ignored.friendship_id, ignored.friendship_type), (2, friendship_type::IGNORE));
    let whisper = |chat_message_id| ClientChatWhisper {
        to_name: "Gamma Ray".into(),
        message: "Tu m'entends ?".into(),
        chat_message_id,
        ..Default::default()
    };
    first.send(&whisper(1)).await.unwrap();
    first.expect::<ServerChatWhisperFail>().await.unwrap();
    first.send(&say("Ohé !", 2)).await.unwrap();
    first.expect::<ServerChatAccept>().await.unwrap();
    first.send(&chat(Channel { channel_type: channel::TRADE, chat_id: 0 }, "À vendre", 3)).await.unwrap();
    first.expect::<ServerChatAccept>().await.unwrap();
    hears_nothing(&mut second).await;
    second.send(&remove(me, friendship_type::IGNORE)).await.unwrap();
    assert_eq!(second.expect::<ServerFriendshipRemove>().await.unwrap().friendship_id, 2);
    first.send(&whisper(4)).await.unwrap();
    first.expect::<ServerChatAccept>().await.unwrap();
    assert_eq!(second.expect::<ServerChat>().await.unwrap().text, "Tu m'entends ?");

    // Account friends, by email: refused while the other account blocks requests.
    let by_email = ClientFriendshipAccountAddByEmail { email: OTHER_EMAIL.to_uppercase(), note: "Compte".into() };
    second.send(&ClientFriendshipBlock { block_friend_requests: true }).await.unwrap();
    first.send(&by_email).await.unwrap();
    let refused = first.expect::<ServerFriendshipResult>().await.unwrap().result;
    assert_eq!(refused, friendship_result::BLOCKED_FOR_STRANGERS);
    second.send(&ClientFriendshipBlock { block_friend_requests: false }).await.unwrap();
    first.send(&by_email).await.unwrap();
    let invites: ServerFriendshipAccountInviteList = second.expect().await.unwrap();
    let invite = &invites.invites[0];
    assert_eq!(
        (invites.account_id, invite.account_friend_invite_id, invite.display_name.as_str(), invite.note.as_str()),
        (servers.other_account_id, 1, EMAIL, "Compte")
    );
    let accept = ClientFriendshipAccountInviteResponse { account_friend_invite_id: 1, accept: true };
    second.send(&accept).await.unwrap();
    let friends: ServerFriendshipAccountList = first.expect().await.unwrap();
    let AccountFriend { account_id, account_friend_id, display_name, presence, characters, .. } = &friends.friends[0];
    assert_eq!(
        (*account_id, *account_friend_id, display_name.as_str(), *presence),
        (servers.other_account_id, 1, OTHER_EMAIL, presence::AVAILABLE)
    );
    assert_eq!(characters.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Gamma Ray"]);
    let friends: ServerFriendshipAccountList = second.expect().await.unwrap();
    assert_eq!((friends.friends[0].account_id, friends.friends[0].account_friend_id), (servers.account_id, 2));
    assert_eq!(second.expect::<ServerFriendshipAccountInviteRemove>().await.unwrap().account_friend_invite_id, 1);

    // A nickname, which only one account may have; a presence; a public note; a private note.
    second.send(&ClientFriendshipAccountSetPublicDisplayName { display_name: "Gamma".into() }).await.unwrap();
    for client in [&mut second, &mut first] {
        let renamed: ServerFriendshipAccountDisplayNameUpdate = client.expect().await.unwrap();
        assert_eq!((renamed.account_id, renamed.display_name.as_str()), (servers.other_account_id, "Gamma"));
    }
    first.send(&ClientFriendshipAccountSetPublicDisplayName { display_name: "gamma".into() }).await.unwrap();
    assert_eq!(first.expect::<ServerFriendshipResult>().await.unwrap().result, friendship_result::NAME_UNAVAILABLE);
    second.send(&ClientFriendshipAccountPersonalPresenceChange { presence: presence::BUSY }).await.unwrap();
    for client in [&mut second, &mut first] {
        assert_eq!(client.expect::<ServerFriendshipAccountPresenceUpdate>().await.unwrap().presence, presence::BUSY);
    }
    second.send(&ClientFriendshipAccountSetPublicNote { public_note: "En raid".into() }).await.unwrap();
    assert_eq!(first.expect::<ServerFriendshipAccountPublicNote>().await.unwrap().public_note, "En raid");
    let private = ClientFriendshipAccountSetPrivateData {
        account_friend_id: 1,
        private_note: "Ami de guilde".into(),
        ..Default::default()
    };
    first.send(&private).await.unwrap();
    let note: ServerFriendshipAccountPrivateNote = first.expect().await.unwrap();
    assert_eq!((note.account_id, note.private_note.as_str()), (servers.other_account_id, "Ami de guilde"));

    // What the client asks about a character: in full for a friend, the basics otherwise; nobody: result 1.
    first.send(&ClientPlayerInfoRequest { request_type: request_type::FRIEND, identity: them }).await.unwrap();
    let info: ServerPlayerInfoFullResponse = first.expect().await.unwrap();
    assert_eq!(
        (info.base.result, info.base.name.as_str(), info.base.faction, info.level, info.is_last_logged_on_in_days_set),
        (0, "Gamma Ray", 167, 1, false)
    );
    let nobody = Identity { realm_id: 1, id: 99 };
    first.send(&ClientPlayerInfoRequest { request_type: request_type::DEFAULT, identity: nobody }).await.unwrap();
    assert_eq!(first.expect::<ServerPlayerInfoBasicResponse>().await.unwrap().base.result, 1);

    // The second player leaves: its friend sees it go, as a character and as an account.
    drop(second);
    let packets = first.receive_until(Opcode::ServerFriendshipAccountUpdate).await.unwrap();
    assert_eq!(find::<ServerFriendshipLastOnlineUpdate>(&packets).identity, them);
    assert_eq!(find::<ServerFriendshipAccountLastOnlineUpdate>(&packets).account_id, servers.other_account_id);
    let gone: ServerFriendshipAccountUpdate = find(&packets);
    assert_eq!((gone.presence, gone.characters.len()), (presence::INVISIBLE, 0));

    // The friendship database has it all; the second player comes back to its account friend and settings.
    let rows = friends_written(&servers.friends, |rows| {
        rows.accounts.iter().any(|a| a.account_id == servers.other_account_id && a.last_online.is_some())
    })
    .await;
    let friendships: Vec<(u64, u64, Option<&str>, i32)> = rows
        .friendships
        .iter()
        .map(|f| (f.inviter.character_id, f.friend.character_id, f.note.as_deref(), f.friendship_type))
        .collect();
    assert_eq!(friendships, [(1, 2, Some("Mon pote"), 0)]);
    assert!(rows.invites.is_empty() && rows.account_invites.is_empty());
    assert_eq!(rows.account_friendships.len(), 2);
    let other = rows.accounts.iter().find(|a| a.account_id == servers.other_account_id).unwrap();
    assert_eq!(
        (other.nickname.as_deref(), other.status.as_deref(), other.active_character),
        (Some("Gamma"), Some("En raid"), None)
    );
    let mut second = servers.world_client_for(OTHER_EMAIL).await;
    let entry = second.enter_world(2).await.unwrap();
    let status: ServerFriendshipAccountPersonalStatus = find(&entry);
    assert_eq!((status.nickname.as_str(), status.public_status.as_str()), ("Gamma", "En raid"));
    assert_eq!(find::<ServerFriendshipAccountList>(&entry).friends[0].account_id, servers.account_id);
    assert!(find::<ServerFriendshipList>(&entry).friends.is_empty());
}

/// The next message of a type that is wanted, past the others.
async fn wait_for<M: ServerMessageRead>(client: &mut WorldClient, wanted: impl Fn(&M) -> bool) -> M {
    loop {
        let packet = client.receive_until(M::OPCODE).await.unwrap().pop().unwrap();
        let message = packet.decode_server::<M>().unwrap();
        if wanted(&message) {
            return message;
        }
    }
}

async fn groups_written(groups: &MemoryGroupStore, done: impl Fn(&GroupRows) -> bool) -> GroupRows {
    for _ in 0..250 {
        let rows = groups.snapshot();
        if done(&rows) {
            return rows;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("group database not written: {:?}", groups.snapshot());
}

#[tokio::test]
async fn players_group_speak_share_a_kill_and_find_their_group_again() {
    let servers = Servers::start_with(creature_fight_game_data(1)).await;
    let start = [29.1, -853.8, -560.1];
    // A creature of no faction: it fights back but does not attack first.
    servers.world_entities.add_entity(creature_at([start[0] + 4.0, start[1], start[2]], 171));
    let mut first = servers.world_client().await;
    first.create_character(&create(1, "Étoile Filante")).await.unwrap();
    let mut second = servers.world_client_for(OTHER_EMAIL).await;
    second.create_character(&create(1, "Gamma Ray")).await.unwrap();
    let entry = first.enter_world(1).await.unwrap();
    let seen: Vec<u32> = entry
        .iter()
        .filter(|p| p.opcode == Opcode::ServerEntityCreate as u16)
        .map(|p| p.decode_server::<ServerEntityCreate>().unwrap().guid)
        .collect();
    let (player, creature) = (seen[0], seen[1]);
    first.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    first.expect::<ServerPlayerEnteredWorld>().await.unwrap();
    second.enter_world(2).await.unwrap();
    second_arrival(&mut first).await;
    second.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    second.expect::<ServerPlayerEnteredWorld>().await.unwrap();
    let (me, them) = (Identity { realm_id: 1, id: 1 }, Identity { realm_id: 1, id: 2 });
    let invite = |name: &str| ClientGroupInvite { name: name.into(), realm_name: String::new() };

    // An invite by name: the first player now leads a group of one, which the second joins.
    first.send(&invite("gamma ray")).await.unwrap();
    let packets = first.receive_until(Opcode::ServerGroupInviteResult).await.unwrap();
    let join: ServerGroupJoin = find(&packets);
    assert_eq!((join.group.group_id, join.group.leader, join.group.members.len()), (1, me, 1));
    let sent: ServerGroupInviteResult = find(&packets);
    assert_eq!((sent.name.as_str(), sent.result), ("Gamma Ray", invite_result::SENT));
    let invited: ServerGroupInviteReceived = wait_for(&mut second, |_| true).await;
    assert_eq!((invited.group_id, invited.members[0].name.as_str()), (1, "Étoile Filante"));
    second.send(&ClientGroupInviteResponse { group_id: 1, accept: true, unk1: 0 }).await.unwrap();
    let join: ServerGroupJoin = wait_for(&mut second, |_| true).await;
    assert_eq!((join.target, join.group.members.len()), (them, 2));
    let packets = first.receive_until(Opcode::ServerGroupInviteResult).await.unwrap();
    assert_eq!(find::<ServerGroupInviteResult>(&packets).result, invite_result::ACCEPTED);
    // The first player sees the second's entity join the group, before the answer.
    let association = packets
        .iter()
        .filter(|p| p.opcode == Opcode::ServerEntityGroupAssociation as u16)
        .map(|p| p.decode_server::<ServerEntityGroupAssociation>().unwrap())
        .find(|a| a.unit_id != player)
        .expect("the second player's association");
    assert_eq!(association.group_id, 1);

    // The party channel: the line shows over its speaker's head.
    first.send(&chat(Channel { channel_type: channel::PARTY, chat_id: 0 }, "En avant", 8)).await.unwrap();
    let heard: ServerChat = wait_for(&mut second, |c: &ServerChat| c.channel.channel_type == channel::PARTY).await;
    assert_eq!(
        (heard.unit_id, heard.from_name.as_str(), heard.text.as_str()),
        (u64::from(player), "Étoile Filante", "En avant")
    );

    // The first player kills the creature: the second, who sees it, gets experience too (StarCore).
    let cast = ClientCastSpell {
        client_spell_cast_unique_id: 1,
        bag_index: 0,
        target_unit_id: creature,
        button_pressed: true,
    };
    for id in 1..=3 {
        first.send(&ClientCastSpell { client_spell_cast_unique_id: id, ..cast }).await.unwrap();
        first.receive_until(Opcode::ServerSpellGo).await.unwrap();
    }
    let shared: ServerExperienceGained = wait_for(&mut second, |_| true).await;
    assert_eq!((shared.reason, shared.unit_target), (exp_reason::KILL_CREATURE, creature));
    assert!(shared.total_xp_gained > 0);

    // The second player is promoted, then leaves: a group of two is disbanded.
    first.send(&ClientGroupPromote { group_id: 1, target: them }).await.unwrap();
    let promoted: ServerGroupActionResult = wait_for(&mut first, |_| true).await;
    assert_eq!((promoted.target, promoted.result), (them, action_result::PROMOTE_SUCCESS));
    let promote: ServerGroupPromote = wait_for(&mut second, |_| true).await;
    assert_eq!((promote.new_leader, promote.leader_index), (them, 2));
    second.send(&ClientGroupLeave { group_id: 1, disband: false }).await.unwrap();
    let left: ServerGroupLeave = wait_for(&mut second, |_| true).await;
    assert_eq!(left.reason, remove_reason::DISBAND);
    let result: ServerGroupActionResult = wait_for(&mut second, |_| true).await;
    assert_eq!(result.result, action_result::LEAVE_SUCCESS);
    assert_eq!(wait_for::<ServerGroupLeave>(&mut first, |_| true).await.reason, remove_reason::DISBAND);
    groups_written(&servers.groups, |rows| rows.groups.is_empty()).await;

    // Together again; the second player leaves the game: disconnected, it finds its group again on its return.
    first.send(&invite("Gamma Ray")).await.unwrap();
    let invited: ServerGroupInviteReceived = wait_for(&mut second, |_| true).await;
    assert_eq!(invited.group_id, 2);
    second.send(&ClientGroupInviteResponse { group_id: 2, accept: true, unk1: 0 }).await.unwrap();
    wait_for(&mut first, |r: &ServerGroupInviteResult| r.result == invite_result::ACCEPTED).await;
    drop(second);
    let disconnected = group_member_flags::DISCONNECTED;
    let gone: ServerGroupMemberFlagsChanged =
        wait_for(&mut first, |f: &ServerGroupMemberFlagsChanged| f.flags & disconnected != 0).await;
    assert_eq!(gone.target, them);
    let rows = groups_written(&servers.groups, |rows| {
        rows.groups.iter().any(|g| g.members.iter().any(|m| m.flags & disconnected != 0))
    })
    .await;
    assert_eq!(rows.groups[0].leader.map(|l| l.character_id), Some(1));
    let mut second = servers.world_client_for(OTHER_EMAIL).await;
    second.enter_world(2).await.unwrap();
    let join: ServerGroupJoin = wait_for(&mut second, |_| true).await;
    assert_eq!((join.group.group_id, join.group.members.len()), (2, 2));
    let back: ServerGroupMemberFlagsChanged =
        wait_for(&mut first, |f: &ServerGroupMemberFlagsChanged| f.target == them).await;
    assert_eq!(back.flags & disconnected, 0);
}

async fn guilds_written(guilds: &MemoryGuildStore, done: impl Fn(&GuildRows) -> bool) -> GuildRows {
    for _ in 0..250 {
        let rows = guilds.snapshot();
        if done(&rows) {
            return rows;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("guilds not written: {:?}", guilds.snapshot());
}

/// Standard parts 1 (background), 2 (foreground) and 3 (scan lines); creating a guild costs 50 credits.
fn guild_game_data() -> GameData {
    let mut game = game_data();
    game.guild_standard_parts = HashMap::from([(1, (3, 1001)), (2, (4, 1002)), (3, (5, 1003))]);
    game.game_formulas.insert(764, GameFormula { dataint0: 50, ..Default::default() });
    game.currencies = HashMap::from([(1, CurrencyEntry::default())]);
    game
}

#[tokio::test]
async fn players_found_a_guild_speak_in_it_and_hand_it_over() {
    let servers = Servers::start_with(guild_game_data()).await;
    servers.store.add_account_role(servers.account_id, role::ADMINISTRATOR);
    let mut first = servers.world_client().await;
    first.create_character(&create(1, "Étoile Filante")).await.unwrap();
    let mut second = servers.world_client_for(OTHER_EMAIL).await;
    second.create_character(&create(1, "Gamma Ray")).await.unwrap();
    let entry = first.enter_world(1).await.unwrap();
    let player = find::<ServerEntityCreate>(&entry).guid;
    assert!(find::<ServerGuildInit>(&entry).list.guilds.is_empty());
    first.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    first.expect::<ServerPlayerEnteredWorld>().await.unwrap();
    second.enter_world(2).await.unwrap();
    second_arrival(&mut first).await;
    second.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    second.expect::<ServerPlayerEnteredWorld>().await.unwrap();
    let part = |part_id| StandardPart { part_id, dye_color_ramp_ids: [0; 3] };
    let register = ClientGuildRegister {
        guild_type: guild_type::GUILD,
        name: "Les Étoiles".into(),
        master_title: "Chef".into(),
        council_title: "Conseil".into(),
        member_title: "Membre".into(),
        standard: GuildStandard { background: part(1), foreground: part(2), scan_lines: part(3) },
        ..Default::default()
    };
    let guild = Identity { realm_id: 1, id: 1 };
    let op = |operation, text: &str| ClientGuildOperation { guild, text: text.into(), operation, ..Default::default() };

    // A guild costs credits (StarCore charges them).
    first.send(&register).await.unwrap();
    let refused: ServerGuildResult = wait_for(&mut first, |_| true).await;
    assert_eq!(refused.result, guild_result::NOT_ENOUGH_CREDITS);
    first.send(&say("!currency character add 1 80", 1)).await.unwrap();
    first.receive_until(Opcode::ServerCombatReward).await.unwrap();
    first.send(&register).await.unwrap();
    let paid: ServerCombatReward = wait_for(&mut first, |_| true).await;
    assert_eq!(paid.new_value, 30);
    let created: ServerGuildResult = wait_for(&mut first, |_| true).await;
    assert_eq!((created.result, created.target_name.as_str()), (guild_result::YOU_CREATED, "Les Étoiles"));
    let join: ServerGuildJoin = wait_for(&mut first, |_| true).await;
    assert_eq!((join.guild.name.as_str(), join.member.rank, join.show_nameplate), ("Les Étoiles", 0, true));
    // Those who see the founder see its holomark and the guild under its name.
    let looks: ServerEntityVisualUpdate =
        wait_for(&mut second, |v: &ServerEntityVisualUpdate| v.unit_id == player).await;
    let mut holomark: Vec<(u8, u16)> =
        looks.item_visuals.iter().filter(|v| v.slot >= 52).map(|v| (v.slot, v.display_id)).collect();
    holomark.sort_unstable();
    assert_eq!(holomark, [(52, 1003), (54, 1001), (55, 1002), (56, 5411), (61, 5580), (62, 5581), (63, 5582)]);
    let nameplate: ServerUnitGuildNameplateChanged = wait_for(&mut second, |_| true).await;
    assert_eq!((nameplate.unit_id, nameplate.guild_name.as_str()), (player, "Les Étoiles"));

    // An invite by name, accepted.
    first.send(&op(operation::MEMBER_INVITE, "gamma ray")).await.unwrap();
    let sent: ServerGuildResult = wait_for(&mut first, |_| true).await;
    assert_eq!((sent.result, sent.target_name.as_str()), (guild_result::INVITE_SENT, "Gamma Ray"));
    let invite: ServerGuildInvite = wait_for(&mut second, |_| true).await;
    assert_eq!((invite.inviter_name.as_str(), invite.guild_name.as_str()), ("Étoile Filante", "Les Étoiles"));
    second.send(&ClientGuildInviteResponse { accepted: true }).await.unwrap();
    let join: ServerGuildJoin = wait_for(&mut second, |_| true).await;
    assert_eq!((join.member.rank, join.guild.member_count), (9, 2));
    let accepted = wait_for(&mut first, |r: &ServerGuildResult| r.result == guild_result::INVITE_ACCEPTED).await;
    assert_eq!(accepted.target_name, "Gamma Ray");

    // The guild channel.
    second.send(&chat(Channel { channel_type: channel::GUILD, chat_id: 0 }, "Merci !", 2)).await.unwrap();
    let heard: ServerChat = wait_for(&mut first, |c: &ServerChat| c.channel.channel_type == channel::GUILD).await;
    assert_eq!((heard.from_name.as_str(), heard.text.as_str()), ("Gamma Ray", "Merci !"));

    // The founder hands the guild over (StarCore), then leaves it: its name no longer shows the guild.
    first.send(&op(operation::MAKE_LEADER, "Gamma Ray")).await.unwrap();
    let promoted =
        wait_for(&mut second, |r: &ServerGuildResult| r.result == guild_result::PROMOTED_TO_GUILD_MASTER).await;
    assert_eq!(promoted.target_name, "Gamma Ray");
    first.send(&op(operation::MEMBER_QUIT, "")).await.unwrap();
    let quit = wait_for(&mut first, |r: &ServerGuildResult| r.result == guild_result::YOU_QUIT).await;
    assert_eq!(quit.guild, guild);
    wait_for::<ServerGuildRemove>(&mut first, |_| true).await;
    let quit = wait_for(&mut second, |r: &ServerGuildResult| r.result == guild_result::MEMBER_QUIT).await;
    assert_eq!(quit.target_name, "Étoile Filante");
    let nameplate = wait_for(&mut second, |n: &ServerUnitGuildNameplateChanged| n.unit_id == player).await;
    assert_eq!((nameplate.guild_name.as_str(), nameplate.guild_type), ("", 0));
    let rows = guilds_written(&servers.guilds, |rows| {
        rows.guilds.first().is_some_and(|g| g.leader_id == Some(2) && g.members.len() == 1)
    })
    .await;
    assert_eq!((rows.guilds[0].name.as_str(), rows.guilds[0].members[0].rank), ("Les Étoiles", 0));

    // The new leader leaves the game and comes back: its guild is there, its entity shows it.
    drop(second);
    wait_for(&mut first, |d: &ServerEntityDestroy| d.guid != player).await;
    let mut second = servers.world_client_for(OTHER_EMAIL).await;
    let entry = second.enter_world(2).await.unwrap();
    let init: ServerGuildInit = find(&entry);
    assert_eq!(init.list.guilds.len(), 1);
    assert_eq!((init.list.guilds[0].0.name.as_str(), init.list.guilds[0].1.rank), ("Les Étoiles", 0));
    let inits = opcodes(&entry).into_iter().filter(|&o| o == Opcode::ServerGuildInit).count();
    assert_eq!(inits, 1, "nothing takes the guilds back");
    let EntityModel::Player(model) = find::<ServerEntityCreate>(&entry).model else { panic!("a player") };
    assert_eq!(
        (model.guild_name.as_str(), model.guild_type, model.guild_ids),
        ("Les Étoiles", guild_type::GUILD, vec![1])
    );
    drop(first);
    assert_eq!(saved(&servers.characters, 1).await.currencies, [(1, 30)]);
}

/// A letter costs 50 credits, or 1000 with items delivered at once; a mailbox is used from 20 metres away.
fn mail_game_data() -> GameData {
    let mut game = game_data();
    game.currencies = HashMap::from([(1, CurrencyEntry::default())]);
    game.game_formulas.insert(237, GameFormula { datafloat0: 20.0, ..Default::default() });
    game.game_formulas.insert(860, GameFormula { dataint0: 50, ..Default::default() });
    game.game_formulas.insert(861, GameFormula { dataint0: 1000, datafloat01: 0.0625, ..Default::default() });
    game
}

fn mailbox(id: u32, x: f32) -> WorldEntity {
    WorldEntity {
        id,
        entity_type: entity_type::MAIL_BOX,
        creature: 900,
        world: 3460,
        position: [29.1 + x, -853.8, -560.1],
        ..Default::default()
    }
}

/// The two players of the mail tests, with the mailbox both see. `letters` are sent just before the second enters.
async fn correspondents(servers: &Servers, letters: impl FnOnce()) -> (WorldClient, WorldClient, u32) {
    let mut first = servers.world_client().await;
    first.create_character(&create(1, "Étoile Filante")).await.unwrap();
    let mut second = servers.world_client_for(OTHER_EMAIL).await;
    second.create_character(&create(1, "Gamma Ray")).await.unwrap();
    let entry = first.enter_world(1).await.unwrap();
    let unit = entry
        .iter()
        .filter(|p| p.opcode == Opcode::ServerEntityCreate as u16)
        .map(|p| p.decode_server::<ServerEntityCreate>().unwrap())
        .find(|e| matches!(e.model, EntityModel::Object { entity_type: entity_type::MAIL_BOX, .. }))
        .map_or(0, |e| e.guid);
    first.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    first.expect::<ServerPlayerEnteredWorld>().await.unwrap();
    letters();
    second.enter_world(2).await.unwrap();
    second_arrival(&mut first).await;
    second.send(&ClientEnteredWorld { world_zone_id: 0 }).await.unwrap();
    second.expect::<ServerPlayerEnteredWorld>().await.unwrap();
    (first, second, unit)
}

async fn mail_result(client: &mut WorldClient) -> (u32, u64, u8) {
    let result: ServerMailResult = wait_for(client, |_| true).await;
    (result.action, result.mail_id, result.result)
}

/// The letter that just came, last of the list.
async fn new_letter(client: &mut WorldClient) -> MailEntry {
    let mut available: ServerMailAvailable = wait_for(client, |_| true).await;
    assert!(available.new_mail);
    available.mails.pop().expect("a letter")
}

#[tokio::test]
async fn players_send_take_pay_return_and_delete_letters() {
    let servers = Servers::start_with(mail_game_data()).await;
    servers.store.add_account_role(servers.account_id, role::ADMINISTRATOR);
    servers.world_entities.add_entity(mailbox(10, 5.0));
    let (mut first, mut second, unit) = correspondents(&servers, || ()).await;
    assert_ne!(unit, 0, "the mailbox");

    // 5000 credits, a stack of 20 potions and one of 5.
    first.send(&say("!currency character add 1 5000", 1)).await.unwrap();
    first.receive_until(Opcode::ServerCombatReward).await.unwrap();
    first.send(&say("!item add 200 25", 2)).await.unwrap();
    let full: ServerItemAdd = wait_for(&mut first, |_| true).await;
    let five: ServerItemAdd = wait_for(&mut first, |_| true).await;
    let (full, five) = (full.item.item.guid, five.item.item.guid);

    let letter = |name: &str| ClientMailSend {
        name: name.into(),
        realm: "StarCore".into(),
        subject: "Bonjour".into(),
        message: "Des potions".into(),
        mailbox_unit_id: unit,
        delivery_speed: delivery_speed::INSTANT,
        ..Default::default()
    };
    let with = |items: &[u64]| {
        let mut slots = [0; 10];
        slots[..items.len()].copy_from_slice(items);
        ClientMailSend { items: slots, ..letter("gamma ray") }
    };
    for (request, error) in [
        (letter("Nobody"), mail_error::CANNOT_FIND_PLAYER),
        (letter("étoile filante"), mail_error::CANNOT_MAIL_SELF),
        (ClientMailSend { subject: "x".repeat(201), ..letter("gamma ray") }, mail_error::INVALID_TEXT),
        (
            ClientMailSend { cash_on_delivery: 5, credits_sent: 5, ..with(&[full]) },
            mail_error::CANNOT_HAVE_COD_AND_GIFT,
        ),
        (ClientMailSend { cash_on_delivery: 5, ..letter("gamma ray") }, mail_error::FAILED_TO_CREATE),
        (ClientMailSend { mailbox_unit_id: 0, ..with(&[full]) }, mail_error::MAIL_BOX_OUT_OF_RANGE),
        (with(&[full, full]), mail_error::INVALID_INVENTORY_SLOT),
        (with(&[987_654]), mail_error::INVALID_INVENTORY_SLOT),
        (ClientMailSend { delivery_speed: 3, ..with(&[full]) }, mail_error::INVALID_DELIVERY_SPEED),
        // 1000 more than the credits sent.
        (ClientMailSend { credits_sent: 4001, ..with(&[full]) }, mail_error::INSUFFICIENT_FUNDS),
    ] {
        first.send(&request).await.unwrap();
        assert_eq!(mail_result(&mut first).await, (action::SEND, 0, error), "{request:?}");
    }
    // The gift leaves at once, and arrives at once.
    let gift = ClientMailSend { credits_sent: 300, ..with(&[full]) };
    first.send(&gift).await.unwrap();
    assert_eq!(first.expect::<ServerItemDelete>().await.unwrap().item_guid, full);
    let left = [first.expect::<ServerCombatReward>().await.unwrap(), first.expect().await.unwrap()];
    assert_eq!(left.map(|c| c.new_value), [4000, 3700], "the cost, then the credits");
    assert_eq!(mail_result(&mut first).await, (action::SEND, 0, mail_error::OK));
    let received = new_letter(&mut second).await;
    assert_eq!((received.mail_id, received.sender), (1, Identity { realm_id: 1, id: 1 }));
    assert_eq!((received.subject.as_str(), received.message.as_str()), ("Bonjour", "Des potions"));
    assert_eq!((received.currency_amount, received.cash_on_delivery, received.flags), (300, 0, 0));
    assert!(received.expiry_days > 29.9);
    let items = |letter: &MailEntry| letter.attachments.iter().map(|a| (a.item2_id, a.stack_count)).collect::<Vec<_>>();
    assert_eq!(items(&received), [(200, 20)]);
    // Both are saved already: the items and credits are in one place only, whatever happens to the server.
    let save = servers.characters.logout_save(1).unwrap();
    assert_eq!(save.currencies, [(1, 3700)]);
    assert!(servers.characters.is_online(1));

    // Read, then emptied; a letter with something in it cannot be deleted.
    second.send(&ClientMailOpen { mail_ids: vec![1] }).await.unwrap();
    second.send(&ClientMailDelete { mail_ids: vec![1, 9] }).await.unwrap();
    assert_eq!(mail_result(&mut second).await, (action::DELETE, 1, mail_error::CANNOT_DELETE));
    assert_eq!(mail_result(&mut second).await, (action::DELETE, 9, mail_error::DOES_NOT_EXIST));
    assert_eq!(u32::from(servers.characters.all_letters()[0].flags), mail_flags::IS_READ);
    let take = ClientMailTakeAttachment { mail_id: 1, index: 0, mailbox_unit_id: unit };
    second.send(&ClientMailTakeAttachment { mailbox_unit_id: 0, ..take }).await.unwrap();
    let refused: ServerMailTakeAttachment = second.expect().await.unwrap();
    assert_eq!(refused.result, mail_error::MAIL_BOX_OUT_OF_RANGE);
    second.send(&take).await.unwrap();
    let added: ServerItemAdd = second.expect().await.unwrap();
    assert_eq!((added.item.item.guid, added.item.item.stack_count), (full, 20), "the same item");
    let taken: ServerMailTakeAttachment = second.expect().await.unwrap();
    assert_eq!((taken.mail_id, taken.index, taken.result), (1, 0, mail_error::OK));
    second.send(&take).await.unwrap();
    assert_eq!(second.expect::<ServerMailTakeAttachment>().await.unwrap().result, mail_error::NO_ATTACHMENT);
    let cash = ClientMailTakeCash { mail_id: 1, mailbox_unit_id: unit };
    second.send(&cash).await.unwrap();
    assert_eq!(second.expect::<ServerCombatReward>().await.unwrap().new_value, 300);
    assert_eq!(mail_result(&mut second).await, (action::TAKE_CASH, 1, mail_error::OK));
    second.send(&cash).await.unwrap();
    assert_eq!(mail_result(&mut second).await, (action::TAKE_CASH, 1, mail_error::NO_ATTACHMENT));
    second.send(&ClientMailReturn { mail_id: 1 }).await.unwrap();
    assert_eq!(mail_result(&mut second).await, (action::SEND, 1, mail_error::CANNOT_RETURN), "something was taken");
    second.send(&ClientMailDelete { mail_ids: vec![1] }).await.unwrap();
    assert_eq!(second.expect::<ServerMailUnavailable>().await.unwrap().mail_id, 1);
    assert_eq!(mail_result(&mut second).await, (action::DELETE, 1, mail_error::OK));
    assert!(servers.characters.all_letters().is_empty());

    // Five potions for 200 credits: nothing is taken before they are paid.
    first.send(&ClientMailSend { cash_on_delivery: 200, ..with(&[five]) }).await.unwrap();
    assert_eq!(mail_result(&mut first).await, (action::SEND, 0, mail_error::OK));
    let sale = new_letter(&mut second).await;
    assert_eq!((sale.mail_id, sale.currency_amount, sale.cash_on_delivery), (2, 0, 200));
    let take = ClientMailTakeAttachment { mail_id: 2, index: 0, mailbox_unit_id: unit };
    second.send(&take).await.unwrap();
    assert_eq!(second.expect::<ServerMailTakeAttachment>().await.unwrap().result, mail_error::INSUFFICIENT_FUNDS);
    second.send(&ClientMailTakeCash { mail_id: 2, mailbox_unit_id: unit }).await.unwrap();
    assert_eq!(mail_result(&mut second).await, (action::TAKE_CASH, 2, mail_error::NO_ATTACHMENT));
    let pay = ClientMailPayCod { mail_id: 2, mailbox_unit_id: unit };
    second.send(&pay).await.unwrap();
    assert_eq!(second.expect::<ServerCombatReward>().await.unwrap().new_value, 100);
    assert_eq!(mail_result(&mut second).await, (action::PAY_COD, 2, mail_error::OK));
    second.send(&pay).await.unwrap();
    assert_eq!(mail_result(&mut second).await, (action::PAY_COD, 2, mail_error::BUSY), "once");
    let payment = new_letter(&mut first).await;
    assert_eq!((payment.mail_id, payment.subject.as_str()), (3, "Cash from: Bonjour"));
    assert_eq!((payment.currency_amount, payment.sender.id), (200, 2));
    first.send(&ClientMailReturn { mail_id: 3 }).await.unwrap();
    assert_eq!(mail_result(&mut first).await, (action::SEND, 3, mail_error::CANNOT_RETURN));

    // A letter sent back, then everything taken at once.
    second.send(&ClientMailSend { credits_sent: 10, ..letter("Étoile Filante") }).await.unwrap();
    assert_eq!(mail_result(&mut second).await, (action::SEND, 0, mail_error::OK));
    assert_eq!(new_letter(&mut first).await.mail_id, 4);
    first.send(&ClientMailReturn { mail_id: 4 }).await.unwrap();
    assert_eq!(first.expect::<ServerMailUnavailable>().await.unwrap().mail_id, 4);
    assert_eq!(mail_result(&mut first).await, (action::SEND, 4, mail_error::OK));
    let back = new_letter(&mut second).await;
    assert_eq!((back.mail_id, back.subject.as_str(), back.currency_amount), (4, "Returned: Bonjour", 10));
    second.send(&ClientMailTakeAllFromSelection { mail_ids: vec![4, 2, 8, 2], mailbox_unit_id: unit }).await.unwrap();
    // It paid 200 of its 300 credits, then 60 for its own letter.
    assert_eq!(second.expect::<ServerCombatReward>().await.unwrap().new_value, 50);
    assert_eq!(mail_result(&mut second).await, (action::TAKE_CASH, 4, mail_error::OK));
    assert_eq!(second.expect::<ServerItemAdd>().await.unwrap().item.item.guid, five);
    let taken: ServerMailTakeAttachment = second.expect().await.unwrap();
    assert_eq!((taken.mail_id, taken.result), (2, mail_error::OK));

    // The database refuses a letter, then what is taken from another: nothing changes hands.
    first.send(&ClientMailTakeCash { mail_id: 3, mailbox_unit_id: unit }).await.unwrap();
    assert_eq!(first.expect::<ServerCombatReward>().await.unwrap().new_value, 2900);
    assert_eq!(mail_result(&mut first).await, (action::TAKE_CASH, 3, mail_error::OK));
    first.send(&ClientMailSend { credits_sent: 100, ..letter("gamma ray") }).await.unwrap();
    assert_eq!(mail_result(&mut first).await, (action::SEND, 0, mail_error::OK));
    assert_eq!(new_letter(&mut second).await.mail_id, 5);
    servers.characters.set_mail_fails(true);
    second.send(&ClientMailTakeCash { mail_id: 5, mailbox_unit_id: unit }).await.unwrap();
    assert_eq!(second.expect::<ServerMailResult>().await.unwrap().result, mail_error::BUSY);
    second.send(&ClientMailSend { items: with(&[full]).items, ..letter("Étoile Filante") }).await.unwrap();
    assert_eq!(second.expect::<ServerMailResult>().await.unwrap().result, mail_error::INSUFFICIENT_FUNDS);
    second.send(&letter("Étoile Filante")).await.unwrap();
    assert_eq!(second.expect::<ServerMailResult>().await.unwrap().result, mail_error::FAILED_TO_CREATE);
    second.send(&ClientMailReturn { mail_id: 5 }).await.unwrap();
    assert_eq!(second.expect::<ServerMailResult>().await.unwrap().result, mail_error::BUSY);
    servers.characters.set_mail_fails(false);

    // Saved with everything in its place.
    drop(second);
    drop(first);
    for id in [1, 2] {
        for _ in 0..250 {
            if !servers.characters.is_online(id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    assert_eq!(servers.characters.logout_save(2).unwrap().currencies, [(1, 50)]);
    // 2900, less a letter of 100 credits.
    assert_eq!(servers.characters.logout_save(1).unwrap().currencies, [(1, 2750)]);
    let mut second = servers.world_client_for(OTHER_EMAIL).await;
    let entry = second.enter_world(2).await.unwrap();
    let bag: Vec<(u64, u32)> = find::<ServerPlayerCreate>(&entry)
        .inventory
        .iter()
        .filter(|i| i.item.location.location == 1)
        .map(|i| (i.item.guid, i.item.stack_count))
        .collect();
    assert_eq!(bag, [(full, 20), (five, 5)]);
    let letters: Vec<(u64, u64)> =
        find::<ServerMailAvailable>(&entry).mails.iter().map(|m| (m.mail_id, m.currency_amount)).collect();
    assert_eq!(letters, [(2, 0), (4, 0), (5, 100)]);
}

#[tokio::test]
async fn letters_arrive_return_and_come_from_commands() {
    let servers = Servers::start_with(mail_game_data()).await;
    servers.store.add_account_role(servers.account_id, role::ADMINISTRATOR);
    let sent = |id, ago: chrono::Duration| Letter {
        id,
        recipient_id: 2,
        sender_id: 1,
        subject: format!("Lettre {id}"),
        currency_type: 1,
        currency_amount: 25,
        create_time: chrono::Local::now().naive_local() - ago,
        ..Default::default()
    };
    // One arrives in three seconds, after an hour; the thirty days of another are over then.
    let soon = chrono::Duration::seconds(3);
    let (mut first, mut second, _) = correspondents(&servers, || {
        let hour = chrono::Duration::hours(1);
        servers.characters.add_letter(Letter { delivery_speed: delivery_speed::HOUR, ..sent(101, hour - soon) });
        servers.characters.add_letter(sent(102, chrono::Duration::days(30) - soon));
    })
    .await;
    let news: ServerMailAvailable = wait_for(&mut second, |_| true).await;
    assert_eq!(news.mails.iter().map(|m| m.mail_id).collect::<Vec<_>>(), [101, 102]);
    assert_eq!(wait_for::<ServerMailUnavailable>(&mut second, |_| true).await.mail_id, 102);
    let back = new_letter(&mut first).await;
    assert_eq!((back.mail_id, back.subject.as_str(), back.currency_amount), (102, "Returned: Lettre 102", 25));

    // `!send items`, to a character in the game.
    first.send(&say("!send items \"gamma ray\" Cadeau \"Pour toi\" 200:25 100", 1)).await.unwrap();
    let answer: ServerChat = wait_for(&mut first, |_| true).await;
    assert_eq!(answer.text, "Letter sent to Gamma Ray.");
    let gift: ServerMailAvailable = wait_for(&mut second, |_| true).await;
    let gift = gift.mails.iter().find(|m| m.subject == "Cadeau").expect("the gift");
    assert_eq!((gift.sender_type, gift.message.as_str()), (sender_type::GM, "Pour toi"));
    let items: Vec<_> = gift.attachments.iter().map(|a| (a.item2_id, a.stack_count)).collect();
    assert_eq!(items, [(200, 20), (200, 5), (100, 1)]);
    // Without a mailbox around, nothing is taken.
    let take = ClientMailTakeAttachment { mail_id: gift.mail_id, index: 0, mailbox_unit_id: 1 };
    second.send(&take).await.unwrap();
    let refused: ServerMailTakeAttachment = wait_for(&mut second, |_| true).await;
    assert_eq!(refused.result, mail_error::MAIL_BOX_OUT_OF_RANGE);
    first.send(&say("!send money nobody a b 5", 2)).await.unwrap();
    let answer: ServerChat = wait_for(&mut first, |_| true).await;
    assert_eq!(answer.text, "No character has this name.");
}
