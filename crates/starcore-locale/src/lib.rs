//! Translations of the messages the server writes to people (command output, help, mail), with
//! [Fluent](https://projectfluent.org/).
//!
//! Each language has one `.ftl` file per area under `locales/<tag>/`, compiled into the executable. English (`en-US`)
//! is the reference: a message missing from another language falls back to it, and the tests check that every
//! language has exactly the English message ids.
//!
//! ```
//! use starcore_locale::{Language, tr};
//! assert_eq!(tr!(Language::French, "account-deleted", email = "a@b.c"), "Compte a@b.c supprimé.");
//! ```

use fluent_bundle::concurrent::FluentBundle;
use fluent_bundle::{FluentArgs, FluentResource};
use std::sync::LazyLock;
use unic_langid::LanguageIdentifier;

pub use fluent_bundle::FluentArgs as Args;
pub use fluent_bundle::FluentValue as Value;

/// A language StarCore has translations for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Language {
    #[default]
    English,
    French,
}

/// The `.ftl` files of each language, in [`Language::ALL`] order.
const SOURCES: [(&str, &[&str]); 2] = [
    ("en-US", &[include_str!("../locales/en-US/commands.ftl"), include_str!("../locales/en-US/mail.ftl")]),
    ("fr-FR", &[include_str!("../locales/fr-FR/commands.ftl"), include_str!("../locales/fr-FR/mail.ftl")]),
];

impl Language {
    pub const ALL: [Language; 2] = [Language::English, Language::French];

    /// The BCP 47 tag of the translation (`en-US`, `fr-FR`).
    pub fn tag(self) -> &'static str {
        SOURCES[self as usize].0
    }

    /// The language of a tag such as `fr`, `fr-FR` or `FR-ca`: the primary subtag decides, case ignored.
    pub fn from_tag(tag: &str) -> Option<Self> {
        let primary = tag.trim().split(['-', '_']).next()?;
        Self::ALL.into_iter().find(|language| language.tag()[..2].eq_ignore_ascii_case(primary))
    }

    /// The preferred supported language of an HTTP `Accept-Language` header (`fr-CH, fr;q=0.9, en;q=0.8`).
    pub fn from_accept_language(header: &str) -> Option<Self> {
        let mut candidates: Vec<(u16, usize, Language)> = Vec::new();
        for (position, item) in header.split(',').enumerate() {
            let mut parts = item.split(';');
            let Some(language) = parts.next().and_then(Self::from_tag) else { continue };
            let quality = parts
                .filter_map(|p| p.trim().strip_prefix("q="))
                .find_map(|q| q.trim().parse::<f32>().ok())
                .unwrap_or(1.0);
            if quality > 0.0 {
                // thousandths, higher first; then the order of the header
                candidates.push(((quality.min(1.0) * 1000.0) as u16, position, language));
            }
        }
        candidates.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        candidates.first().map(|c| c.2)
    }
}

impl std::fmt::Display for Language {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.tag())
    }
}

impl std::str::FromStr for Language {
    type Err = String;

    fn from_str(tag: &str) -> Result<Self, Self::Err> {
        Self::from_tag(tag).ok_or_else(|| {
            let known: Vec<&str> = Self::ALL.iter().map(|l| l.tag()).collect();
            format!("unknown language {tag:?} (known: {})", known.join(", "))
        })
    }
}

struct Bundles([FluentBundle<FluentResource>; 2]);

static BUNDLES: LazyLock<Bundles> = LazyLock::new(|| {
    Bundles(SOURCES.map(|(tag, files)| {
        let id: LanguageIdentifier = tag.parse().expect("valid language tag");
        let mut bundle = FluentBundle::new_concurrent(vec![id]);
        // plain text for consoles, SOAP clients and the game's chat: no Unicode isolation marks around arguments
        bundle.set_use_isolating(false);
        for source in files {
            let resource = FluentResource::try_new((*source).to_owned())
                .unwrap_or_else(|(_, errors)| panic!("{tag}: invalid Fluent file: {errors:?}"));
            bundle.add_resource(resource).unwrap_or_else(|errors| panic!("{tag}: duplicate messages: {errors:?}"));
        }
        bundle
    }))
});

fn format(bundle: &FluentBundle<FluentResource>, id: &str, args: Option<&FluentArgs>) -> Option<String> {
    let pattern = bundle.get_message(id)?.value()?;
    let mut errors = Vec::new();
    let text = bundle.format_pattern(pattern, args, &mut errors);
    Some(text.into_owned())
}

/// The message `id` in `language`, else in English, else the id itself.
pub fn text(language: Language, id: &str, args: Option<&FluentArgs>) -> String {
    let bundles = &BUNDLES.0;
    format(&bundles[language as usize], id, args)
        .or_else(|| format(&bundles[Language::English as usize], id, args))
        .unwrap_or_else(|| id.to_owned())
}

/// `tr!(language, "message-id")` or `tr!(language, "message-id", name = value, …)`: [`text`] with arguments.
#[macro_export]
macro_rules! tr {
    ($language:expr, $id:expr $(,)?) => {
        $crate::text($language, $id, None)
    };
    ($language:expr, $id:expr, $($name:ident = $value:expr),+ $(,)?) => {{
        let mut args = $crate::Args::new();
        $(args.set(stringify!($name), $crate::Value::from($value));)+
        $crate::text($language, $id, Some(&args))
    }};
}

/// The message ids of a language, sorted (for tests and tools).
pub fn message_ids(language: Language) -> Vec<String> {
    let mut ids = Vec::new();
    for source in SOURCES[language as usize].1 {
        let resource = fluent_syntax::parser::parse(*source).unwrap_or_else(|(resource, _)| resource);
        for entry in resource.body {
            if let fluent_syntax::ast::Entry::Message(message) = entry {
                ids.push(message.id.name.to_owned());
            }
        }
    }
    ids.sort();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_the_english_messages() {
        let english = message_ids(Language::English);
        assert!(english.len() > 10);
        for language in Language::ALL {
            assert_eq!(message_ids(language), english, "{language}");
            for id in &english {
                assert_ne!(text(language, id, None), *id, "{language}: {id} does not format");
            }
        }
    }

    #[test]
    fn arguments_and_fallbacks() {
        assert_eq!(tr!(Language::English, "account-created", email = "a@b.c"), "Account a@b.c created successfully");
        assert_eq!(tr!(Language::French, "account-created", email = "a@b.c"), "Compte a@b.c créé.");
        assert_eq!(text(Language::French, "no-such-message", None), "no-such-message");
    }

    #[test]
    fn language_tags() {
        assert_eq!(Language::from_tag("fr"), Some(Language::French));
        assert_eq!(Language::from_tag("FR-ca"), Some(Language::French));
        assert_eq!(Language::from_tag("en_GB"), Some(Language::English));
        assert_eq!(Language::from_tag("de-DE"), None);
        assert_eq!("fr-FR".parse::<Language>(), Ok(Language::French));
        assert_eq!(Language::from_accept_language("de-DE, fr;q=0.8, en;q=0.9"), Some(Language::English));
        assert_eq!(Language::from_accept_language("fr-CH, fr;q=0.9, en;q=0.8"), Some(Language::French));
        assert_eq!(Language::from_accept_language("fr;q=0, de"), None);
        assert_eq!(Language::from_accept_language(""), None);
    }
}
