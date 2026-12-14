//! Friends, rivals, ignored characters and account friends: NexusForever's friendship server
//! (`NexusForever.Server.Friendship`) and the world server's handlers around it, in one place.
//!
//! Everything lives in memory, loaded at startup from the friendship database (`nexus_forever_friendship`) and written
//! back behind the world, in order, like the chat channels ([`crate::social`]). Without a friendship database, the
//! friendships last until the server stops.
//!
//! Like NexusForever, a character becomes known to the friendship database when it enters the game, or when someone
//! names it while its account is known: a character of an account that never entered the game since cannot be
//! befriended.
//!
//! Deliberate differences from NexusForever:
//! - an ignored character's whispers fail as if it were absent, and its lines in shared channels and local chat do not
//!   reach the one ignoring it (NexusForever leaves ignoring to the client);
//! - "block friend requests" (`ClientFriendshipBlock`) refuses account friend requests, kept in the database's
//!   `blockAccountFriendRequests`; "ignore stranger invites" is kept in memory until the server stops and sent back at
//!   login (NexusForever reads both and does nothing);
//! - removing and setting a note by name work (NexusForever has no handler for them);
//! - expired invites are dropped when their recipient enters the game or answers them (NexusForever keeps them);
//! - the queue of 10 invites limits friend invites only, not ignoring nor rivals, and does not stop the recipient of
//!   10 invites from accepting one (NexusForever checks it in both cases);
//! - a friendship note that is too long gets "invalid note" (NexusForever answers "invalid display name");
//! - the friendship database's character row is refreshed when the character enters the game, and its zone written
//!   when it leaves (NexusForever writes the zone at each change and never refreshes the rest).

use crate::names::NameFilter;
use crate::player::packet;
use crate::players::{Mail, Outbox, shared};
use chrono::{NaiveDateTime, TimeDelta};
use starcore_database::{
    AccountFriendshipRow, AccountInviteRow, CharacterCard, FriendAccountRow, FriendCharacter, FriendCharacterRow,
    FriendInviteRow, FriendRows, FriendStore, FriendWrite, FriendshipRow,
};
use starcore_protocol::messages::friendship::{
    AccountCharacterZone, AccountFriend, AccountInvite, CharacterData, FriendData, FriendInvite, FriendLocations,
    IGNORE_STRANGERS, ServerFriendshipAccountCharacterLevelUpdate, ServerFriendshipAccountCharacterZoneChanged,
    ServerFriendshipAccountDisplayNameUpdate, ServerFriendshipAccountInviteList, ServerFriendshipAccountInviteRemove,
    ServerFriendshipAccountLastOnlineUpdate, ServerFriendshipAccountList, ServerFriendshipAccountPersonalStatus,
    ServerFriendshipAccountPresenceUpdate, ServerFriendshipAccountPrivateNote, ServerFriendshipAccountPublicNote,
    ServerFriendshipAccountRemoved, ServerFriendshipAccountUpdate, ServerFriendshipAdd,
    ServerFriendshipIgnoreStrangersState, ServerFriendshipInviteList, ServerFriendshipInviteRemove,
    ServerFriendshipLastOnlineUpdate, ServerFriendshipLevelUpdate, ServerFriendshipList,
    ServerFriendshipLocationUpdate, ServerFriendshipRemove, ServerFriendshipResult, ServerFriendshipSetNote,
    ServerFriendshipTypeUpdate, friendship_response, friendship_result as result, friendship_type as kind, presence,
};
use starcore_protocol::messages::info::{
    PlayerInfoBase, ServerPlayerInfoBasicResponse, ServerPlayerInfoFullResponse, request_type,
};
use starcore_protocol::messages::world::Identity;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use tokio::sync::{mpsc, oneshot};

/// NexusForever's `LimitOptions` defaults.
const MAX_FRIENDS: usize = 100;
const MAX_RIVALS: usize = 100;
const MAX_IGNORED: usize = 100;
const MAX_ACCOUNT_FRIENDS: usize = 100;
const MAX_FRIEND_REQUESTS: usize = 10;
const MAX_ACCOUNT_FRIEND_REQUESTS: usize = 10;
/// NexusForever's `InviteOptions` defaults: a week.
const INVITE_LIFETIME_MINUTES: i64 = 10_080;

/// `UserText.FriendshipNote`: at most 32 characters.
const NOTE_MAX: usize = 32;
/// `UserText.FriendshipInviteNote`: at most 128.
const INVITE_NOTE_MAX: usize = 128;
/// `UserText.FriendshipAccountName`: 2 to 32, no space.
const NICKNAME_MIN: usize = 2;
const NICKNAME_MAX: usize = 32;
/// `UserText.FriendshipAccountPrivateNote`: at most 64.
const PRIVATE_NOTE_MAX: usize = 64;
/// `UserText.FriendshipAccountPublicNote`: at most 128.
const PUBLIC_NOTE_MAX: usize = 128;

/// Who ignores whom, by character id: shared with [`crate::social`] and the local chat, which leave the ignored
/// characters' lines out.
#[derive(Debug, Default)]
pub struct Ignores(RwLock<HashMap<u64, HashSet<u64>>>);

impl Ignores {
    /// Whether `character_id` ignores `other`.
    pub fn ignores(&self, character_id: u64, other: u64) -> bool {
        let map = self.0.read().unwrap_or_else(|p| p.into_inner());
        map.get(&character_id).is_some_and(|ignored| ignored.contains(&other))
    }

    fn set(&self, character_id: u64, other: u64, ignored: bool) {
        let mut map = self.0.write().unwrap_or_else(|p| p.into_inner());
        if ignored {
            map.entry(character_id).or_default().insert(other);
        } else if let Some(set) = map.get_mut(&character_id) {
            set.remove(&other);
        }
    }

    fn clear(&self) {
        self.0.write().unwrap_or_else(|p| p.into_inner()).clear();
    }
}

/// A character someone names: by name (an empty realm: this one) or by identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Name { name: String, realm_name: String },
    Identity(Identity),
}

/// Whose account to invite: by email, or the account of a character (`ClientFriendshipAccountUpgradeFromFriend`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountTarget {
    Email(String),
    Character(Identity),
}

/// A character entering the game.
#[derive(Debug, Clone)]
pub struct Login {
    pub character_id: u64,
    pub account_id: u32,
    pub email: String,
    pub name: String,
    pub race: u8,
    pub class: u8,
    pub path: u8,
    pub faction: u16,
    pub level: u8,
    pub world_id: u16,
    pub world_zone_id: u16,
    pub outbox: Outbox,
}

/// What the writer task receives.
#[derive(Debug)]
enum Op {
    Write(FriendWrite),
    Flush(oneshot::Sender<()>),
}

#[derive(Debug)]
struct Online {
    account_id: u32,
    outbox: Outbox,
}

/// The last id of each kind of row. NexusForever lets the database number them; StarCore writes behind, so it numbers
/// them itself, after every row the database holds.
#[derive(Debug, Default, Clone, Copy)]
struct Ids {
    friendship: u64,
    invite: u64,
    account_friendship: u64,
    account_invite: u64,
}

#[derive(Debug)]
struct State {
    realm_id: u16,
    realm_name: String,
    accounts: HashMap<u32, FriendAccountRow>,
    /// This realm's characters, by id.
    characters: HashMap<u64, FriendCharacterRow>,
    /// Between this realm's characters.
    friendships: BTreeMap<u64, FriendshipRow>,
    invites: BTreeMap<u64, FriendInviteRow>,
    account_friendships: BTreeMap<u64, AccountFriendshipRow>,
    account_invites: BTreeMap<u64, AccountInviteRow>,
    /// The characters in the game, by id.
    online: HashMap<u64, Online>,
    /// Accounts that ignore invites from strangers.
    ignore_strangers: HashSet<u32>,
    ids: Ids,
    writes: Option<mpsc::UnboundedSender<Op>>,
    ignores: Arc<Ignores>,
}

/// What the client that asked gets back.
pub type Packets = Vec<Vec<u8>>;

fn refuse(code: u8) -> Packets {
    vec![packet(&ServerFriendshipResult { message: String::new(), result: code })]
}

/// Days from `from` to `to`, as the client counts them.
fn days(from: NaiveDateTime, to: NaiveDateTime) -> f32 {
    ((to - from).num_milliseconds() as f64 / 86_400_000.0) as f32
}

/// `null` for an empty text, as NexusForever's handlers make it.
fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

fn same_text(a: Option<&str>, wanted: &str) -> bool {
    a.is_some_and(|a| a.to_lowercase() == wanted)
}

impl State {
    fn write(&self, write: FriendWrite) {
        if let Some(writes) = &self.writes {
            drop(writes.send(Op::Write(write)));
        }
    }

    fn key(&self, character_id: u64) -> FriendCharacter {
        FriendCharacter { character_id, realm_id: self.realm_id }
    }

