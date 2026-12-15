//! In-memory stores, for tests and for running the servers without a database.

use crate::model::{
    Account, AccountData, BaseProperty, CharacterDetails, CharacterQuest, CharacterSummary, ChatChannelRow,
    ChatCharacter, ChatMemberRow, ChatWrite, DeletionBlockers, EquippedItem, LogoutSave, LootTables, NewCharacter,
    Realm, RealmMessageRow, StartLocation, Suspension, WorldEntity,
};
use crate::model::{CharacterCard, FriendAccountRow, FriendCharacter, FriendCharacterRow, FriendRows, FriendWrite};
use crate::model::{GroupCharacterRow, GroupRow, GroupRows, GroupWrite};
use crate::model::{GuildRow, GuildRows, GuildWrite};
use crate::model::{Letter, MailWrite};
use crate::rbac::{self, RoleDefinition, effective_permissions, permission, role};
use crate::{AuthStore, CharacterStore, ChatStore, DbError, FriendStore, GroupStore, GuildStore, WorldStore};
use chrono::NaiveDateTime;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

/// `Stat.Level`.
const STAT_LEVEL: u8 = 10;

#[derive(Debug)]
struct State {
    accounts: Vec<(Account, Vec<Suspension>)>,
    realms: Vec<Realm>,
    messages: Vec<RealmMessageRow>,
    roles: Vec<RoleDefinition>,
    known_permissions: BTreeSet<u32>,
    /// (account id, role id)
    account_roles: Vec<(u32, u32)>,
    /// (account id, permission id)
    account_permissions: Vec<(u32, u32)>,
    /// (account id, currency id, amount)
    currencies: Vec<(u32, u8, u64)>,
    /// (account id, entitlement id, amount)
    entitlements: Vec<(u32, u8, u32)>,
    /// (account id, entry)
    generic_unlocks: Vec<(u32, u32)>,
}

impl Default for State {
    /// NexusForever's seeded roles (no `role_permission` rows) and the permissions StarCore checks.
    fn default() -> Self {
        let roles = [
            (role::PLAYER, rbac::ROLE_INCLUSIVE),
            (role::GAME_MASTER, rbac::ROLE_INCLUSIVE),
            (role::ADMINISTRATOR, rbac::ROLE_EXCLUSIVE),
            (role::CONSOLE, rbac::ROLE_EXCLUSIVE),
            (role::WEB_SOCKET, rbac::ROLE_EXCLUSIVE),
        ]
        .into_iter()
        .map(|(id, flags)| RoleDefinition { id, flags, permissions: Vec::new() })
        .collect();
        Self {
            accounts: Vec::new(),
            realms: Vec::new(),
            messages: Vec::new(),
            roles,
            known_permissions: permission::ALL.into(),
            account_roles: Vec::new(),
            account_permissions: Vec::new(),
            currencies: Vec::new(),
            entitlements: Vec::new(),
            generic_unlocks: Vec::new(),
        }
    }
}

/// An auth database held in memory. Email comparisons ignore ASCII case, like MariaDB's `utf8mb4_general_ci`.
#[derive(Debug, Clone, Default)]
pub struct MemoryAuthStore {
    state: Arc<Mutex<State>>,
}

impl MemoryAuthStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Adds an account with the given salt and verifier (upper-case hex). Returns its id.
    pub fn add_account(&self, email: &str, salt: &str, verifier: &str) -> u32 {
        let mut state = self.state();
        let id = state.accounts.iter().map(|(a, _)| a.id).max().unwrap_or(0) + 1;
        state.accounts.push((
            Account {
                id,
                email: email.into(),
                salt: salt.into(),
                verifier: verifier.into(),
                game_token: String::new(),
                session_key: String::new(),
            },
            Vec::new(),
        ));
        id
    }

    pub fn add_suspension(&self, account_id: u32, suspension: Suspension) {
        let mut state = self.state();
        if let Some((_, suspensions)) = state.accounts.iter_mut().find(|(a, _)| a.id == account_id) {
            suspensions.push(suspension);
        }
    }

    pub fn add_realm(&self, realm: Realm) {
        self.state().realms.push(realm);
    }

    pub fn add_realm_message(&self, message: RealmMessageRow) {
        self.state().messages.push(message);
    }

    /// A copy of the account with this id.
    pub fn add_account_role(&self, account_id: u32, role: u32) {
        self.state().account_roles.push((account_id, role));
    }

    pub fn grant_permission(&self, account_id: u32, permission: u32) {
        self.state().account_permissions.push((account_id, permission));
    }

    pub fn set_currency(&self, account_id: u32, currency: u8, amount: u64) {
        let mut state = self.state();
        state.currencies.retain(|&(a, c, _)| (a, c) != (account_id, currency));
        state.currencies.push((account_id, currency, amount));
    }

    pub fn set_entitlement(&self, account_id: u32, entitlement: u8, amount: u32) {
        let mut state = self.state();
        state.entitlements.retain(|&(a, e, _)| (a, e) != (account_id, entitlement));
        state.entitlements.push((account_id, entitlement, amount));
    }

    pub fn add_generic_unlock(&self, account_id: u32, entry: u32) {
        self.state().generic_unlocks.push((account_id, entry));
    }

    pub fn account(&self, id: u32) -> Option<Account> {
        self.state().accounts.iter().find(|(a, _)| a.id == id).map(|(a, _)| a.clone())
    }

    fn find(&self, predicate: impl Fn(&Account) -> bool) -> Result<Option<(Account, Vec<Suspension>)>, DbError> {
        let state = self.state();
        let matches: Vec<_> = state.accounts.iter().filter(|(a, _)| predicate(a)).collect();
        match matches.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some((*one).clone())),
            _ => Err(DbError::Integrity("several accounts match".into())),
        }
    }

    fn update(&self, account_id: u32, change: impl FnOnce(&mut Account)) {
        if let Some((account, _)) = self.state().accounts.iter_mut().find(|(a, _)| a.id == account_id) {
            change(account);
        }
    }
}

