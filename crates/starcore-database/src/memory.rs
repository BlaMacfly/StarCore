//! In-memory stores, for tests and for running the servers without a database.

use crate::model::{Account, AccountData, CharacterSummary, Realm, RealmMessageRow, Suspension};
use crate::rbac::{self, RoleDefinition, effective_permissions, permission, role};
use crate::{AuthStore, CharacterStore, DbError};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard};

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
            known_permissions: [permission::SIGNATURE, permission::GM_FLAG].into(),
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
        })
    }
}

/// A character database held in memory.
#[derive(Debug, Clone, Default)]
pub struct MemoryCharacterStore {
    /// Characters, and whether they are deleted.
    characters: Arc<Mutex<Vec<(CharacterSummary, bool)>>>,
}

impl MemoryCharacterStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn characters_mut(&self) -> MutexGuard<'_, Vec<(CharacterSummary, bool)>> {
        self.characters.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Adds a character as is (its id must be unique).
    pub fn add_character(&self, character: CharacterSummary) {
        self.characters_mut().push((character, false));
    }

    /// Marks a character deleted, as `deleteTime` does.
    pub fn mark_deleted(&self, id: u64) {
        for (character, deleted) in self.characters_mut().iter_mut() {
            if character.id == id {
                *deleted = true;
            }
        }
    }
}

impl CharacterStore for MemoryCharacterStore {
    async fn characters(&self, account_id: u32) -> Result<Vec<CharacterSummary>, DbError> {
        let mut characters: Vec<CharacterSummary> = self
            .characters_mut()
            .iter()
            .filter(|(c, deleted)| c.account_id == account_id && !deleted)
            .map(|(c, _)| c.clone())
            .collect();
        characters.sort_by_key(|c| c.id);
        Ok(characters)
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
