//! In-memory [`AuthStore`], for tests and for running the login servers without a database.

use crate::model::{Account, Realm, RealmMessageRow, Suspension};
use crate::{AuthStore, DbError};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Debug, Default)]
struct State {
    accounts: Vec<(Account, Vec<Suspension>)>,
    realms: Vec<Realm>,
    messages: Vec<RealmMessageRow>,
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