impl AuthStore for MemoryAuthStore {
    async fn account_by_email(&self, email: &str) -> Result<Option<Account>, DbError> {
        Ok(self.find(|a| a.email.eq_ignore_ascii_case(email))?.map(|(a, _)| a))
    }

    async fn account_by_game_token(
        &self,
        email: &str,
        game_token: &str,
    ) -> Result<Option<(Account, Vec<Suspension>)>, DbError> {
        self.find(|a| a.email.eq_ignore_ascii_case(email) && a.game_token.eq_ignore_ascii_case(game_token))
    }

    async fn account_by_session_key(&self, email: &str, session_key: &str) -> Result<Option<Account>, DbError> {
        Ok(self
            .find(|a| a.email.eq_ignore_ascii_case(email) && a.session_key.eq_ignore_ascii_case(session_key))?
            .map(|(a, _)| a))
    }

    async fn set_game_token(&self, account_id: u32, game_token: &str) -> Result<(), DbError> {
        self.update(account_id, |a| a.game_token = game_token.into());
        Ok(())
    }

    async fn set_session_key(&self, account_id: u32, session_key: &str) -> Result<(), DbError> {
        self.update(account_id, |a| a.session_key = session_key.into());
        Ok(())
    }

    async fn realms(&self) -> Result<Vec<Realm>, DbError> {
        Ok(self.state().realms.clone())
    }

    async fn realm_messages(&self) -> Result<Vec<RealmMessageRow>, DbError> {
        Ok(self.state().messages.clone())
    }

    async fn account_data(&self, account_id: u32, default_role: u32) -> Result<AccountData, DbError> {
        let state = self.state();
        let mut role_ids: Vec<u32> =
            state.account_roles.iter().filter(|(a, _)| *a == account_id).map(|&(_, r)| r).collect();
        if role_ids.is_empty() {
            role_ids.push(default_role);
        }
        let roles: Vec<RoleDefinition> = state.roles.iter().filter(|r| role_ids.contains(&r.id)).cloned().collect();
        let own: Vec<u32> =
            state.account_permissions.iter().filter(|(a, _)| *a == account_id).map(|&(_, p)| p).collect();
        let mut currencies: Vec<(u8, u64)> =
            state.currencies.iter().filter(|(a, ..)| *a == account_id).map(|&(_, c, n)| (c, n)).collect();
        currencies.sort_unstable();
        let mut entitlements: Vec<(u8, u32)> =
            state.entitlements.iter().filter(|(a, ..)| *a == account_id).map(|&(_, e, n)| (e, n)).collect();
        entitlements.sort_unstable();
        let mut generic_unlocks: Vec<u32> =
            state.generic_unlocks.iter().filter(|(a, _)| *a == account_id).map(|&(_, e)| e).collect();
        generic_unlocks.sort_unstable();
        Ok(AccountData {
            currencies,
            entitlements,
            generic_unlocks,
            permissions: effective_permissions(&roles, &own, &state.known_permissions),
            roles: roles.iter().map(|r| r.id).collect(),
        })
    }