    fn identity(&self, character_id: u64) -> Identity {
        Identity { realm_id: self.realm_id, id: character_id }
    }

    fn send(&self, character_id: u64, message: &[u8]) {
        if let Some(online) = self.online.get(&character_id) {
            drop(online.outbox.send(Mail::Packet(shared(message.to_vec()))));
        }
    }

    /// The character the account plays, if it is in the game.
    fn playing(&self, account_id: u32) -> Option<u64> {
        self.online.iter().find(|(_, o)| o.account_id == account_id).map(|(&id, _)| id)
    }

    fn send_account(&self, account_id: u32, message: &[u8]) {
        if let Some(character_id) = self.playing(account_id) {
            self.send(character_id, message);
        }
    }

    fn account_of(&self, character_id: u64) -> Option<u32> {
        self.online.get(&character_id).map(|o| o.account_id)
    }

    /// A character of this realm the friendship database knows.
    fn find(&self, target: &Target) -> Option<u64> {
        match target {
            Target::Identity(identity) => {
                let known = identity.realm_id == self.realm_id && self.characters.contains_key(&identity.id);
                known.then_some(identity.id)
            }
            Target::Name { name, realm_name } => {
                let realm = realm_name.trim();
                if !realm.is_empty() && !realm.eq_ignore_ascii_case(&self.realm_name) {
                    return None;
                }
                let wanted = name.to_lowercase();
                let named = self.characters.iter().filter(|(_, c)| same_text(c.name.as_deref(), &wanted));
                named.map(|(&id, _)| id).min()
            }
        }
    }

    /// `owner`'s friendship with `other`.
    fn between(&self, owner: u64, other: u64) -> Option<&FriendshipRow> {
        self.friendships.values().find(|f| f.inviter.character_id == owner && f.friend.character_id == other)
    }

    fn count(&self, owner: u64, friendship_type: u8) -> usize {
        let wanted = i32::from(friendship_type);
        self.friendships.values().filter(|f| f.inviter.character_id == owner && f.friendship_type == wanted).count()
    }

    /// The characters who have `character_id` as a friend, rival or ignored (NexusForever's inverse friends).
    fn inverse(&self, character_id: u64) -> Vec<u64> {
        let inverse = self.friendships.values().filter(|f| f.friend.character_id == character_id);
        inverse.map(|f| f.inviter.character_id).collect()
    }

    /// The accounts that have `account_id` as an account friend.
    fn inverse_accounts(&self, account_id: u32) -> Vec<u32> {
        self.account_friendships.values().filter(|f| f.invitee == account_id).map(|f| f.inviter).collect()
    }

    fn friend_data(row: &FriendshipRow) -> FriendData {
        FriendData {
            friendship_id: row.id,
            identity: Identity { realm_id: row.friend.realm_id, id: row.friend.character_id },
            note: row.note.clone().unwrap_or_default(),
            friendship_type: row.friendship_type as u8,
        }
    }

    fn friend_list(&self, owner: u64) -> Vec<u8> {
        let friends = self.friendships.values().filter(|f| f.inviter.character_id == owner).map(Self::friend_data);
        packet(&ServerFriendshipList { friends: friends.collect() })
    }

    fn invite_list(&self, invitee: u64, now: NaiveDateTime) -> Vec<u8> {
        let invites = self.invites.values().filter(|i| i.invitee.character_id == invitee).filter_map(|i| {
            let inviter = self.characters.get(&i.inviter.character_id)?;
            Some(FriendInvite {
                invite_id: i.id,
                identity: self.identity(i.inviter.character_id),
                seen: u8::from(i.seen),
                expiry_in_days: days(now, i.expiration),
                note: i.note.clone().unwrap_or_default(),
                name: inviter.name.clone().unwrap_or_default(),
                class: inviter.class.into(),
                path: inviter.path,
                level: inviter.level.map_or(0, |l| l as u8),
            })
        });
        packet(&ServerFriendshipInviteList { invites: invites.collect() })
    }

    fn character_data(&self, character_id: u64) -> Option<CharacterData> {
        let c = self.characters.get(&character_id)?;
        Some(CharacterData {
            name: c.name.clone().unwrap_or_default(),
            identity: self.identity(character_id),
            class: c.class.into(),
            race: c.race.into(),
            path: c.path.into(),
            level: c.level.map_or(0, |l| l as u32),
            world_zone_id: c.world_zone_id,
            faction: c.faction as u16,
        })
    }

    /// The character an account plays, for its account friends (NexusForever sends only that one).
    fn active_characters(&self, account: &FriendAccountRow) -> Vec<CharacterData> {
        let active = account.active_character.filter(|c| c.realm_id == self.realm_id);
        active.and_then(|c| self.character_data(c.character_id)).into_iter().collect()
    }

    fn display_name(account: &FriendAccountRow) -> String {
        account.nickname.clone().or_else(|| account.email.clone()).unwrap_or_default()
    }

    fn account_list(&self, account_id: u32, now: NaiveDateTime) -> Vec<u8> {
        let friends = self.account_friendships.values().filter(|f| f.inviter == account_id).filter_map(|f| {
            let friend = self.accounts.get(&f.invitee)?;
            Some(AccountFriend {
                account_id: friend.account_id,
                account_friend_id: f.id,
                public_note: friend.status.clone().unwrap_or_default(),
                // NexusForever subtracts now from the last login here (and the other way round in the update).
                days_since_last_login: friend.last_online.map_or(0.0, |last| days(now, last)),
                private_note: f.note.clone().unwrap_or_default(),
                display_name: Self::display_name(friend),
                presence: friend.presence,
                characters: self.active_characters(friend),
            })
        });
        packet(&ServerFriendshipAccountList { friends: friends.collect() })
    }

    fn account_invite_list(&self, account_id: u32, now: NaiveDateTime) -> Vec<u8> {
        let invites = self.account_invites.values().filter(|i| i.invitee == account_id).map(|i| AccountInvite {
            account_friend_invite_id: i.id,
            // NexusForever writes `Account` (8) in 2 bits: 0 is what the client reads.
            friendship_type: kind::ACCOUNT & 0b11,
            display_name: self.accounts.get(&i.inviter).map(Self::display_name).unwrap_or_default(),
            note: i.note.clone().unwrap_or_default(),
            days_until_expired: days(now, i.expiration),
            seen: u32::from(i.seen),
        });
        packet(&ServerFriendshipAccountInviteList { account_id, invites: invites.collect() })
    }

    fn account_update(&self, account_id: u32) -> Option<Vec<u8>> {
        let account = self.accounts.get(&account_id)?;
        Some(packet(&ServerFriendshipAccountUpdate {
            account_id,
            presence: account.presence,
            characters: self.active_characters(account),
        }))
    }

    /// Sends a message to every character that has `character_id` as a friend, rival or ignored.
    fn tell_inverse(&self, character_id: u64, message: &[u8]) {
        for owner in self.inverse(character_id) {
            self.send(owner, message);
        }
    }

    fn tell_inverse_accounts(&self, account_id: u32, message: &[u8]) {
        for owner in self.inverse_accounts(account_id) {
            self.send_account(owner, message);
        }
    }

    fn next(counter: &mut u64) -> u64 {
        *counter += 1;
        *counter
    }

    /// Adds `owner`'s friendship with `other` (`FriendFactory.CreateFriendAsync`); the owner sees it.
    fn befriend(&mut self, owner: u64, other: u64, friendship_type: u8) {
        let row = FriendshipRow {
            id: Self::next(&mut self.ids.friendship),
            inviter: self.key(owner),
            friend: self.key(other),
            note: None,
            friendship_type: friendship_type.into(),
        };
        self.send(owner, &packet(&ServerFriendshipAdd { friend: Self::friend_data(&row) }));
        self.write(FriendWrite::AddFriendship(row.clone()));
        self.ignores.set(owner, other, friendship_type == kind::IGNORE);
        self.friendships.insert(row.id, row);
    }

    /// Changes the type of a friendship (`Friend.UpdateType`); the owner sees it.
    fn retype(&mut self, id: u64, friendship_type: u8) {
        let Some(row) = self.friendships.get_mut(&id) else { return };
        row.friendship_type = friendship_type.into();
        let (owner, other, note) = (row.inviter.character_id, row.friend.character_id, row.note.clone());
        self.write(FriendWrite::SetFriendship { id, note, friendship_type: friendship_type.into() });
        self.ignores.set(owner, other, friendship_type == kind::IGNORE);
        self.send(owner, &packet(&ServerFriendshipTypeUpdate { friendship_id: id, friendship_type }));
    }

    fn unfriend(&mut self, id: u64) {
        let Some(row) = self.friendships.remove(&id) else { return };
        self.write(FriendWrite::RemoveFriendship { id });
        self.ignores.set(row.inviter.character_id, row.friend.character_id, false);
        self.send(row.inviter.character_id, &packet(&ServerFriendshipRemove { friendship_id: id }));
    }

