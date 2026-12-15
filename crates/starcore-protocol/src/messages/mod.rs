//! Message definitions, grouped like NexusForever's: messages shared by every game connection, the auth server's,
//! and the world server's.

pub mod auth;
pub mod chat;
pub mod combat;
pub mod entity;
pub mod friendship;
pub mod group;
pub mod guild;
pub mod info;
pub mod item;
pub mod loot;
pub mod mail;
pub mod player;
pub mod quest;
pub mod shared;
pub mod spell;
pub mod vendor;
pub mod who;
pub mod world;

/// Client language, as sent in `ClientHelloAuth` (NexusForever's `Language` enum).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum Language {
    English = 1,
    German = 2,
    French = 3,
    Chinese = 5,
}

impl Language {
    pub fn from_u32(value: u32) -> Option<Self> {
        match value {
            1 => Some(Self::English),
            2 => Some(Self::German),
            3 => Some(Self::French),
            5 => Some(Self::Chinese),
            _ => None,
        }
    }

    /// BCP 47 tag of the language (the locale of StarCore's translations).
    pub fn tag(self) -> &'static str {
        match self {
            Self::English => "en-US",
            Self::German => "de-DE",
            Self::French => "fr-FR",
            Self::Chinese => "zh-CN",
        }
    }
}