    async fn spend_currency(&self, account_id: u32, currency: u8, amount: u64) -> Result<bool, DbError> {
        let mut state = self.state();
        match state.currencies.iter_mut().find(|(a, c, _)| (*a, *c) == (account_id, currency)) {
            Some((_, _, held)) if *held >= amount => {
                *held -= amount;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    async fn create_account(&self, email: &str, salt: &str, verifier: &str, role: u32) -> Result<Option<u32>, DbError> {
        if self.find(|a| a.email.eq_ignore_ascii_case(email))?.is_some() {
            return Ok(None);
        }
        let id = self.add_account(email, salt, verifier);
        self.add_account_role(id, role);
        Ok(Some(id))
    }

    async fn delete_account(&self, email: &str) -> Result<bool, DbError> {
        let mut state = self.state();
        let Some(id) = state.accounts.iter().find(|(a, _)| a.email.eq_ignore_ascii_case(email)).map(|(a, _)| a.id)
        else {
            return Ok(false);
        };
        state.accounts.retain(|(a, _)| a.id != id);
        state.account_roles.retain(|&(a, _)| a != id);
        state.account_permissions.retain(|&(a, _)| a != id);
        state.currencies.retain(|&(a, ..)| a != id);
        state.entitlements.retain(|&(a, ..)| a != id);
        state.generic_unlocks.retain(|&(a, _)| a != id);
        Ok(true)
    }

    async fn role_permissions(&self, role: u32) -> Result<BTreeSet<u32>, DbError> {
        let state = self.state();
        let roles: Vec<RoleDefinition> = state.roles.iter().filter(|r| r.id == role).cloned().collect();
        Ok(effective_permissions(&roles, &[], &state.known_permissions))
    }
}

/// A character database held in memory.
#[derive(Debug, Clone, Default)]
pub struct MemoryCharacterStore {
    state: Arc<Mutex<CharacterState>>,
}

#[derive(Debug, Default)]
struct CharacterState {
    /// Characters, and their deletion time.
    characters: Vec<(CharacterSummary, Option<NaiveDateTime>)>,
    /// Characters written by `create_character`, by id.
    created: HashMap<u64, NewCharacter>,
    start_locations: Vec<StartLocation>,
    /// Deletion blockers by character id.
    blockers: HashMap<u64, DeletionBlockers>,
    max_item_id: u64,
    base_properties: Vec<BaseProperty>,
    /// Characters marked online.
    online: HashSet<u64>,
    /// The last logout save of each character.
    saves: HashMap<u64, LogoutSave>,
    /// The quests of each character, as its saves left them, by quest id.
    quests: HashMap<u64, BTreeMap<u16, CharacterQuest>>,
    /// The letters, by id.
    letters: BTreeMap<u64, Letter>,
    /// Whether mail changes fail, as when the database does not answer.
    mail_fails: bool,
}

impl CharacterState {
    /// Writes a character's progress, items, currencies and quests.
    fn save(&mut self, character_id: u64, save: &LogoutSave) {
        if let Some(character) = self.created.get_mut(&character_id) {
            character.total_xp = save.total_xp;
            match character.stats.iter_mut().find(|(stat, _)| *stat == STAT_LEVEL) {
                Some(level) => level.1 = save.level as f32,
                None => character.stats.push((STAT_LEVEL, save.level as f32)),
            }
            let items = &mut character.items;
            items.retain(|item| !save.items.deleted.contains(&item.id));
            for changed in &save.items.changed {
                if let Some(item) = items.iter_mut().find(|item| item.id == changed.id) {
                    *item = *changed;
                }
            }
            items.extend(save.items.created.iter().cloned());
        }
        let quests = self.quests.entry(character_id).or_default();
        for quest_id in &save.quests.deleted {
            quests.remove(quest_id);
        }
        for quest in &save.quests.saved {
            let kept = quests
                .entry(quest.quest_id)
                .or_insert_with(|| CharacterQuest { quest_id: quest.quest_id, ..Default::default() });
            // Objective rows are upserted one by one, as in the database.
            let mut objectives: BTreeMap<u8, u32> = kept.objectives.iter().copied().collect();
            objectives.extend(quest.objectives.iter().copied());
            *kept = CharacterQuest { objectives: objectives.into_iter().collect(), ..quest.clone() };
        }
        let max_item = save.items.created.iter().map(|i| i.id).max().unwrap_or(0);
        self.max_item_id = self.max_item_id.max(max_item);
        self.saves.insert(character_id, save.clone());
    }

    /// A letter, if it is addressed to this character.
    fn letter(&mut self, id: u64, recipient_id: u64) -> Result<&mut Letter, DbError> {
        self.letters
            .get_mut(&id)
            .filter(|letter| letter.recipient_id == recipient_id)
            .ok_or_else(|| DbError::Integrity(format!("letter {id} is not as it was: nothing written")))
    }

    fn write_mail(&mut self, sender: Option<u64>, write: &MailWrite) -> Result<(), DbError> {
        match write {
            MailWrite::Create(letter) => {
                if self.letters.contains_key(&letter.id) {
                    return Err(DbError::Integrity(format!("letter {} already exists", letter.id)));
                }
                for item in &letter.items {
                    self.max_item_id = self.max_item_id.max(item.id);
                    if let Some(character) = sender.and_then(|id| self.created.get_mut(&id)) {
                        character.items.retain(|owned| owned.id != item.id);
                    }
                }
                self.letters.insert(letter.id, letter.clone());
            }
            MailWrite::Update { id, recipient_id, flags, settled } => {
                let letter = self.letter(*id, *recipient_id)?;
                (letter.flags, letter.settled) = (*flags, *settled);
            }
            MailWrite::Return { from, letter } => {
                let kept = self.letter(letter.id, *from)?;
                let items = std::mem::take(&mut kept.items);
                *kept = Letter { items, ..letter.clone() };
            }
            MailWrite::Delete { id, recipient_id } => {
                if !self.letter(*id, *recipient_id)?.items.is_empty() {
                    return Err(DbError::Integrity(format!("letter {id} still has items")));
                }
                self.letters.remove(id);
            }
            MailWrite::TakeItem { id, recipient_id, item_id } => {
                let letter = self.letter(*id, *recipient_id)?;
                let Some(at) = letter.items.iter().position(|item| item.id == *item_id) else {
                    return Err(DbError::Integrity(format!("letter {id} does not have item {item_id}")));
                };
                let item = letter.items.remove(at);
                if let Some(character) = self.created.get_mut(recipient_id) {
                    character.items.push(item);
                }
            }
        }
        Ok(())
    }
}

impl MemoryCharacterStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> MutexGuard<'_, CharacterState> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Adds a character as is (its id must be unique).
    pub fn add_character(&self, character: CharacterSummary) {
        self.state().characters.push((character, None));
    }

    /// Marks a character deleted, as `deleteTime` does.
    pub fn mark_deleted(&self, id: u64) {
        for (character, deleted) in self.state().characters.iter_mut() {
            if character.id == id {
                *deleted = Some(NaiveDateTime::default());
            }
        }
    }

    pub fn add_start_location(&self, location: StartLocation) {
        self.state().start_locations.push(location);
    }

    pub fn set_deletion_blockers(&self, character_id: u64, blockers: DeletionBlockers) {
        self.state().blockers.insert(character_id, blockers);
    }

    /// A character as `create_character` received it.
    pub fn created(&self, id: u64) -> Option<NewCharacter> {
        self.state().created.get(&id).cloned()
    }

    /// When a character was deleted, if it was.
    pub fn delete_time(&self, id: u64) -> Option<NaiveDateTime> {
        self.state().characters.iter().find(|(c, _)| c.id == id).and_then(|(_, time)| *time)
    }

    pub fn add_base_property(&self, property: BaseProperty) {
        self.state().base_properties.push(property);
    }

    /// Whether a character is marked online.
    pub fn is_online(&self, id: u64) -> bool {
        self.state().online.contains(&id)
    }

    /// Every letter, by id.
    pub fn all_letters(&self) -> Vec<Letter> {
        self.state().letters.values().cloned().collect()
    }

    /// Adds a letter as if it had been sent before.
    pub fn add_letter(&self, letter: Letter) {
        self.state().letters.insert(letter.id, letter);
    }

    /// Makes the changes of the mail fail, or work again.
    pub fn set_mail_fails(&self, fails: bool) {
        self.state().mail_fails = fails;
    }

    /// The last save of a character, as it left the game or used the mail.
    pub fn logout_save(&self, id: u64) -> Option<LogoutSave> {
        self.state().saves.get(&id).cloned()
    }
}

/// What the character list reads back of a new character.
fn summary(c: &NewCharacter) -> CharacterSummary {
    let mut equipped: Vec<EquippedItem> = c
        .items
        .iter()
        .filter(|i| i.location == 0)
        .map(|i| EquippedItem { bag_index: i.bag_index, item_id: i.item_id })
        .collect();
    equipped.sort_by_key(|i| i.bag_index);
    let mut appearance = c.appearance.clone();
    appearance.sort_unstable();
    CharacterSummary {
        id: c.id,
        account_id: c.account_id,
        name: c.name.clone(),
        sex: c.sex,
        race: c.race,
        class: c.class,
        level: 0,
        faction_id: c.faction_id,
        active_path: c.active_path.into(),
        world_id: c.world_id,
        world_zone_id: 0,
        location: c.location,
        active_costume_index: -1,
        last_online: None,
        appearance,
        bones: c.bones.clone(),
        level_stat: c.stats.iter().find(|(stat, _)| *stat == STAT_LEVEL).map(|&(_, value)| value),
        equipped,
    }
}

impl MemoryCharacterStore {
    /// The first character that is not deleted and matches.
    fn card(&self, matches: impl Fn(&CharacterSummary) -> bool) -> Option<CharacterCard> {
        let state = self.state();
        let (c, _) =
            state.characters.iter().filter(|(c, deleted)| deleted.is_none() && matches(c)).min_by_key(|(c, _)| c.id)?;
        Some(CharacterCard {
            id: c.id,
            account_id: c.account_id,
            name: c.name.clone(),
            race: c.race,
            class: c.class,
            sex: c.sex,
            path: c.active_path as u8,
            faction_id: c.faction_id,
            level: c.level_stat.map_or(c.level, |value| value as u8),
            world_id: c.world_id,
            world_zone_id: c.world_zone_id,
            last_online: c.last_online,
        })
    }
}

impl CharacterStore for MemoryCharacterStore {
    /// Characters written by `create_character` only, with the row defaults of NexusForever's schema.
    async fn character_details(&self, account_id: u32, character_id: u64) -> Result<Option<CharacterDetails>, DbError> {
        let state = self.state();
        let deleted = state.characters.iter().any(|(c, time)| c.id == character_id && time.is_some());
        let Some(character) = state.created.get(&character_id).filter(|c| c.account_id == account_id && !deleted)
        else {
            return Ok(None);
        };
        let mut details =
            CharacterDetails { character: character.clone(), active_costume_index: -1, ..Default::default() };
        if let Some(save) = state.saves.get(&character_id) {
            details.character.world_id = save.position.world_id;
            details.character.location = save.position.location;
            details.rotation = save.position.rotation;
            details.world_zone_id = save.position.world_zone_id;
            details.time_played_total = save.time_played_total;
            details.time_played_level = save.time_played_level;
            details.rest_bonus_xp = save.rest_bonus_xp;
            details.last_online = Some(save.last_online);
            details.currencies = save.currencies.clone();
        }
        details.quests = state.quests.get(&character_id).map(|q| q.values().cloned().collect()).unwrap_or_default();
        Ok(Some(details))
    }

    async fn characters(&self, account_id: u32) -> Result<Vec<CharacterSummary>, DbError> {
        let mut characters: Vec<CharacterSummary> = self
            .state()
            .characters
            .iter()
            .filter(|(c, deleted)| c.account_id == account_id && deleted.is_none())
            .map(|(c, _)| c.clone())
            .collect();
        characters.sort_by_key(|c| c.id);
        Ok(characters)
    }

    async fn max_ids(&self) -> Result<(u64, u64), DbError> {
        let state = self.state();
        Ok((state.characters.iter().map(|(c, _)| c.id).max().unwrap_or(0), state.max_item_id))
    }

    async fn start_locations(&self) -> Result<Vec<StartLocation>, DbError> {
        Ok(self.state().start_locations.clone())
    }

    async fn character_count(&self, account_id: u32) -> Result<u32, DbError> {
        Ok(self.characters(account_id).await?.len() as u32)
    }

    async fn name_exists(&self, name: &str) -> Result<bool, DbError> {
        // Like StarHome's case-insensitive collation.
        let name = name.to_lowercase();
        Ok(self.state().characters.iter().any(|(c, deleted)| deleted.is_none() && c.name.to_lowercase() == name))
    }

    async fn character_card(&self, character_id: u64) -> Result<Option<CharacterCard>, DbError> {
        Ok(self.card(|c| c.id == character_id))
    }

    async fn character_card_by_name(&self, name: &str) -> Result<Option<CharacterCard>, DbError> {
        // Like StarHome's case-insensitive collation.
        let name = name.to_lowercase();
        Ok(self.card(|c| c.name.to_lowercase() == name))
    }

    async fn create_character(&self, character: &NewCharacter) -> Result<(), DbError> {
        let mut state = self.state();
        if state.characters.iter().any(|(c, _)| c.id == character.id) {
            return Err(DbError::Integrity(format!("character {} already exists", character.id)));
        }
        let max_item = character.items.iter().map(|i| i.id).max().unwrap_or(0);
        state.max_item_id = state.max_item_id.max(max_item);
        state.characters.push((summary(character), None));
        state.created.insert(character.id, character.clone());
        Ok(())
    }

    async fn deletion_blockers(&self, account_id: u32, character_id: u64) -> Result<Option<DeletionBlockers>, DbError> {
        let state = self.state();
        let owned = state
            .characters
            .iter()
            .any(|(c, deleted)| c.id == character_id && c.account_id == account_id && deleted.is_none());
        let mail = state.letters.values().any(|l| l.recipient_id == character_id && !l.items.is_empty());
        Ok(owned.then(|| {
            let blockers = state.blockers.get(&character_id).copied().unwrap_or_default();
            DeletionBlockers { mail_with_attachments: blockers.mail_with_attachments || mail, ..blockers }
        }))
    }

    async fn delete_character(
        &self,
        account_id: u32,
        character_id: u64,
        delete_time: NaiveDateTime,
    ) -> Result<bool, DbError> {
        let mut state = self.state();
        let found = state
            .characters
            .iter_mut()
            .find(|(c, deleted)| c.id == character_id && c.account_id == account_id && deleted.is_none());
        Ok(found.map(|(_, deleted)| *deleted = Some(delete_time)).is_some())
    }

    async fn base_properties(&self) -> Result<Vec<BaseProperty>, DbError> {
        Ok(self.state().base_properties.clone())
    }

    async fn set_online(&self, character_id: u64) -> Result<(), DbError> {
        self.state().online.insert(character_id);
        Ok(())
    }

    async fn save_logout(&self, character_id: u64, save: &LogoutSave) -> Result<(), DbError> {
        let mut state = self.state();
        state.online.remove(&character_id);
        state.save(character_id, save);
        Ok(())
    }

    async fn max_mail_id(&self) -> Result<u64, DbError> {
        Ok(self.state().letters.keys().next_back().copied().unwrap_or(0))
    }

    async fn letters(&self, recipient_id: u64) -> Result<Vec<Letter>, DbError> {
        Ok(self.state().letters.values().filter(|letter| letter.recipient_id == recipient_id).cloned().collect())
    }

    async fn expired_letters(&self, before: NaiveDateTime, after_id: u64) -> Result<Vec<Letter>, DbError> {
        let state = self.state();
        let there = |id| state.characters.iter().any(|(c, deleted)| c.id == id && deleted.is_none());
        let expired = |letter: &&Letter| {
            let hours = [0, 1, 24].get(usize::from(letter.delivery_speed)).copied().unwrap_or(0);
            let full =
                !letter.items.is_empty() || (letter.currency_amount > 0 && !letter.cash_on_delivery && !letter.settled);
            let over = if full {
                letter.flags & 0x08 == 0 && letter.sender_type == 0 && there(letter.sender_id)
            } else {
                letter.flags & 0x02 != 0
            };
            over && letter.flags & 0x20 == 0 && letter.create_time + chrono::Duration::hours(hours) < before
        };
        Ok(state.letters.range(after_id + 1..).map(|(_, letter)| letter).filter(expired).take(200).cloned().collect())
    }

    async fn save_mail(&self, character: Option<(u64, &LogoutSave)>, writes: &[MailWrite]) -> Result<(), DbError> {
        let mut state = self.state();
        if state.mail_fails {
            return Err(DbError::Integrity("the mail cannot be written".into()));
        }
        // All or nothing.
        let before = (state.letters.clone(), state.created.clone(), state.max_item_id);
        for write in writes {
            if let Err(error) = state.write_mail(character.map(|(id, _)| id), write) {
                (state.letters, state.created, state.max_item_id) = before;
                return Err(error);
            }
        }
        if let Some((id, save)) = character {
            state.save(id, save);
        }
        Ok(())
    }
}

/// A character of the chat database in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryChatCharacter {
    pub name: String,
    pub realm_name: String,
    pub faction: u32,
    pub online: bool,
}

#[derive(Debug, Default)]
struct ChatTables {
    channels: Vec<ChatChannelRow>,
    characters: HashMap<ChatCharacter, MemoryChatCharacter>,
}

/// The chat database in memory, for tests: it applies the writes like the MariaDB one, foreign keys included.
#[derive(Debug, Clone, Default)]
pub struct MemoryChatStore {
    tables: Arc<Mutex<ChatTables>>,
}

impl MemoryChatStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn tables(&self) -> MutexGuard<'_, ChatTables> {
        self.tables.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The channels as stored, by id.
    pub fn channels(&self) -> Vec<ChatChannelRow> {
        let mut channels = self.tables().channels.clone();
        channels.sort_by_key(|c| c.chat_id);
        channels
    }