    /// Removes an invite; its recipient sees it go.
    fn drop_invite(&mut self, id: u64) {
        let Some(invite) = self.invites.remove(&id) else { return };
        self.write(FriendWrite::RemoveInvite { id });
        self.send(invite.invitee.character_id, &packet(&ServerFriendshipInviteRemove { invite_id: id }));
    }

    fn drop_account_invite(&mut self, id: u64) {
        let Some(invite) = self.account_invites.remove(&id) else { return };
        self.write(FriendWrite::RemoveAccountInvite { id });
        let gone = ServerFriendshipAccountInviteRemove { account_id: invite.invitee, account_friend_invite_id: id };
        self.send_account(invite.invitee, &packet(&gone));
    }

    /// `FriendInviteValidator.ValidatorAsync` for character friendships; `invite` also checks the recipient's queue.
    fn validate(&self, inviter: u64, invitee: u64, friendship_type: u8, invite: bool) -> Option<u8> {
        if inviter == invitee {
            return Some(result::CANNOT_INVITE_SELF);
        }
        let (Some(a), Some(b)) = (self.characters.get(&inviter), self.characters.get(&invitee)) else {
            return Some(result::PLAYER_NOT_FOUND);
        };
        if a.faction != b.faction {
            return Some(result::REQUEST_DENIED);
        }
        let already = |t| match t {
            kind::FRIEND => Some(result::PLAYER_ALREADY_FRIEND),
            kind::IGNORE => Some(result::PLAYER_ALREADY_IGNORED),
            kind::RIVAL => Some(result::PLAYER_ALREADY_RIVAL),
            _ => None,
        };
        if let Some(existing) = self.between(inviter, invitee).map(|f| f.friendship_type as u8) {
            if existing == kind::IGNORE && friendship_type != kind::IGNORE {
                return Some(result::PLAYER_ON_IGNORED);
            }
            let same = existing == friendship_type
                || (existing == kind::FRIEND_AND_RIVAL && matches!(friendship_type, kind::FRIEND | kind::RIVAL));
            if same && let Some(code) = already(friendship_type) {
                return Some(code);
            }
        }
        let limit = match friendship_type {
            kind::FRIEND => Some((MAX_FRIENDS, result::MAX_FRIENDS)),
            kind::IGNORE => Some((MAX_IGNORED, result::MAX_IGNORED)),
            kind::RIVAL => Some((MAX_RIVALS, result::MAX_RIVALS)),
            _ => None,
        };
        if let Some((max, code)) = limit
            && self.count(inviter, friendship_type) >= max
        {
            return Some(code);
        }
        let queued = self.invites.values().filter(|i| i.invitee.character_id == invitee).count();
        if invite && friendship_type == kind::FRIEND && queued >= MAX_FRIEND_REQUESTS {
            return Some(result::PLAYER_QUEUED_REQUESTS);
        }
        None
    }

    /// NexusForever's note checks: the length of the user text, then the filter words.
    fn note_refusal(note: &str, max: usize, too_long: u8, filter: &NameFilter) -> Option<u8> {
        if length(note) > max {
            Some(too_long)
        } else if !filter.has_no_filter_word(note) {
            Some(result::CONTAINS_PROFANITY)
        } else {
            None
        }
    }

    /// `FriendAccountInviteValidator.ValidateAsync`.
    fn validate_account(&self, inviter: u32, invitee: u32, note: Option<&str>, filter: &NameFilter) -> Option<u8> {
        let (Some(a), Some(b)) = (self.accounts.get(&inviter), self.accounts.get(&invitee)) else {
            return Some(result::PLAYER_NOT_FOUND);
        };
        if a.invites_suspended {
            return Some(result::PRIVILEGES_SUSPENDED);
        }
        if b.block_requests {
            return Some(result::BLOCKED_FOR_STRANGERS);
        }
        if inviter == invitee {
            return Some(result::CANNOT_INVITE_SELF);
        }
        if self.account_friendships.values().filter(|f| f.inviter == inviter).count() >= MAX_ACCOUNT_FRIENDS {
            return Some(result::MAX_FRIENDS);
        }
        let queued = self.account_invites.values().filter(|i| i.invitee == invitee).count();
        let pending = self.account_invites.values().any(|i| i.inviter == inviter && i.invitee == invitee);
        if queued >= MAX_ACCOUNT_FRIEND_REQUESTS || pending {
            return Some(result::PLAYER_QUEUED_REQUESTS);
        }
        if self.account_friendships.values().any(|f| f.inviter == inviter && f.invitee == invitee) {
            return Some(result::PLAYER_ALREADY_FRIEND);
        }
        note.and_then(|note| Self::note_refusal(note, INVITE_NOTE_MAX, result::INVALID_INVITE_NOTE, filter))
    }

    /// Creates an account friend invite after `FriendAccountInviteValidator` (`FriendAccountInviteFactory`): its
    /// recipient gets the list again.
    fn account_invite(
        &mut self,
        inviter: u32,
        invitee: u32,
        note: Option<String>,
        filter: &NameFilter,
        now: NaiveDateTime,
    ) -> Packets {
        if let Some(code) = self.validate_account(inviter, invitee, note.as_deref(), filter) {
            return refuse(code);
        }
        let invite = AccountInviteRow {
            id: Self::next(&mut self.ids.account_invite),
            invitee,
            inviter,
            seen: false,
            note,
            expiration: now + TimeDelta::minutes(INVITE_LIFETIME_MINUTES),
        };
        self.write(FriendWrite::AddAccountInvite(invite.clone()));
        self.account_invites.insert(invite.id, invite);
        let list = self.account_invite_list(invitee, now);
        self.send_account(invitee, &list);
        Vec::new()
    }

    fn set_account(&mut self, account: FriendAccountRow) {
        self.write(FriendWrite::Account(account.clone()));
        self.accounts.insert(account.account_id, account);
    }

    fn set_character(&mut self, character: FriendCharacterRow) {
        self.write(FriendWrite::Character(character.clone()));
        self.characters.insert(character.character.character_id, character);
    }

    /// The account of the character in the game, changed by `change` and written.
    fn change_account(&mut self, character_id: u64, change: impl FnOnce(&mut FriendAccountRow)) -> Option<u32> {
        let account_id = self.account_of(character_id)?;
        let mut account = self.accounts.get(&account_id)?.clone();
        change(&mut account);
        self.set_account(account);
        Some(account_id)
    }
}

/// Friends, rivals, ignored characters and account friends.
#[derive(Debug)]
pub struct Friends {
    state: Mutex<State>,
}

