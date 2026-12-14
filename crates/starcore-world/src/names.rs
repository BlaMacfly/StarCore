//! Character name checks (NexusForever's `TextFilterManager`, as `ClientCharacterCreateHandler` uses it).
//!
//! A name is two parts separated by exactly one space ("First Last"): 5 to 31 characters in all, each part 1 to 29.
//! It must not contain any English word of `WordFilter` (NexusForever filters every name with the English list, the
//! strict class, which takes the words of every class).

use starcore_data::{DataError, GameTable};
use std::path::Path;

/// `Language.English`.
const ENGLISH: u32 = 1;
/// `TextFilterClass.Strict`.
const STRICT: u32 = 0;

/// `UserText.CharacterName`: at most 31 characters, at least 5, exactly one space.
const NAME_MAX: usize = 31;
const NAME_MIN: usize = 5;
/// `UserText.CharacterNamePart`: at most 29 characters, at least 1, no space.
const PART_MAX: usize = 29;
const PART_MIN: usize = 1;
/// `UserText.Chat`: 1 to 500 characters.
const CHAT_MAX: usize = 500;
const CHAT_MIN: usize = 1;
/// `UserText.ChatCustomChannelName`: 1 to 20 characters, no space.
const CHANNEL_NAME_MAX: usize = 20;
/// `UserText.ChatCustomChannelPassword`: at most 20 characters.
const CHANNEL_PASSWORD_MAX: usize = 20;

#[derive(Debug, Clone, Default)]
pub struct NameFilter {
    /// Lower-case English filter words.
    words: Vec<String>,
    /// NexusForever rejects every name when no English word has the strict class (its lookup finds no list).
    strict_list: bool,
}

impl NameFilter {
    pub fn load(tbl_dir: &Path) -> Result<Self, DataError> {
        let table = GameTable::open(&tbl_dir.join("WordFilter.tbl"))?;
        let (filter, class, language) = (
            table.column::<String>("filter")?,
            table.column::<u32>("userTextFilterClassEnum")?,
            table.column("languageId")?,
        );
        let rows: Vec<(String, u32)> = table
            .rows()
            .filter(|row| row.get::<u32>(language) == ENGLISH)
            .map(|row| (row.get(filter), row.get(class)))
            .collect();
        Ok(Self::new(&rows))
    }

    /// From the English (word, class) rows.
    pub fn new(english: &[(String, u32)]) -> Self {
        Self {
            words: english.iter().map(|(word, _)| word.to_lowercase()).collect(),
            strict_list: english.iter().any(|(_, class)| *class == STRICT),
        }
    }

    /// Whether NexusForever accepts this character name.
    ///
    /// Lengths count UTF-16 units like .NET strings. NexusForever compares words with `InvariantCultureIgnoreCase`;
    /// StarCore lower-cases both sides, which is the same for the filter's words.
    pub fn is_valid(&self, name: &str) -> bool {
        if !self.strict_list {
            return false;
        }
        let lower = name.to_lowercase();
        if self.words.iter().any(|word| lower.contains(word.as_str())) {
            return false;
        }
        let length = name.encode_utf16().count();
        if !(NAME_MIN..=NAME_MAX).contains(&length) {
            return false;
        }
        // RequireSpace: exactly one space.
        if name.matches(' ').count() != 1 {
            return false;
        }
        name.split(' ').all(|part| (PART_MIN..=PART_MAX).contains(&part.encode_utf16().count()))
    }

    /// Whether NexusForever accepts this text in local chat (`GlobalChatManager.SendLocalChatMessage`): 1 to 500
    /// UTF-16 units (`UserText.Chat`) and none of the English filter words, anywhere, in any case. Like
    /// NexusForever, this also refuses a word that merely contains a filter word.
    pub fn is_chat_valid(&self, text: &str) -> bool {
        if !self.strict_list {
            return false;
        }
        let lower = text.to_lowercase();
        (CHAT_MIN..=CHAT_MAX).contains(&text.encode_utf16().count())
            && !self.words.iter().any(|word| lower.contains(word.as_str()))
    }

    /// Whether NexusForever accepts this name for a custom chat channel: 1 to 20 UTF-16 units, no space, none of
    /// the filter words.
    pub fn is_channel_name_valid(&self, name: &str) -> bool {
        let length = name.encode_utf16().count();
        self.has_no_filter_word(name) && (1..=CHANNEL_NAME_MAX).contains(&length) && !name.contains(' ')
    }

    /// Whether NexusForever accepts this password for a custom chat channel: at most 20 UTF-16 units (empty: no
    /// password) and none of the filter words.
    pub fn is_channel_password_valid(&self, password: &str) -> bool {
        self.has_no_filter_word(password) && password.encode_utf16().count() <= CHANNEL_PASSWORD_MAX
    }

    /// `TextFilterManager.IsTextValid(text)`, the strict class: no filter word anywhere, in any case.
    pub fn has_no_filter_word(&self, text: &str) -> bool {
        let lower = text.to_lowercase();
        self.strict_list && !self.words.iter().any(|word| lower.contains(word.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter() -> NameFilter {
        NameFilter::new(&[("Darn".into(), 0), ("heck".into(), 2)])
    }

    #[test]
    fn names_follow_nexusforever() {
        let filter = filter();
        assert!(filter.is_valid("Étoile Filante"));
        assert!(filter.is_valid("A Bcd"));
        assert!(!filter.is_valid("Abcd"), "one part");
        assert!(!filter.is_valid("A Bc"), "shorter than 5");
        assert!(!filter.is_valid("Ab Cd Ef"), "two spaces");
        assert!(!filter.is_valid(" Abcdef"), "empty first part");
        assert!(!filter.is_valid("Abcdef "), "empty last part");
        assert!(!filter.is_valid(&format!("{} {}", "a".repeat(16), "b".repeat(15))), "longer than 31");
        assert!(!filter.is_valid("Mister DARNED"), "filtered word, any case");
        assert!(!filter.is_valid("Checkmate Two"), "words of every class");
    }

    #[test]
    fn no_strict_list_rejects_everything() {
        assert!(!NameFilter::new(&[("heck".into(), 2)]).is_valid("Étoile Filante"));
    }

    #[test]
    fn chat_follows_nexusforever() {
        let filter = filter();
        assert!(filter.is_chat_valid("Bonjour à tous !"));
        assert!(!filter.is_chat_valid(""));
        assert!(!filter.is_chat_valid(&"é".repeat(501)));
        assert!(filter.is_chat_valid(&"é".repeat(500)));
        assert!(!filter.is_chat_valid("oh HECK"), "words of every class, any case");
    }

    #[test]
    fn channel_names_and_passwords_follow_nexusforever() {
        let filter = filter();
        assert!(filter.is_channel_name_valid("Rôlistes"));
        assert!(filter.is_channel_name_valid(&"é".repeat(20)));
        assert!(!filter.is_channel_name_valid(&"é".repeat(21)));
        assert!(!filter.is_channel_name_valid(""));
        assert!(!filter.is_channel_name_valid("Deux mots"), "no space");
        assert!(!filter.is_channel_name_valid("HeckFans"), "filter word");
        assert!(filter.is_channel_password_valid(""), "no password");
        assert!(filter.is_channel_password_valid("mot de passe"), "spaces allowed");
        assert!(!filter.is_channel_password_valid(&"x".repeat(21)));
        assert!(!filter.is_channel_password_valid("darn"));
        assert!(!NameFilter::new(&[]).is_channel_name_valid("Rôlistes"), "no strict list");
    }
}