    /// A character as stored.
    pub fn character(&self, character: ChatCharacter) -> Option<MemoryChatCharacter> {
        self.tables().characters.get(&character).cloned()
    }

    /// Adds a channel as if a previous run had made it.
    pub fn add_channel(&self, channel: ChatChannelRow) {
        self.tables().channels.push(channel);
    }
}

impl ChatStore for MemoryChatStore {
    async fn chat_channels(&self) -> Result<Vec<ChatChannelRow>, DbError> {
        let tables = self.tables();
        let mut channels = tables.channels.clone();
        channels.sort_by_key(|c| c.chat_id);
        for channel in &mut channels {
            channel.members.sort_by_key(|m| m.character);
            for member in &mut channel.members {
                member.name = tables.characters.get(&member.character).map(|c| c.name.clone()).unwrap_or_default();
            }
        }
        Ok(channels)
    }

    async fn realm_offline(&self, realm_id: u16) -> Result<(), DbError> {
        for (key, character) in &mut self.tables().characters {
            if key.realm_id == realm_id {
                character.online = false;
            }
        }
        Ok(())
    }

    async fn write(&self, write: &ChatWrite) -> Result<(), DbError> {
        let mut tables = self.tables();
        let integrity = |what: &str| Err(DbError::Integrity(what.into()));
        let find = |tables: &mut ChatTables, chat_id: u64| tables.channels.iter().position(|c| c.chat_id == chat_id);
        match write.clone() {
            ChatWrite::Character { character, name, realm_name, faction, online } => {
                tables.characters.insert(character, MemoryChatCharacter { name, realm_name, faction, online });
            }
            ChatWrite::Offline { character } => {
                if let Some(c) = tables.characters.get_mut(&character) {
                    c.online = false;
                }
            }
            ChatWrite::CreateChannel { chat_id, channel_type, name, password, reference } => {
                if find(&mut tables, chat_id).is_some() {
                    return integrity("duplicate chat channel id");
                }
                let same_name = |c: &ChatChannelRow| {
                    c.channel_type == channel_type
                        && name.is_some()
                        && c.name.as_deref().map(str::to_lowercase) == name.as_deref().map(str::to_lowercase)
                };
                if tables.channels.iter().any(same_name) {
                    return integrity("duplicate chat channel name");
                }
                let channel = ChatChannelRow {
                    chat_id,
                    channel_type,
                    name,
                    password,
                    reference,
                    owner: None,
                    members: Vec::new(),
                };
                tables.channels.push(channel);
            }
            ChatWrite::DeleteChannel { chat_id } => tables.channels.retain(|c| c.chat_id != chat_id),
            ChatWrite::AddMember { chat_id, character, flags } => {
                if !tables.characters.contains_key(&character) {
                    return integrity("chat member without a character row");
                }
                let Some(at) = find(&mut tables, chat_id) else { return integrity("member of no chat channel") };
                let channel = &mut tables.channels[at];
                if channel.members.iter().any(|m| m.character == character) {
                    return integrity("duplicate chat channel member");
                }
                channel.members.push(ChatMemberRow { character, flags, name: String::new() });
            }
            ChatWrite::RemoveMember { chat_id, character } => {
                if let Some(at) = find(&mut tables, chat_id) {
                    let channel = &mut tables.channels[at];
                    channel.members.retain(|m| m.character != character);
                    if channel.owner == Some(character) {
                        channel.owner = None;
                    }
                }
            }
            ChatWrite::SetFlags { chat_id, character, flags } => {
                let member = find(&mut tables, chat_id)
                    .and_then(|at| tables.channels[at].members.iter_mut().find(|m| m.character == character));
                if let Some(member) = member {
                    member.flags = flags;
                }
            }
            ChatWrite::SetOwner { chat_id, owner } => {
                let Some(at) = find(&mut tables, chat_id) else { return Ok(()) };
                let channel = &mut tables.channels[at];
                if owner.is_some_and(|o| !channel.members.iter().any(|m| m.character == o)) {
                    return integrity("chat channel owner is not a member");
                }
                channel.owner = owner;
            }
            ChatWrite::SetPassword { chat_id, password } => {
                if let Some(at) = find(&mut tables, chat_id) {
                    tables.channels[at].password = password;
                }
            }
        }
        Ok(())
    }
}