impl Friends {
    /// Nothing yet: without a friendship database, friendships last until the server stops.
    pub fn new(realm_id: u16, realm_name: String, ignores: Arc<Ignores>) -> Self {
        let state = State {
            realm_id,
            realm_name,
            accounts: HashMap::new(),
            characters: HashMap::new(),
            friendships: BTreeMap::new(),
            invites: BTreeMap::new(),
            account_friendships: BTreeMap::new(),
            account_invites: BTreeMap::new(),
            online: HashMap::new(),
            ignore_strangers: HashSet::new(),
            ids: Ids::default(),
            writes: None,
            ignores,
        };
        Self { state: Mutex::new(state) }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Takes what the friendship database holds, then writes the changes there in order. Returns the numbers of
    /// friendships of this realm and of account friendships, and the task writing the changes, which ends once
    /// [`Friends::close`] is called and every change is written. Rows of other realms stay in the database, untouched.
    pub fn attach<S: FriendStore>(
        &self,
        rows: FriendRows,
        store: S,
    ) -> ((usize, usize), impl Future<Output = ()> + Send + 'static) {
        let (writes, ops) = mpsc::unbounded_channel();
        let mut state = self.state();
        let realm = state.realm_id;
        state.ids = Ids {
            friendship: rows.friendships.iter().map(|r| r.id).max().unwrap_or(0),
            invite: rows.invites.iter().map(|r| r.id).max().unwrap_or(0),
            account_friendship: rows.account_friendships.iter().map(|r| r.id).max().unwrap_or(0),
            account_invite: rows.account_invites.iter().map(|r| r.id).max().unwrap_or(0),
        };
        state.accounts = rows.accounts.into_iter().map(|a| (a.account_id, a)).collect();
        let here = rows.characters.into_iter().filter(|c| c.character.realm_id == realm);
        state.characters = here.map(|c| (c.character.character_id, c)).collect();
        let characters = &state.characters;
        let known = |c: FriendCharacter| c.realm_id == realm && characters.contains_key(&c.character_id);
        let friendships: BTreeMap<u64, FriendshipRow> =
            rows.friendships.into_iter().filter(|f| known(f.inviter) && known(f.friend)).map(|f| (f.id, f)).collect();
        let invites: BTreeMap<u64, FriendInviteRow> =
            rows.invites.into_iter().filter(|i| known(i.inviter) && known(i.invitee)).map(|i| (i.id, i)).collect();
        state.ignores.clear();
        for f in friendships.values().filter(|f| f.friendship_type == i32::from(kind::IGNORE)) {
            state.ignores.set(f.inviter.character_id, f.friend.character_id, true);
        }
        state.friendships = friendships;
        state.invites = invites;
        state.account_friendships = rows.account_friendships.into_iter().map(|f| (f.id, f)).collect();
        state.account_invites = rows.account_invites.into_iter().map(|i| (i.id, i)).collect();
        state.writes = Some(writes);
        let counts = (state.friendships.len(), state.account_friendships.len());
        (counts, write_behind(store, ops))
    }

    /// No more changes: the task writing them ends once it has written those made so far.
    pub fn close(&self) {
        self.state().writes = None;
    }

    /// Waits until the friendship database has every change made so far.
    pub async fn flush(&self) {
        let (done, wait) = oneshot::channel();
        let sent = self.state().writes.as_ref().is_some_and(|writes| writes.send(Op::Flush(done)).is_ok());
        if sent {
            drop(wait.await);
        }
    }

    /// Whether the friendship database knows this character (else the world looks it up in the character database).
    pub fn knows(&self, target: &Target) -> bool {
        self.state().find(target).is_some()
    }

    /// A character of the character database someone named (`CharacterManager.GetCharacterRemoteAsync`): it becomes
    /// known if its account is.
    pub fn learn(&self, card: &CharacterCard) {
        let mut state = self.state();
        if state.characters.contains_key(&card.id) || !state.accounts.contains_key(&card.account_id) {
            return;
        }
        let row = FriendCharacterRow {
            character: state.key(card.id),
            realm_name: Some(state.realm_name.clone()),
            name: Some(card.name.clone()),
            account_id: card.account_id,
            race: card.race,
            class: card.class,
            path: card.path,
            faction: card.faction_id.into(),
            world_zone_id: card.world_zone_id,
            world_id: card.world_id.into(),
            last_online: card.last_online,
            level: Some(f32::from(card.level)),
        };
        state.set_character(row);
    }

    /// A character enters the game (`PlayerLoggedInHandler`): its account and itself are online, their friends told,
    /// and its client gets the account friends, their invites, its personal status, its friends and its invites.
    pub fn login(&self, login: Login, now: NaiveDateTime) -> Packets {
        let mut state = self.state();
        let character = state.key(login.character_id);
        let mut account = state.accounts.get(&login.account_id).cloned().unwrap_or(FriendAccountRow {
            account_id: login.account_id,
            email: None,
            nickname: None,
            status: None,
            presence: presence::AVAILABLE,
            block_requests: false,
            invites_suspended: false,
            active_character: None,
            last_online: None,
        });
        account.email = Some(login.email.clone());
        account.last_online = None;
        // `Account.SetActiveCharacterAsync`: available with a character, invisible without.
        account.active_character = Some(character);
        account.presence = presence::AVAILABLE;
        state.set_account(account);
        let row = FriendCharacterRow {
            character,
            realm_name: Some(state.realm_name.clone()),
            name: Some(login.name.clone()),
            account_id: login.account_id,
            race: login.race,
            class: login.class,
            path: login.path,
            faction: login.faction.into(),
            world_zone_id: login.world_zone_id,
            world_id: login.world_id.into(),
            last_online: None,
            level: Some(f32::from(login.level)),
        };
        state.set_character(row);
        // Expired invites go (StarCore), before the character is online: its lists will not have them.
        let expired = state.invites.values().filter(|i| i.invitee == character && i.expiration < now);
        for id in expired.map(|i| i.id).collect::<Vec<_>>() {
            state.drop_invite(id);
        }
        let expired = state.account_invites.values().filter(|i| i.invitee == login.account_id && i.expiration < now);
        for id in expired.map(|i| i.id).collect::<Vec<_>>() {
            state.drop_account_invite(id);
        }

        state.online.insert(login.character_id, Online { account_id: login.account_id, outbox: login.outbox });

        let online =
            ServerFriendshipAccountLastOnlineUpdate { account_id: login.account_id, days_since_last_online: 0.0 };
        state.tell_inverse_accounts(login.account_id, &packet(&online));
        if let Some(update) = state.account_update(login.account_id) {
            state.tell_inverse_accounts(login.account_id, &update);
        }
        let identity = state.identity(login.character_id);
        let online = ServerFriendshipLastOnlineUpdate { identity, last_online_in_days: 0.0 };
        state.tell_inverse(login.character_id, &packet(&online));

        let account = &state.accounts[&login.account_id];
        let status = ServerFriendshipAccountPersonalStatus {
            public_status: account.status.clone().unwrap_or_default(),
            nickname: account.nickname.clone().unwrap_or_default(),
            presence: account.presence,
            block_stranger_requests: account.block_requests,
        };
        // The ignore-strangers setting (StarCore) before the friends, so that the invites always come last.
        let mut packets = vec![
            state.account_list(login.account_id, now),
            state.account_invite_list(login.account_id, now),
            packet(&status),
        ];
        if state.ignore_strangers.contains(&login.account_id) {
            packets.push(packet(&ServerFriendshipIgnoreStrangersState { flags: IGNORE_STRANGERS }));
        }
        packets.push(state.friend_list(login.character_id));
        packets.push(state.invite_list(login.character_id, now));
        packets
    }

    /// A character leaves the game (`PlayerLoggedOutHandler`): it and its account were last online now, and its
    /// account plays nothing.
    pub fn logout(&self, character_id: u64, now: NaiveDateTime) {
        let mut state = self.state();
        let Some(online) = state.online.remove(&character_id) else { return };
        if let Some(mut character) = state.characters.get(&character_id).cloned() {
            character.last_online = Some(now);
            state.set_character(character);
        }
        let identity = state.identity(character_id);
        // NexusForever subtracts now from the last login: 0 just after.
        let gone = ServerFriendshipLastOnlineUpdate { identity, last_online_in_days: 0.0 };
        state.tell_inverse(character_id, &packet(&gone));
        let Some(mut account) = state.accounts.get(&online.account_id).cloned() else { return };
        account.last_online = Some(now);
        account.active_character = None;
        account.presence = presence::INVISIBLE;
        state.set_account(account);
        let gone =
            ServerFriendshipAccountLastOnlineUpdate { account_id: online.account_id, days_since_last_online: 0.0 };
        state.tell_inverse_accounts(online.account_id, &packet(&gone));
        if let Some(update) = state.account_update(online.account_id) {
            state.tell_inverse_accounts(online.account_id, &update);
        }
    }

    /// The character's level changed (`PlayerStatUpdatedHandler`): its friends and its account friends are told.
    pub fn level(&self, character_id: u64, level: u8) {
        let mut state = self.state();
        let Some(mut character) = state.characters.get(&character_id).cloned() else { return };
        character.level = Some(f32::from(level));
        let account_id = character.account_id;
        state.set_character(character);
        let identity = state.identity(character_id);
        state.tell_inverse(character_id, &packet(&ServerFriendshipLevelUpdate { identity, level: level.into() }));
        let update = ServerFriendshipAccountCharacterLevelUpdate { account_id, character: identity, level };
        state.tell_inverse_accounts(account_id, &packet(&update));
    }

    /// The character is in another zone (`PlayerWorldZoneUpdatedHandler`): friends asking for locations see it there.
    /// Written when it leaves.
    pub fn zone(&self, character_id: u64, world_zone_id: u16) {
        if let Some(character) = self.state().characters.get_mut(&character_id) {
            character.world_zone_id = world_zone_id;
        }
    }

    /// Befriend, ignore or make a rival of someone (`FriendshipNameInviteRequestHandler`): a friend gets an invite,
    /// the others happen at once.
    pub fn add(
        &self,
        character_id: u64,
        target: &Target,
        friendship_type: u8,
        note: String,
        filter: &NameFilter,
        now: NaiveDateTime,
    ) -> Packets {
        let mut state = self.state();
        let Some(invitee) = state.find(target) else { return refuse(result::PLAYER_NOT_FOUND) };
        let note = non_empty(note);
        if friendship_type == kind::ACCOUNT {
            let Some(inviter_account) = state.account_of(character_id) else { return Vec::new() };
            let invitee_account = state.characters[&invitee].account_id;
            return state.account_invite(inviter_account, invitee_account, note, filter, now);
        }
        if !matches!(friendship_type, kind::FRIEND | kind::IGNORE | kind::RIVAL) {
            return refuse(result::INVALID_TYPE);
        }
        if let Some(code) = state.validate(character_id, invitee, friendship_type, true) {
            return refuse(code);
        }
        let refusal = |n: &String| State::note_refusal(n, INVITE_NOTE_MAX, result::INVALID_INVITE_NOTE, filter);
        if let Some(code) = note.as_ref().and_then(refusal) {
            return refuse(code);
        }
        let (inviter_key, invitee_key) = (state.key(character_id), state.key(invitee));
        if state.invites.values().any(|i| i.inviter == inviter_key && i.invitee == invitee_key) {
            return refuse(result::PLAYER_QUEUED_REQUESTS);
        }
        let existing = state.between(character_id, invitee).map(|f| (f.id, f.friendship_type as u8));
        match friendship_type {
            kind::FRIEND => {
                let invite = FriendInviteRow {
                    id: State::next(&mut state.ids.invite),
                    invitee: invitee_key,
                    inviter: inviter_key,
                    seen: false,
                    note,
                    expiration: now + TimeDelta::minutes(INVITE_LIFETIME_MINUTES),
                };
                state.write(FriendWrite::AddInvite(invite.clone()));
                state.invites.insert(invite.id, invite);
                let list = state.invite_list(invitee, now);
                state.send(invitee, &list);
            }
            kind::IGNORE => match existing {
                Some((id, _)) => state.retype(id, kind::IGNORE),
                None => state.befriend(character_id, invitee, kind::IGNORE),
            },
            _ => match existing {
                Some((id, kind::FRIEND)) => state.retype(id, kind::FRIEND_AND_RIVAL),
                _ => state.befriend(character_id, invitee, kind::RIVAL),
            },
        }
        Vec::new()
    }

    /// The answer to a friend invite (`FriendshipInviteResponseHandler`).
    pub fn respond(&self, character_id: u64, invite_id: u64, response: u8, now: NaiveDateTime) -> Packets {
        let mut state = self.state();
        let key = state.key(character_id);
        let Some(invite) = state.invites.get(&invite_id).filter(|i| i.invitee == key).cloned() else {
            return refuse(result::REQUEST_NOT_FOUND);
        };
        if invite.expiration < now {
            state.drop_invite(invite_id);
            return refuse(result::REQUEST_TIMED_OUT);
        }
        let inviter = invite.inviter.character_id;
        // A last check, in case something changed since the invite.
        if state.validate(inviter, character_id, kind::FRIEND, false).is_some() {
            return refuse(result::UNABLE_TO_PROCESS);
        }
        // `CreateOrUpdateFriendAsync`: a rival becomes friend-and-rival.
        let befriend = |state: &mut State, owner: u64, other: u64| match state
            .between(owner, other)
            .map(|f| (f.id, f.friendship_type as u8))
        {
            Some((id, kind::RIVAL)) => state.retype(id, kind::FRIEND_AND_RIVAL),
            Some(_) => {}
            None => state.befriend(owner, other, kind::FRIEND),
        };
        match response {
            friendship_response::ACCEPT => befriend(&mut state, inviter, character_id),
            friendship_response::MUTUAL => {
                befriend(&mut state, inviter, character_id);
                if state.between(character_id, inviter).is_none() {
                    state.befriend(character_id, inviter, kind::FRIEND);
                }
            }
            friendship_response::IGNORE => match state.between(character_id, inviter).map(|f| f.id) {
                Some(id) => state.retype(id, kind::IGNORE),
                None => state.befriend(character_id, inviter, kind::IGNORE),
            },
            _ => {}
        }
        state.drop_invite(invite_id);
        Vec::new()
    }

    /// Invites seen (`FriendshipInviteMarkSeenHandler`): the list again.
    pub fn mark_seen(&self, character_id: u64, invite_ids: &[u64], now: NaiveDateTime) -> Packets {
        let mut state = self.state();
        let key = state.key(character_id);
        for &id in invite_ids {
            let Some(invite) = state.invites.get_mut(&id).filter(|i| i.invitee == key) else { continue };
            invite.seen = true;
            state.write(FriendWrite::SeenInvite { id });
        }
        vec![state.invite_list(character_id, now)]
    }

    /// Ends a friendship (`FriendshipRemoveIdentityHandler`): a friend-and-rival keeps the other half.
    pub fn remove(&self, character_id: u64, target: &Target, friendship_type: u8) -> Packets {
        let mut state = self.state();
        let Some(other) = state.find(target) else { return Vec::new() };
        let Some((id, existing)) = state.between(character_id, other).map(|f| (f.id, f.friendship_type as u8)) else {
            return Vec::new();
        };
        if existing == kind::FRIEND_AND_RIVAL {
            match friendship_type {
                kind::FRIEND => state.retype(id, kind::RIVAL),
                kind::RIVAL => state.retype(id, kind::FRIEND),
                _ => {}
            }
        } else {
            state.unfriend(id);
        }
        Vec::new()
    }

    /// The note on a friendship (`FriendshipNoteUpdateByIdentityHandler`).
    pub fn set_note(&self, character_id: u64, target: &Target, note: String, filter: &NameFilter) -> Packets {
        let mut state = self.state();
        let Some(other) = state.find(target) else { return refuse(result::PLAYER_NOT_FOUND) };
        let Some(id) = state.between(character_id, other).map(|f| f.id) else {
            return refuse(result::PLAYER_NOT_FRIEND);
        };
        if let Some(code) = State::note_refusal(&note, NOTE_MAX, result::INVALID_NOTE, filter) {
            return refuse(code);
        }
        let Some(row) = state.friendships.get_mut(&id) else { return Vec::new() };
        row.note = Some(note.clone());
        let friendship_type = row.friendship_type;
        state.write(FriendWrite::SetFriendship { id, note: Some(note.clone()), friendship_type });
        vec![packet(&ServerFriendshipSetNote { friendship_id: id, note })]
    }

    /// Where friends and account friends are (`FriendshipLocationRequestHandler`).
    pub fn locations(&self, character_id: u64, friends: &[Identity], account_friend_ids: &[u64]) -> Packets {
        let state = self.state();
        let mut packets = Vec::new();
        if !friends.is_empty() {
            let locations = friends.iter().filter_map(|identity| {
                let other = state.find(&Target::Identity(*identity))?;
                let friendship = state.between(character_id, other)?;
                Some((friendship.id, state.characters.get(&other)?.world_zone_id))
            });
            packets.push(packet(&ServerFriendshipLocationUpdate { locations: FriendLocations(locations.collect()) }));
        }
        let Some(account_id) = state.account_of(character_id) else { return packets };
        if !account_friend_ids.is_empty() {
            // Only those playing (NexusForever fails on the others).
            let zones = account_friend_ids.iter().filter_map(|&id| {
                let friendship = state.account_friendships.get(&id).filter(|f| f.inviter == account_id)?;
                let active = state.accounts.get(&friendship.invitee)?.active_character?;
                let zone = state.characters.get(&active.character_id)?.world_zone_id;
                Some(AccountCharacterZone {
                    account_friend_id: id,
                    character: Identity { realm_id: active.realm_id, id: active.character_id },
                    world_zone_id: zone,
                })
            });
            packets.push(packet(&ServerFriendshipAccountCharacterZoneChanged { zones: zones.collect() }));
        }
        packets
    }

    /// "Block friend requests" (StarCore: account friend requests are refused).
    pub fn block(&self, character_id: u64, block: bool) {
        self.state().change_account(character_id, |account| account.block_requests = block);
    }

    /// "Ignore stranger invites" (StarCore: kept until the server stops, sent back at login).
    pub fn ignore_strangers(&self, character_id: u64, ignore: bool) {
        let mut state = self.state();
        let Some(account_id) = state.account_of(character_id) else { return };
        if ignore {
            state.ignore_strangers.insert(account_id);
        } else {
            state.ignore_strangers.remove(&account_id);
        }
    }

    /// Whether the account of `character_id` ignores invites from strangers.
    pub fn ignores_strangers(&self, character_id: u64) -> bool {
        let state = self.state();
        state.account_of(character_id).is_some_and(|account| state.ignore_strangers.contains(&account))
    }

    /// Whether `character_id`, in the game, ignores the invites of `other` (StarCore, for group invites): its account
    /// ignores those of strangers, and `other` is neither its friend nor of an account friend.
    pub fn refuses_invites_from(&self, character_id: u64, other: u64) -> bool {
        let state = self.state();
        let Some(account) = state.account_of(character_id) else { return false };
        if !state.ignore_strangers.contains(&account) {
            return false;
        }
        let friend =
            |f: &FriendshipRow| matches!(u8::try_from(f.friendship_type), Ok(kind::FRIEND | kind::FRIEND_AND_RIVAL));
        if state.between(character_id, other).is_some_and(friend) {
            return false;
        }
        let other_account = state.account_of(other).or_else(|| state.characters.get(&other).map(|c| c.account_id));
        let account_friends = other_account.is_some_and(|other| {
            state
                .account_friendships
                .values()
                .any(|f| (f.inviter == account && f.invitee == other) || (f.inviter == other && f.invitee == account))
        });
        !account_friends
    }

    /// Invites an account to be account friends (`FriendshipAccountEmailInviteRequestHandler`,
    /// `FriendshipAccountFriendInviteRequestHandler`).
    pub fn account_add(
        &self,
        character_id: u64,
        target: &AccountTarget,
        note: String,
        filter: &NameFilter,
        now: NaiveDateTime,
    ) -> Packets {
        let mut state = self.state();
        let Some(inviter) = state.account_of(character_id) else { return refuse(result::PLAYER_NOT_FOUND) };
        let invitee = match target {
            AccountTarget::Email(email) => {
                let wanted = email.to_lowercase();
                let found = state.accounts.values().find(|a| same_text(a.email.as_deref(), &wanted));
                found.map(|a| a.account_id)
            }
            AccountTarget::Character(identity) => {
                state.find(&Target::Identity(*identity)).map(|id| state.characters[&id].account_id)
            }
        };
        let Some(invitee) = invitee else { return refuse(result::PLAYER_NOT_FOUND) };
        state.account_invite(inviter, invitee, non_empty(note), filter, now)
    }

    /// The answer to an account friend invite (`FriendshipAccountInviteResponseHandler`): accepted, both accounts
    /// befriend each other.
    pub fn account_respond(&self, character_id: u64, invite_id: u64, accept: bool, now: NaiveDateTime) -> Packets {
        let mut state = self.state();
        let Some(account_id) = state.account_of(character_id) else { return Vec::new() };
        let Some(invite) = state.account_invites.get(&invite_id).filter(|i| i.invitee == account_id).cloned() else {
            return refuse(result::REQUEST_NOT_FOUND);
        };
        if invite.expiration < now {
            state.drop_account_invite(invite_id);
            return refuse(result::REQUEST_TIMED_OUT);
        }
        if !state.accounts.contains_key(&invite.inviter) {
            return refuse(result::PLAYER_NOT_FOUND);
        }
        if accept {
            for (inviter, invitee) in [(invite.inviter, account_id), (account_id, invite.inviter)] {
                if state.account_friendships.values().any(|f| f.inviter == inviter && f.invitee == invitee) {
                    continue;
                }
                let id = State::next(&mut state.ids.account_friendship);
                let row = AccountFriendshipRow { id, inviter, invitee, note: None };
                state.write(FriendWrite::AddAccountFriendship(row.clone()));
                state.account_friendships.insert(id, row);
                // `Account.AddFriendAsync`: the whole list again.
                let list = state.account_list(inviter, now);
                state.send_account(inviter, &list);
            }
        }
        state.drop_account_invite(invite_id);
        Vec::new()
    }

    /// An account friend invite seen (`FriendshipAccountInviteSeenHandler`): the list again.
    pub fn account_mark_seen(&self, character_id: u64, invite_id: u64, now: NaiveDateTime) -> Packets {
        let mut state = self.state();
        let Some(account_id) = state.account_of(character_id) else { return Vec::new() };
        let Some(invite) = state.account_invites.get_mut(&invite_id).filter(|i| i.invitee == account_id) else {
            return Vec::new();
        };
        invite.seen = true;
        state.write(FriendWrite::SeenAccountInvite { id: invite_id });
        vec![state.account_invite_list(account_id, now)]
    }

    /// Ends an account friendship, both ways (`FriendshipAccountRemoveHandler`).
    pub fn account_remove(&self, character_id: u64, account_friend_id: u64) -> Packets {
        let mut state = self.state();
        let Some(account_id) = state.account_of(character_id) else { return Vec::new() };
        let mine = state.account_friendships.get(&account_friend_id).filter(|f| f.inviter == account_id);
        let Some(other) = mine.map(|f| f.invitee) else { return Vec::new() };
        let back = state.account_friendships.values().find(|f| f.inviter == other && f.invitee == account_id);
        let back = back.map(|f| f.id);
        for (id, owner) in [(Some(account_friend_id), account_id), (back, other)] {
            let Some(id) = id else { continue };
            state.account_friendships.remove(&id);
            state.write(FriendWrite::RemoveAccountFriendship { id });
            state.send_account(owner, &packet(&ServerFriendshipAccountRemoved { account_friend_id: id }));
        }
        Vec::new()
    }

    /// The private note on an account friend (`FriendshipAccountNoteUpdateHandler`).
    pub fn account_note(
        &self,
        character_id: u64,
        account_friend_id: u64,
        note: String,
        filter: &NameFilter,
    ) -> Packets {
        let mut state = self.state();
        let Some(account_id) = state.account_of(character_id) else { return refuse(result::FRIENDSHIP_NOT_FOUND) };
        let mine = state.account_friendships.get(&account_friend_id).filter(|f| f.inviter == account_id);
        let Some(friend) = mine.map(|f| f.invitee) else { return refuse(result::FRIENDSHIP_NOT_FOUND) };
        // NexusForever checks the words first here.
        if !filter.has_no_filter_word(&note) {
            return refuse(result::CONTAINS_PROFANITY);
        }
        if length(&note) > PRIVATE_NOTE_MAX {
            return refuse(result::INVALID_NOTE);
        }
        if let Some(row) = state.account_friendships.get_mut(&account_friend_id) {
            row.note = Some(note.clone());
        }
        state.write(FriendWrite::SetAccountFriendshipNote { id: account_friend_id, note: Some(note.clone()) });
        vec![packet(&ServerFriendshipAccountPrivateNote { account_id: friend, private_note: note })]
    }

    /// The account's presence (`FriendshipAccountPresenceUpdateHandler`): it and its account friends see it.
    pub fn presence(&self, character_id: u64, new_presence: u8) -> Packets {
        let mut state = self.state();
        let Some(account_id) = state.change_account(character_id, |account| account.presence = new_presence) else {
            return Vec::new();
        };
        let update = packet(&ServerFriendshipAccountPresenceUpdate { account_id, presence: new_presence });
        state.tell_inverse_accounts(account_id, &update);
        vec![update]
    }

    /// The account's nickname (`FriendshipAccountNicknameUpdateHandler`): it and its account friends see it.
    pub fn nickname(&self, character_id: u64, nickname: String, filter: &NameFilter) -> Packets {
        let mut state = self.state();
        let Some(account_id) = state.account_of(character_id) else { return refuse(result::PLAYER_NOT_FOUND) };
        let size = length(&nickname);
        if !(NICKNAME_MIN..=NICKNAME_MAX).contains(&size) || nickname.contains(' ') {
            return refuse(result::INVALID_DISPLAY_NAME);
        }
        if !filter.has_no_filter_word(&nickname) {
            return refuse(result::CONTAINS_PROFANITY);
        }
        let wanted = nickname.to_lowercase();
        let others = state.accounts.values().filter(|a| a.account_id != account_id);
        if others.clone().any(|a| same_text(a.nickname.as_deref(), &wanted)) {
            return refuse(result::NAME_UNAVAILABLE);
        }
        state.change_account(character_id, |account| account.nickname = Some(nickname.clone()));
        let update = packet(&ServerFriendshipAccountDisplayNameUpdate { account_id, display_name: nickname });
        state.tell_inverse_accounts(account_id, &update);
        vec![update]
    }

    /// The account's public note (`FriendshipAccountStatusUpdateHandler`): its account friends see it.
    pub fn status(&self, character_id: u64, status: String, filter: &NameFilter) -> Packets {
        let mut state = self.state();
        let status = non_empty(status);
        if let Some(text) = &status {
            if !filter.has_no_filter_word(text) {
                return refuse(result::CONTAINS_PROFANITY);
            }
            if length(text) > PUBLIC_NOTE_MAX {
                return refuse(result::INVALID_PUBLIC_NOTE);
            }
        }
        let Some(account_id) = state.change_account(character_id, |account| account.status = status.clone()) else {
            return refuse(result::FRIENDSHIP_NOT_FOUND);
        };
        let update = ServerFriendshipAccountPublicNote { account_id, public_note: status.unwrap_or_default() };
        state.tell_inverse_accounts(account_id, &packet(&update));
        Vec::new()
    }

    /// What the client asks about a character (`PlayerInfoResponseHandler`), from its character database card. A
    /// character in the game answers with its level now and no last login.
    pub fn player_info(
        &self,
        request: u8,
        identity: Identity,
        card: Option<CharacterCard>,
        now: NaiveDateTime,
    ) -> Vec<u8> {
        let state = self.state();
        let base = match &card {
            Some(card) => PlayerInfoBase { result: 0, identity, name: card.name.clone(), faction: card.faction_id },
            None => PlayerInfoBase { result: 1, identity, ..Default::default() },
        };
        if !matches!(request, request_type::FRIEND | request_type::RIVAL | request_type::NEIGHBOUR) {
            return packet(&ServerPlayerInfoBasicResponse { base });
        }
        let mut full = ServerPlayerInfoFullResponse { base, is_class_path_set: true, ..Default::default() };
        if let Some(card) = card {
            let online = identity.realm_id == state.realm_id && state.online.contains_key(&card.id);
            let live = state.characters.get(&card.id).and_then(|c| c.level).filter(|_| online);
            full.path = card.path;
            full.class = card.class.into();
            full.level = live.map_or(card.level.into(), |level| level as u32);
            let last = if online { None } else { card.last_online };
            full.is_last_logged_on_in_days_set = last.is_some();
            // NexusForever subtracts now from the last login.
            full.last_logged_in_days = last.map_or(0.0, |last| days(now, last));
        }
        packet(&full)
    }
}

/// Writes the friendship database's changes in the order the world made them, until the world closes.
async fn write_behind<S: FriendStore>(store: S, mut ops: mpsc::UnboundedReceiver<Op>) {
    while let Some(op) = ops.recv().await {
        match op {
            Op::Write(write) => {
                if let Err(error) = store.write(&write).await {
                    tracing::warn!(%error, change = write_kind(&write), "friendship database not updated");
                }
            }
            Op::Flush(done) => drop(done.send(())),
        }
    }
}

/// A write, for the log.
fn write_kind(write: &FriendWrite) -> &'static str {
    match write {
        FriendWrite::Account(_) => "account",
        FriendWrite::Character(_) => "character",
        FriendWrite::AddFriendship(_) => "add friendship",
        FriendWrite::SetFriendship { .. } => "friendship",
        FriendWrite::RemoveFriendship { .. } => "remove friendship",
        FriendWrite::AddInvite(_) => "add invite",
        FriendWrite::SeenInvite { .. } => "invite seen",
        FriendWrite::RemoveInvite { .. } => "remove invite",
        FriendWrite::AddAccountFriendship(_) => "add account friendship",
        FriendWrite::SetAccountFriendshipNote { .. } => "account friendship note",
        FriendWrite::RemoveAccountFriendship { .. } => "remove account friendship",
        FriendWrite::AddAccountInvite(_) => "add account invite",
        FriendWrite::SeenAccountInvite { .. } => "account invite seen",
        FriendWrite::RemoveAccountInvite { .. } => "remove account invite",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use starcore_database::MemoryFriendStore;
    use starcore_protocol::Packet as ClientPacket;
    use starcore_protocol::message::ServerMessageRead;

    const REALM: u16 = 1;
    const EXILE: u16 = 167;
    const DOMINION: u16 = 166;

    fn filter() -> NameFilter {
        NameFilter::new(&[("heck".into(), 0)])
    }

    fn at(day: u32, hour: u32) -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, day).unwrap().and_hms_opt(hour, 0, 0).unwrap()
    }

    fn friends() -> Friends {
        Friends::new(REALM, "StarCore".into(), Arc::default())
    }

    /// Enters the game with a character of its own account (id × 10), and drops what it receives at login.
    fn enter(friends: &Friends, id: u64, name: &str, faction: u16) -> mpsc::UnboundedReceiver<Mail> {
        let (outbox, inbox) = mpsc::unbounded_channel();
        let login = Login {
            character_id: id,
            account_id: id as u32 * 10,
            email: format!("{}@starcore.local", name.to_lowercase()),
            name: name.into(),
            race: 1,
            class: 2,
            path: 3,
            faction,
            level: 10,
            world_id: 870,
            world_zone_id: 1,
            outbox,
        };
        friends.login(login, at(14, 8));
        inbox
    }

    fn decode<M: ServerMessageRead>(packet: &[u8]) -> M {
        let opcode = u16::from_le_bytes([packet[0], packet[1]]);
        ClientPacket { opcode, payload: packet[2..].to_vec(), encrypted: false }.decode_server::<M>().unwrap()
    }

    fn inbox(rx: &mut mpsc::UnboundedReceiver<Mail>) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        while let Ok(Mail::Packet(packet)) = rx.try_recv() {
            packets.push(packet.to_vec());
        }
        packets
    }

    fn result(packets: &[Vec<u8>]) -> u8 {
        assert_eq!(packets.len(), 1);
        decode::<ServerFriendshipResult>(&packets[0]).result
    }

    fn name(name: &str) -> Target {
        Target::Name { name: name.into(), realm_name: String::new() }
    }

    fn identity(id: u64) -> Target {
        Target::Identity(Identity { realm_id: REALM, id })
    }

    #[test]
    fn invites_follow_factions_ignores_and_rivals() {
        let friends = friends();
        let (_a, _b, _c) = (
            enter(&friends, 1, "Alpha", EXILE),
            enter(&friends, 2, "Beta", EXILE),
            enter(&friends, 3, "Ceti", DOMINION),
        );
        let now = at(14, 9);
        let filter = filter();
        let add =
            |target: &Target, friendship_type| friends.add(1, target, friendship_type, String::new(), &filter, now);
        assert_eq!(result(&add(&name("ceti"), kind::FRIEND)), result::REQUEST_DENIED, "another faction");
        assert_eq!(result(&add(&name("Beta"), kind::ACCOUNT + 1)), result::INVALID_TYPE);
        // The other realm's name finds nobody.
        let elsewhere = Target::Name { name: "Beta".into(), realm_name: "Elsewhere".into() };
        assert_eq!(result(&add(&elsewhere, kind::FRIEND)), result::PLAYER_NOT_FOUND);
        // Ignored: no invite to it, and ignoring twice is refused; the shared set knows.
        assert!(add(&name("Beta"), kind::IGNORE).is_empty());
        assert!(friends.state().ignores.ignores(1, 2) && !friends.state().ignores.ignores(2, 1));
        assert_eq!(result(&add(&name("Beta"), kind::FRIEND)), result::PLAYER_ON_IGNORED);
        assert_eq!(result(&add(&name("Beta"), kind::IGNORE)), result::PLAYER_ALREADY_IGNORED);
        assert!(friends.remove(1, &name("beta"), kind::IGNORE).is_empty());
        assert!(!friends.state().ignores.ignores(1, 2));
        // A rival first; accepting the friend invite makes it friend-and-rival.
        assert!(add(&identity(2), kind::RIVAL).is_empty());
        assert_eq!(result(&add(&identity(2), kind::RIVAL)), result::PLAYER_ALREADY_RIVAL);
        assert!(add(&identity(2), kind::FRIEND).is_empty());
        let invite_id = *friends.state().invites.keys().next().unwrap();
        assert!(friends.respond(2, invite_id, friendship_response::ACCEPT, now).is_empty());
        let state = friends.state();
        let types: Vec<(u64, u64, i32)> = state
            .friendships
            .values()
            .map(|f| (f.inviter.character_id, f.friend.character_id, f.friendship_type))
            .collect();
        assert_eq!(types, [(1, 2, i32::from(kind::FRIEND_AND_RIVAL))], "accepting once: only the inviter's side");
        assert!(state.invites.is_empty());
        drop(state);
        assert_eq!(result(&add(&identity(2), kind::FRIEND)), result::PLAYER_ALREADY_FRIEND);
    }

    #[test]
    fn invites_expire() {
        let friends = friends();
        let (_a, mut b) = (enter(&friends, 1, "Alpha", EXILE), enter(&friends, 2, "Beta", EXILE));
        let filter = filter();
        let long = "x".repeat(129);
        let refused = friends.add(1, &name("Beta"), kind::FRIEND, long, &filter, at(14, 9));
        assert_eq!(result(&refused), result::INVALID_INVITE_NOTE);
        let refused = friends.add(1, &name("Beta"), kind::FRIEND, "heck".into(), &filter, at(14, 9));
        assert_eq!(result(&refused), result::CONTAINS_PROFANITY);
        assert!(friends.add(1, &name("Beta"), kind::FRIEND, "Hello".into(), &filter, at(14, 9)).is_empty());
        let list = decode::<ServerFriendshipInviteList>(&inbox(&mut b)[0]);
        assert_eq!((list.invites[0].note.as_str(), list.invites[0].expiry_in_days), ("Hello", 7.0));
        // A week and a day later: too late, and the invite goes.
        let late = at(22, 10);
        assert_eq!(result(&friends.respond(2, 1, friendship_response::MUTUAL, late)), result::REQUEST_TIMED_OUT);
        assert_eq!(decode::<ServerFriendshipInviteRemove>(&inbox(&mut b)[0]).invite_id, 1);
        assert_eq!(result(&friends.respond(2, 1, friendship_response::MUTUAL, late)), result::REQUEST_NOT_FOUND);
        // An expired invite also goes when its recipient enters the game.
        assert!(friends.add(1, &name("Beta"), kind::FRIEND, String::new(), &filter, at(1, 9)).is_empty());
        friends.logout(2, at(14, 10));
        let mut b = enter(&friends, 2, "Beta", EXILE);
        assert!(inbox(&mut b).is_empty(), "nothing to remove: its list has none");
        assert!(friends.state().invites.is_empty());
    }

    #[test]
    fn friends_hear_of_levels_zones_and_departures() {
        let friends = friends();
        let (mut a, _b) = (enter(&friends, 1, "Alpha", EXILE), enter(&friends, 2, "Beta", EXILE));
        let filter = filter();
        friends.add(1, &name("Beta"), kind::FRIEND, String::new(), &filter, at(14, 9));
        friends.respond(2, 1, friendship_response::ACCEPT, at(14, 9));
        // Account friends too.
        friends.account_add(
            1,
            &AccountTarget::Character(Identity { realm_id: REALM, id: 2 }),
            String::new(),
            &filter,
            at(14, 9),
        );
        friends.account_respond(2, 1, true, at(14, 9));
        inbox(&mut a);

        friends.level(2, 11);
        let packets = inbox(&mut a);
        let level: ServerFriendshipLevelUpdate = decode(&packets[0]);
        assert_eq!((level.identity.id, level.level), (2, 11));
        let level: ServerFriendshipAccountCharacterLevelUpdate = decode(&packets[1]);
        assert_eq!((level.account_id, level.level), (20, 11));
        friends.zone(2, 42);
        let locations = friends.locations(1, &[Identity { realm_id: REALM, id: 2 }], &[1]);
        assert_eq!(decode::<ServerFriendshipLocationUpdate>(&locations[0]).locations.0, [(1, 42)]);
        let zones: ServerFriendshipAccountCharacterZoneChanged = decode(&locations[1]);
        assert_eq!((zones.zones[0].account_friend_id, zones.zones[0].world_zone_id), (1, 42));

        friends.logout(2, at(14, 12));
        let packets = inbox(&mut a);
        assert_eq!(packets.len(), 3);
        assert_eq!(decode::<ServerFriendshipLastOnlineUpdate>(&packets[0]).identity.id, 2);
        let update: ServerFriendshipAccountUpdate = decode(&packets[2]);
        assert_eq!((update.presence, update.characters.len()), (presence::INVISIBLE, 0));
        // Its level, zone and last time online stay; the information request tells how long ago.
        let state = friends.state();
        let beta = &state.characters[&2];
        assert_eq!((beta.level, beta.world_zone_id, beta.last_online), (Some(11.0), 42, Some(at(14, 12))));
        drop(state);
        let card = CharacterCard {
            id: 2,
            account_id: 20,
            name: "Beta".into(),
            level: 11,
            faction_id: EXILE,
            last_online: Some(at(12, 12)),
            ..Default::default()
        };
        let info = friends.player_info(
            request_type::RIVAL,
            Identity { realm_id: REALM, id: 2 },
            Some(card.clone()),
            at(14, 12),
        );
        let info = decode::<ServerPlayerInfoFullResponse>(&info);
        assert_eq!((info.is_last_logged_on_in_days_set, info.last_logged_in_days, info.level), (true, -2.0, 11));
        let info =
            friends.player_info(request_type::SOCIAL, Identity { realm_id: REALM, id: 2 }, Some(card), at(14, 12));
        assert_eq!(decode::<ServerPlayerInfoBasicResponse>(&info).base.name, "Beta");
    }

    #[test]
    fn account_friends_end_both_ways() {
        let friends = friends();
        let (mut a, mut b) = (enter(&friends, 1, "Alpha", EXILE), enter(&friends, 2, "Beta", DOMINION));
        let filter = filter();
        let by_email = |email: &str| AccountTarget::Email(email.into());
        assert_eq!(
            result(&friends.account_add(1, &by_email("nobody@x"), String::new(), &filter, at(14, 9))),
            result::PLAYER_NOT_FOUND
        );
        assert_eq!(
            result(&friends.account_add(1, &by_email("ALPHA@starcore.local"), String::new(), &filter, at(14, 9))),
            result::CANNOT_INVITE_SELF
        );
        // Factions do not matter between accounts.
        assert!(friends.account_add(1, &by_email("beta@starcore.local"), String::new(), &filter, at(14, 9)).is_empty());
        assert_eq!(
            result(&friends.account_add(1, &by_email("beta@starcore.local"), String::new(), &filter, at(14, 9))),
            result::PLAYER_QUEUED_REQUESTS
        );
        friends.account_respond(2, 1, true, at(14, 9));
        assert_eq!(friends.state().account_friendships.len(), 2);
        assert_eq!(
            result(&friends.account_add(2, &by_email("alpha@starcore.local"), String::new(), &filter, at(14, 9))),
            result::PLAYER_ALREADY_FRIEND
        );
        let long = "x".repeat(65);
        assert_eq!(result(&friends.account_note(1, 1, long, &filter)), result::INVALID_NOTE);
        assert_eq!(
            result(&friends.account_note(1, 2, "Hi".into(), &filter)),
            result::FRIENDSHIP_NOT_FOUND,
            "not its own"
        );
        inbox(&mut a);
        inbox(&mut b);
        friends.account_remove(2, 2);
        let removed = |rx: &mut mpsc::UnboundedReceiver<Mail>| {
            inbox(rx).iter().map(|p| decode::<ServerFriendshipAccountRemoved>(p).account_friend_id).collect::<Vec<_>>()
        };
        assert_eq!((removed(&mut a), removed(&mut b)), (vec![1], vec![2]));
        assert!(friends.state().account_friendships.is_empty());
        // Nicknames: 2 to 32 characters, no space, unique.
        assert_eq!(result(&friends.nickname(1, "A".into(), &filter)), result::INVALID_DISPLAY_NAME);
        assert_eq!(result(&friends.nickname(1, "Al pha".into(), &filter)), result::INVALID_DISPLAY_NAME);
        assert_eq!(friends.nickname(1, "Alpha".into(), &filter).len(), 1);
        assert_eq!(result(&friends.nickname(2, "ALPHA".into(), &filter)), result::NAME_UNAVAILABLE);
    }

    #[tokio::test]
    async fn the_database_keeps_this_realm_and_numbers_after_it() {
        let store = MemoryFriendStore::new();
        let account = |account_id, email: &str| FriendAccountRow {
            account_id,
            email: Some(email.into()),
            nickname: None,
            status: None,
            presence: presence::INVISIBLE,
            block_requests: false,
            invites_suspended: false,
            active_character: None,
            last_online: Some(at(1, 0)),
        };
        let character = |character_id, realm_id, account_id, name: &str| FriendCharacterRow {
            character: FriendCharacter { character_id, realm_id },
            realm_name: None,
            name: Some(name.into()),
            account_id,
            race: 1,
            class: 2,
            path: 3,
            faction: EXILE.into(),
            world_zone_id: 1,
            world_id: 870,
            last_online: Some(at(1, 0)),
            level: Some(5.0),
        };
        let key = |character_id, realm_id| FriendCharacter { character_id, realm_id };
        store.set(FriendRows {
            accounts: vec![account(10, "alpha@starcore.local"), account(20, "beta@starcore.local")],
            characters: vec![
                character(1, REALM, 10, "Alpha"),
                character(2, REALM, 20, "Beta"),
                character(2, 2, 20, "Beta"),
            ],
            friendships: vec![
                FriendshipRow { id: 5, inviter: key(1, REALM), friend: key(2, REALM), note: None, friendship_type: 1 },
                FriendshipRow { id: 9, inviter: key(1, REALM), friend: key(2, 2), note: None, friendship_type: 0 },
            ],
            ..Default::default()
        });
        let friends = friends();
        let ((friendships, account_friendships), writer) = friends.attach(store.snapshot(), store.clone());
        let writer = tokio::spawn(writer);
        assert_eq!((friendships, account_friendships), (1, 0), "the other realm's friendship stays in the database");
        assert!(friends.state().ignores.ignores(1, 2), "ignoring comes back");
        let _b = enter(&friends, 2, "Beta", EXILE);
        let _a = enter(&friends, 1, "Alpha", EXILE);
        let rival = || friends.add(1, &name("Beta"), kind::RIVAL, String::new(), &filter(), at(14, 9));
        assert_eq!(result(&rival()), result::PLAYER_ON_IGNORED);
        assert!(friends.remove(1, &identity(2), kind::IGNORE).is_empty());
        assert!(rival().is_empty());
        // A character the database does not know is learnt from its card, if its account is known.
        let card = |id, account_id| CharacterCard {
            id,
            account_id,
            name: format!("C{id}"),
            faction_id: EXILE,
            ..Default::default()
        };
        friends.learn(&card(7, 99));
        friends.learn(&card(8, 20));
        assert!(!friends.knows(&identity(7)) && friends.knows(&identity(8)));
        friends.flush().await;
        let rows = store.snapshot();
        let ids: Vec<(u64, i32)> = rows.friendships.iter().map(|f| (f.id, f.friendship_type)).collect();
        assert_eq!(ids, [(9, 0), (10, i32::from(kind::RIVAL))], "numbered after the database's");
        assert_eq!(rows.characters.iter().filter(|c| c.character.realm_id == REALM).count(), 3);
        friends.add(2, &name("Alpha"), kind::IGNORE, String::new(), &filter(), at(14, 9));
        friends.close();
        writer.await.unwrap();
        assert_eq!(store.snapshot().friendships.iter().map(|f| f.id).max(), Some(11), "written before the end");
    }
}