/// The friendship database in memory, for tests: it applies the writes like the MariaDB one, foreign keys included.
#[derive(Debug, Clone, Default)]
pub struct MemoryFriendStore {
    rows: Arc<Mutex<FriendRows>>,
}

impl MemoryFriendStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn rows(&self) -> MutexGuard<'_, FriendRows> {
        self.rows.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Everything as stored.
    pub fn snapshot(&self) -> FriendRows {
        self.rows().clone()
    }

    /// Replaces everything, as if a previous run had written it.
    pub fn set(&self, rows: FriendRows) {
        *self.rows() = rows;
    }
}

impl FriendStore for MemoryFriendStore {
    async fn friend_rows(&self) -> Result<FriendRows, DbError> {
        Ok(self.rows().clone())
    }

    async fn write(&self, write: &FriendWrite) -> Result<(), DbError> {
        let mut rows = self.rows();
        let integrity = |what: String| Err(DbError::Integrity(what));
        let has_account = |rows: &FriendRows, id: u32| rows.accounts.iter().any(|a| a.account_id == id);
        let has_character = |rows: &FriendRows, c: FriendCharacter| rows.characters.iter().any(|r| r.character == c);
        match write.clone() {
            FriendWrite::Account(account) => {
                let duplicate = |other: &FriendAccountRow| {
                    other.account_id != account.account_id
                        && ((account.email.is_some() && other.email == account.email)
                            || (account.nickname.is_some() && other.nickname == account.nickname)
                            || (account.active_character.is_some()
                                && other.active_character == account.active_character))
                };
                if rows.accounts.iter().any(duplicate) {
                    return integrity(format!("account {} duplicates a unique key", account.account_id));
                }
                match rows.accounts.iter_mut().find(|a| a.account_id == account.account_id) {
                    Some(row) => *row = account,
                    None => rows.accounts.push(account),
                }
            }
            FriendWrite::Character(character) => {
                if !has_account(&rows, character.account_id) {
                    return integrity(format!("character {:?} without its account", character.character));
                }
                match rows.characters.iter_mut().find(|c| c.character == character.character) {
                    // The level stays when the write has none.
                    Some(row) => *row = FriendCharacterRow { level: character.level.or(row.level), ..character },
                    None => rows.characters.push(character),
                }
            }
            FriendWrite::AddFriendship(friendship) => {
                if !has_character(&rows, friendship.inviter) || !has_character(&rows, friendship.friend) {
                    return integrity(format!("friendship {} without its characters", friendship.id));
                }
                if rows.friendships.iter().any(|f| f.id == friendship.id) {
                    return integrity(format!("friendship {} already exists", friendship.id));
                }
                rows.friendships.push(friendship);
            }
            FriendWrite::SetFriendship { id, note, friendship_type } => {
                if let Some(f) = rows.friendships.iter_mut().find(|f| f.id == id) {
                    f.note = note;
                    f.friendship_type = friendship_type;
                }
            }
            FriendWrite::RemoveFriendship { id } => rows.friendships.retain(|f| f.id != id),
            FriendWrite::AddInvite(invite) => {
                if !has_character(&rows, invite.inviter) || !has_character(&rows, invite.invitee) {
                    return integrity(format!("friend invite {} without its characters", invite.id));
                }
                if rows.invites.iter().any(|i| i.id == invite.id) {
                    return integrity(format!("friend invite {} already exists", invite.id));
                }
                rows.invites.push(invite);
            }
            FriendWrite::SeenInvite { id } => {
                if let Some(i) = rows.invites.iter_mut().find(|i| i.id == id) {
                    i.seen = true;
                }
            }
            FriendWrite::RemoveInvite { id } => rows.invites.retain(|i| i.id != id),
            FriendWrite::AddAccountFriendship(friendship) => {
                if !has_account(&rows, friendship.inviter) || !has_account(&rows, friendship.invitee) {
                    return integrity(format!("account friendship {} without its accounts", friendship.id));
                }
                if rows.account_friendships.iter().any(|f| f.id == friendship.id) {
                    return integrity(format!("account friendship {} already exists", friendship.id));
                }
                rows.account_friendships.push(friendship);
            }
            FriendWrite::SetAccountFriendshipNote { id, note } => {
                if let Some(f) = rows.account_friendships.iter_mut().find(|f| f.id == id) {
                    f.note = note;
                }
            }
            FriendWrite::RemoveAccountFriendship { id } => rows.account_friendships.retain(|f| f.id != id),
            FriendWrite::AddAccountInvite(invite) => {
                if !has_account(&rows, invite.inviter) || !has_account(&rows, invite.invitee) {
                    return integrity(format!("account invite {} without its accounts", invite.id));
                }
                if rows.account_invites.iter().any(|i| i.id == invite.id) {
                    return integrity(format!("account invite {} already exists", invite.id));
                }
                rows.account_invites.push(invite);
            }
            FriendWrite::SeenAccountInvite { id } => {
                if let Some(i) = rows.account_invites.iter_mut().find(|i| i.id == id) {
                    i.seen = true;
                }
            }
            FriendWrite::RemoveAccountInvite { id } => rows.account_invites.retain(|i| i.id != id),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lookups_ignore_email_case() {
        let store = MemoryAuthStore::new();
        let id = store.add_account("player@example.com", "00", "11");
        store.set_game_token(id, "ABCDEF").await.unwrap();
        assert_eq!(store.account_by_email("Player@Example.COM").await.unwrap().unwrap().id, id);
        let (account, suspensions) =
            store.account_by_game_token("PLAYER@example.com", "abcdef").await.unwrap().unwrap();
        assert_eq!(account.id, id);
        assert!(suspensions.is_empty());
        assert!(store.account_by_game_token("player@example.com", "ABCDEE").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn duplicate_emails_are_an_integrity_error() {
        let store = MemoryAuthStore::new();
        store.add_account("twin@example.com", "00", "11");
        store.add_account("TWIN@example.com", "00", "11");
        assert!(matches!(store.account_by_email("twin@example.com").await, Err(DbError::Integrity(_))));
    }
}

/// The world database in memory, for tests.
#[derive(Debug, Clone, Default)]
pub struct MemoryWorldStore {
    entities: Arc<Mutex<Vec<WorldEntity>>>,
    loot: Arc<Mutex<LootTables>>,
}

impl MemoryWorldStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_entity(&self, entity: WorldEntity) {
        self.entities.lock().unwrap_or_else(|p| p.into_inner()).push(entity);
    }

    pub fn set_loot(&self, loot: LootTables) {
        *self.loot.lock().unwrap_or_else(|p| p.into_inner()) = loot;
    }
}

impl WorldStore for MemoryWorldStore {
    async fn entities(&self, world_id: u16) -> Result<Vec<WorldEntity>, DbError> {
        let mut entities: Vec<WorldEntity> = self
            .entities
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter(|e| e.world == world_id)
            .cloned()
            .collect();
        entities.sort_by_key(|e| e.id);
        Ok(entities)
    }

    async fn loot(&self) -> Result<LootTables, DbError> {
        Ok(self.loot.lock().unwrap_or_else(|p| p.into_inner()).clone())
    }
}

/// The group database in memory, for tests: it applies the writes like the MariaDB one, keys included.
#[derive(Debug, Clone, Default)]
pub struct MemoryGroupStore {
    rows: Arc<Mutex<GroupRows>>,
}

impl MemoryGroupStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn rows(&self) -> MutexGuard<'_, GroupRows> {
        self.rows.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Everything as stored.
    pub fn snapshot(&self) -> GroupRows {
        self.rows().clone()
    }

    /// Replaces everything, as if a previous run had written it.
    pub fn set(&self, rows: GroupRows) {
        *self.rows() = rows;
    }
}

/// Sets the values of `incoming` in `values`, keeping the others.
fn merge_values(values: &mut Vec<(u8, f32)>, incoming: Vec<(u8, f32)>) {
    for (key, value) in incoming {
        match values.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = value,
            None => values.push((key, value)),
        }
    }
}

impl GroupStore for MemoryGroupStore {
    async fn group_rows(&self) -> Result<GroupRows, DbError> {
        Ok(self.rows().clone())
    }

    async fn write(&self, write: &GroupWrite) -> Result<(), DbError> {
        let mut rows = self.rows();
        let integrity = |what: String| Err(DbError::Integrity(what));
        match write.clone() {
            GroupWrite::Character(character) => {
                match rows.characters.iter_mut().find(|c| c.character == character.character) {
                    Some(row) => {
                        let (stats, properties) = (std::mem::take(&mut row.stats), std::mem::take(&mut row.properties));
                        *row = GroupCharacterRow { stats, properties, ..character.clone() };
                        merge_values(&mut row.stats, character.stats);
                        merge_values(&mut row.properties, character.properties);
                    }
                    None => rows.characters.push(character),
                }
            }
            GroupWrite::AddGroup(settings) => {
                if rows.groups.iter().any(|g| g.settings.group_id == settings.group_id) {
                    return integrity(format!("group {} exists", settings.group_id));
                }
                rows.groups.push(GroupRow { settings, ..Default::default() });
            }
            GroupWrite::SetGroup(settings) => {
                if let Some(group) = rows.groups.iter_mut().find(|g| g.settings.group_id == settings.group_id) {
                    group.settings = settings;
                }
            }
            GroupWrite::RemoveGroup { group_id } => rows.groups.retain(|g| g.settings.group_id != group_id),
            GroupWrite::AddMember { group_id, member } => {
                if !rows.characters.iter().any(|c| c.character == member.character) {
                    return integrity(format!("member {:?} without its character", member.character));
                }
                if rows.groups.iter().any(|g| g.members.iter().any(|m| m.character == member.character)) {
                    return integrity(format!("{:?} is in a group already", member.character));
                }
                let Some(group) = rows.groups.iter_mut().find(|g| g.settings.group_id == group_id) else {
                    return integrity(format!("member of a missing group {group_id}"));
                };
                if group.members.iter().any(|m| m.index == member.index) {
                    return integrity(format!("group {group_id} has a member at {} already", member.index));
                }
                group.members.push(member);
            }
            GroupWrite::SetMemberFlags { group_id, character, flags } => {
                let group = rows.groups.iter_mut().find(|g| g.settings.group_id == group_id);
                if let Some(member) = group.and_then(|g| g.members.iter_mut().find(|m| m.character == character)) {
                    member.flags = flags;
                }
            }
            GroupWrite::RemoveMember { group_id, character } => {
                if let Some(group) = rows.groups.iter_mut().find(|g| g.settings.group_id == group_id) {
                    group.members.retain(|m| m.character != character);
                    if group.leader == Some(character) {
                        group.leader = None;
                    }
                }
            }
            GroupWrite::SetLeader { group_id, leader } => {
                let group = rows.groups.iter_mut().find(|g| g.settings.group_id == group_id);
                match group {
                    Some(group) if group.members.iter().any(|m| m.character == leader) => group.leader = Some(leader),
                    _ => return integrity(format!("leader {leader:?} is no member of group {group_id}")),
                }
            }
            GroupWrite::SetMarker { group_id, marker, unit_id } => {
                let Some(group) = rows.groups.iter_mut().find(|g| g.settings.group_id == group_id) else {
                    return integrity(format!("marker of a missing group {group_id}"));
                };
                if group.markers.iter().any(|&(m, unit)| m != marker && unit == unit_id) {
                    return integrity(format!("unit {unit_id} of group {group_id} has a marker already"));
                }
                match group.markers.iter_mut().find(|(m, _)| *m == marker) {
                    Some(entry) => entry.1 = unit_id,
                    None => group.markers.push((marker, unit_id)),
                }
            }
            GroupWrite::RemoveMarker { group_id, marker } => {
                if let Some(group) = rows.groups.iter_mut().find(|g| g.settings.group_id == group_id) {
                    group.markers.retain(|&(m, _)| m != marker);
                }
            }
        }
        Ok(())
    }
}

/// The guilds of the character database in memory, for tests: it applies the writes like the MariaDB one, keys
/// included. A deleted guild leaves the live ones; its id stays in use.
#[derive(Debug, Clone, Default)]
pub struct MemoryGuildStore {
    state: Arc<Mutex<GuildState>>,
}

#[derive(Debug, Default)]
struct GuildState {
    rows: GuildRows,
    /// The deleted guilds, and when.
    deleted: Vec<(GuildRow, NaiveDateTime)>,
    /// `character.flags` as written, by character id.
    flags: HashMap<u64, u32>,
}

impl MemoryGuildStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> MutexGuard<'_, GuildState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Everything as stored.
    pub fn snapshot(&self) -> GuildRows {
        self.state().rows.clone()
    }

    /// Replaces everything, as if a previous run had written it.
    pub fn set(&self, rows: GuildRows) {
        self.state().rows = rows;
    }

    /// The deleted guilds, and when.
    pub fn deleted(&self) -> Vec<(GuildRow, NaiveDateTime)> {
        self.state().deleted.clone()
    }

    /// A character's flags, if any were written.
    pub fn character_flags(&self, character_id: u64) -> Option<u32> {
        self.state().flags.get(&character_id).copied()
    }
}

impl GuildStore for MemoryGuildStore {
    async fn guild_rows(&self) -> Result<GuildRows, DbError> {
        Ok(self.state().rows.clone())
    }

    async fn write(&self, write: &GuildWrite) -> Result<(), DbError> {
        let mut state = self.state();
        let state = &mut *state;
        let rows = &mut state.rows;
        let integrity = |what: String| Err(DbError::Integrity(what));
        let guild = |rows: &mut GuildRows, id: u64| rows.guilds.iter_mut().position(|g| g.id == id);
        match write.clone() {
            GuildWrite::AddGuild(new) => {
                if rows.guilds.iter().any(|g| g.id == new.id) || state.deleted.iter().any(|(g, _)| g.id == new.id) {
                    return integrity(format!("guild {} exists", new.id));
                }
                rows.max_guild_id = rows.max_guild_id.max(new.id);
                let at = rows.guilds.partition_point(|g| g.id < new.id);
                rows.guilds.insert(at, new);
            }
            GuildWrite::DeleteGuild { id, delete_time } => {
                if let Some(i) = guild(rows, id) {
                    state.deleted.push((rows.guilds.remove(i), delete_time));
                }
            }
            GuildWrite::SetLeader { id, leader_id } => {
                if let Some(i) = guild(rows, id) {
                    rows.guilds[i].leader_id = Some(leader_id);
                }
            }
            GuildWrite::SetFlags { id, flags } => {
                if let Some(i) = guild(rows, id) {
                    rows.guilds[i].flags = flags;
                }
            }
            GuildWrite::SetMessageOfTheDay { id, message } => {
                if let Some(data) = guild(rows, id).and_then(|i| rows.guilds[i].data.as_mut()) {
                    data.message_of_the_day = message;
                }
            }
            GuildWrite::SetAdditionalInfo { id, info } => {
                if let Some(data) = guild(rows, id).and_then(|i| rows.guilds[i].data.as_mut()) {
                    data.additional_info = info;
                }
            }
            GuildWrite::SetRank { id, rank } => {
                let Some(i) = guild(rows, id) else { return integrity(format!("rank of a missing guild {id}")) };
                let ranks = &mut rows.guilds[i].ranks;
                match ranks.iter_mut().find(|r| r.index == rank.index) {
                    Some(row) => *row = rank,
                    None => {
                        let at = ranks.partition_point(|r| r.index < rank.index);
                        ranks.insert(at, rank);
                    }
                }
            }
            GuildWrite::RemoveRank { id, index } => {
                if let Some(i) = guild(rows, id) {
                    rows.guilds[i].ranks.retain(|r| r.index != index);
                }
            }
            GuildWrite::SetMember { id, member } => {
                let Some(i) = guild(rows, id) else { return integrity(format!("member of a missing guild {id}")) };
                let members = &mut rows.guilds[i].members;
                match members.iter_mut().find(|m| m.character_id == member.character_id) {
                    Some(row) => *row = member,
                    None => {
                        let at = members.partition_point(|m| m.character_id < member.character_id);
                        members.insert(at, member);
                    }
                }
            }
            GuildWrite::RemoveMember { id, character_id } => {
                if let Some(i) = guild(rows, id) {
                    rows.guilds[i].members.retain(|m| m.character_id != character_id);
                }
            }
            GuildWrite::SetAffiliation { character_id, guild_id } => {
                if let Some(character) = rows.characters.iter_mut().find(|c| c.character_id == character_id) {
                    character.guild_affiliation = guild_id;
                }
            }
            GuildWrite::SetCharacterFlags { character_id, flags } => {
                state.flags.insert(character_id, flags);
            }
        }
        Ok(())
    }
}
