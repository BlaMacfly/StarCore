//! `starcore.toml`. Every key is optional; see `starcore.example.toml` at the repository root.

use serde::Deserialize;
use starcore_database::DatabaseConfig;
use starcore_locale::Language;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub database: Databases,
    pub sts: StsSection,
    pub auth: AuthSection,
    pub world: WorldSection,
    pub soap: SoapSection,
    pub console: ConsoleSection,
    pub log: LogSection,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Databases {
    /// NexusForever's auth database (`nexus_forever_auth`).
    pub auth: DatabaseConfig,
    /// NexusForever's character database (`nexus_forever_character`), used by the world server.
    pub character: DatabaseConfig,
    /// NexusForever's world database (`nexus_forever_world`), read by the world server. Absent: on the character
    /// database's server, with its credentials (see [`Databases::world`]).
    pub world: Option<DatabaseConfig>,
    /// NexusForever's chat database (`nexus_forever_chat`): the custom chat channels. Absent: on the character
    /// database's server, with its credentials (see [`Databases::chat`]).
    pub chat: Option<DatabaseConfig>,
    /// NexusForever's friendship database (`nexus_forever_friendship`): friends, rivals, ignored characters and account
    /// friends. Absent: on the character database's server, with its credentials (see [`Databases::friendship`]).
    pub friendship: Option<DatabaseConfig>,
    /// NexusForever's group database (`nexus_forever_group`): the groups. Absent: on the character database's server,
    /// with its credentials (see [`Databases::group`]).
    pub group: Option<DatabaseConfig>,
}

impl Databases {
    /// The world database's settings: those of `[database.world]`, else the character database's with the world
    /// database's name.
    pub fn world(&self) -> DatabaseConfig {
        self.world.clone().unwrap_or_else(|| DatabaseConfig { name: WORLD_DATABASE.into(), ..self.character.clone() })
    }

    /// The chat database's settings: those of `[database.chat]`, else the character database's with the chat
    /// database's name.
    pub fn chat(&self) -> DatabaseConfig {
        self.chat.clone().unwrap_or_else(|| DatabaseConfig { name: CHAT_DATABASE.into(), ..self.character.clone() })
    }

    /// The friendship database's settings: those of `[database.friendship]`, else the character database's with the
    /// friendship database's name.
    pub fn friendship(&self) -> DatabaseConfig {
        let default = || DatabaseConfig { name: FRIENDSHIP_DATABASE.into(), ..self.character.clone() };
        self.friendship.clone().unwrap_or_else(default)
    }

    /// The group database's settings: those of `[database.group]`, else the character database's with the group
    /// database's name.
    pub fn group(&self) -> DatabaseConfig {
        self.group.clone().unwrap_or_else(|| DatabaseConfig { name: GROUP_DATABASE.into(), ..self.character.clone() })
    }
}

/// Database names used when the configuration leaves them empty (NexusForever's).
pub const AUTH_DATABASE: &str = "nexus_forever_auth";
pub const CHARACTER_DATABASE: &str = "nexus_forever_character";
pub const WORLD_DATABASE: &str = "nexus_forever_world";
pub const CHAT_DATABASE: &str = "nexus_forever_chat";
pub const FRIENDSHIP_DATABASE: &str = "nexus_forever_friendship";
pub const GROUP_DATABASE: &str = "nexus_forever_group";

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StsSection {
    pub enabled: bool,
    pub bind: SocketAddr,
    pub idle_timeout_secs: u64,
}

impl Default for StsSection {
    fn default() -> Self {
        Self {
            enabled: true,
            bind: SocketAddr::from(([127, 0, 0, 1], starcore_sts::DEFAULT_PORT)),
            idle_timeout_secs: starcore_sts::StsConfig::default().idle_timeout.as_secs(),
        }
    }
}

impl StsSection {
    pub fn server_config(&self) -> starcore_sts::StsConfig {
        starcore_sts::StsConfig { idle_timeout: Duration::from_secs(self.idle_timeout_secs) }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuthSection {
    pub enabled: bool,
    pub bind: SocketAddr,
    pub idle_timeout_secs: u64,
    pub realm_check_timeout_ms: u64,
}

impl Default for AuthSection {
    fn default() -> Self {
        let defaults = starcore_auth::AuthConfig::default();
        Self {
            enabled: true,
            bind: SocketAddr::from(([127, 0, 0, 1], starcore_auth::DEFAULT_PORT)),
            idle_timeout_secs: defaults.idle_timeout.as_secs(),
            realm_check_timeout_ms: u64::try_from(defaults.realm_check_timeout.as_millis()).unwrap_or(u64::MAX),
        }
    }
}

impl AuthSection {
    pub fn server_config(&self) -> starcore_auth::AuthConfig {
        starcore_auth::AuthConfig {
            idle_timeout: Duration::from_secs(self.idle_timeout_secs),
            realm_check_timeout: Duration::from_millis(self.realm_check_timeout_ms),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorldSection {
    pub enabled: bool,
    pub bind: SocketAddr,
    /// This realm's id in the auth database's `server` table.
    pub realm_id: u16,
    pub idle_timeout_secs: u64,
    /// Role of accounts that have none (1 Player, 2 GameMaster, 3 Administrator).
    pub default_role: u32,
    pub realm_check_timeout_ms: u64,
    /// The client data extracted by NexusForever's tools (the folder holding `tbl/`), relative to the configuration
    /// file. With StarHome: its `Server/Data` folder. Its `map/` folder holds the base maps.
    pub data_directory: PathBuf,
    /// Shown in the chat when a character enters the game; empty: nothing.
    pub motd: String,
    /// Length of an in-game day in seconds; 0: 3.5 hours.
    pub day_length_secs: u32,
    /// Language of what commands typed in the game (`!help`) answer.
    #[serde(deserialize_with = "language")]
    pub language: Language,
}

impl Default for WorldSection {
    fn default() -> Self {
        let defaults = starcore_world::WorldConfig::default();
        Self {
            enabled: true,
            bind: SocketAddr::from(([127, 0, 0, 1], starcore_world::DEFAULT_PORT)),
            realm_id: defaults.realm_id,
            idle_timeout_secs: defaults.idle_timeout.as_secs(),
            default_role: defaults.default_role,
            realm_check_timeout_ms: u64::try_from(defaults.realm_check_timeout.as_millis()).unwrap_or(u64::MAX),
            data_directory: PathBuf::from("data"),
            motd: defaults.motd,
            day_length_secs: defaults.day_length,
            language: defaults.language,
        }
    }
}

impl WorldSection {
    pub fn server_config(&self) -> starcore_world::WorldConfig {
        starcore_world::WorldConfig {
            realm_id: self.realm_id,
            idle_timeout: Duration::from_secs(self.idle_timeout_secs),
            default_role: self.default_role,
            realm_check_timeout: Duration::from_millis(self.realm_check_timeout_ms),
            motd: self.motd.clone(),
            day_length: self.day_length_secs,
            language: self.language,
            map_directory: Some(self.data_directory.join("map")),
        }
    }
}

/// A language tag (`en-US`, `fr-FR`…) of a language StarCore has translations for.
fn language<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Language, D::Error> {
    let tag = String::deserialize(deserializer)?;
    tag.parse().map_err(serde::de::Error::custom)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SoapSection {
    pub enabled: bool,
    pub bind: SocketAddr,
    /// Language of command output when a request names none (`Accept-Language`).
    #[serde(deserialize_with = "language")]
    pub language: Language,
    /// Client addresses allowed to connect; empty: any.
    pub allowed_ips: Vec<IpAddr>,
}

impl Default for SoapSection {
    fn default() -> Self {
        Self {
            enabled: false,
            bind: SocketAddr::from(([127, 0, 0, 1], starcore_soap::DEFAULT_PORT)),
            language: Language::English,
            allowed_ips: Vec::new(),
        }
    }
}

impl SoapSection {
    pub fn server_config(&self, default_role: u32) -> starcore_soap::SoapConfig {
        starcore_soap::SoapConfig {
            default_role,
            language: self.language,
            allowed_ips: self.allowed_ips.iter().map(|ip| ip.to_canonical()).collect(),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConsoleSection {
    /// Read commands typed in the server's window (when it has one).
    pub enabled: bool,
    #[serde(deserialize_with = "language")]
    pub language: Language,
}

impl Default for ConsoleSection {
    fn default() -> Self {
        Self { enabled: true, language: Language::English }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LogSection {
    /// A `tracing` filter (`info`, `debug`, `starcore_sts=trace,info`…). The `RUST_LOG` variable overrides it.
    pub level: String,
    /// Also write to `starcore.log` in this directory (relative to the configuration file).
    pub directory: Option<PathBuf>,
}

impl Default for LogSection {
    fn default() -> Self {
        Self { level: "info".into(), directory: None }
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        let mut config: Self = toml::from_str(text)?;
        let Databases { auth, character, world, chat, friendship, group } = &mut config.database;
        for (database, name) in [
            (Some(auth), AUTH_DATABASE),
            (Some(character), CHARACTER_DATABASE),
            (world.as_mut(), WORLD_DATABASE),
            (chat.as_mut(), CHAT_DATABASE),
            (friendship.as_mut(), FRIENDSHIP_DATABASE),
            (group.as_mut(), GROUP_DATABASE),
        ] {
            if let Some(database) = database
                && database.name.is_empty()
            {
                database.name = name.into();
            }
        }
        Ok(config)
    }

    /// Reads the configuration file. A missing file gives the defaults; relative paths in it are resolved against
    /// its folder.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let mut config = match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::parse("")?,
            Err(error) => return Err(anyhow::anyhow!("{}: {error}", path.display())),
        };
        if let Some(base) = path.parent() {
            if let Some(directory) = &config.log.directory
                && directory.is_relative()
            {
                config.log.directory = Some(base.join(directory));
            }
            if config.world.data_directory.is_relative() {
                config.world.data_directory = base.join(&config.world.data_directory);
            }
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_file_parses() {
        let text = include_str!("../../../starcore.example.toml");
        let config = Config::parse(text).unwrap();
        assert_eq!(config.sts.bind.port(), 6600);
        assert_eq!(config.auth.bind.port(), 23115);
        assert_eq!(config.database.auth.name, "nexus_forever_auth");
        assert_eq!(config.database.character.name, "nexus_forever_character");
        assert_eq!(config.database.world().name, "nexus_forever_world");
        assert_eq!(config.world.bind.port(), 24000);
        assert_eq!(config.world.server_config().realm_id, 1);
        assert!(!config.soap.enabled);
        assert_eq!((config.soap.bind.port(), config.soap.language), (7878, Language::English));
        assert!(config.console.enabled);
    }

    #[test]
    fn soap_and_console_languages() {
        let config = Config::parse(
            "[soap]\nenabled = true\nlanguage = \"fr-FR\"\nallowed_ips = [\"127.0.0.1\", \"::1\"]\n\
             [console]\nlanguage = \"fr\"\n",
        )
        .unwrap();
        assert_eq!((config.soap.language, config.console.language), (Language::French, Language::French));
        assert_eq!(config.soap.server_config(1).allowed_ips.len(), 2);
        let error = Config::parse("[console]\nlanguage = \"xx\"\n").unwrap_err().to_string();
        assert!(error.contains("unknown language"), "{error}");
    }

    #[test]
    fn database_names_default_per_database() {
        let config = Config::parse("[database.character]\nport = 3400\n").unwrap();
        assert_eq!(
            (config.database.character.name.as_str(), config.database.character.port),
            (CHARACTER_DATABASE, 3400)
        );
        assert_eq!(config.database.auth.name, AUTH_DATABASE);
        let world = config.database.world();
        assert_eq!((world.name.as_str(), world.port), (WORLD_DATABASE, 3400), "on the character database's server");
        let chat = config.database.chat();
        assert_eq!((chat.name.as_str(), chat.port), (CHAT_DATABASE, 3400), "on the character database's server");
        let config = Config::parse("[database.character]\nport = 3400\n[database.world]\nport = 3500\n").unwrap();
        let world = config.database.world();
        assert_eq!((world.name.as_str(), world.port), (WORLD_DATABASE, 3500));
        let config = Config::parse("[database.chat]\nport = 3600\n").unwrap();
        let chat = config.database.chat();
        assert_eq!((chat.name.as_str(), chat.port), (CHAT_DATABASE, 3600));
        let friendship = Config::parse("[database.character]\nport = 3400\n").unwrap().database.friendship();
        assert_eq!((friendship.name.as_str(), friendship.port), (FRIENDSHIP_DATABASE, 3400));
        let config = Config::parse("[database.friendship]\nport = 3700\n").unwrap();
        let friendship = config.database.friendship();
        assert_eq!((friendship.name.as_str(), friendship.port), (FRIENDSHIP_DATABASE, 3700));
        let group = Config::parse("[database.character]\nport = 3400\n").unwrap().database.group();
        assert_eq!((group.name.as_str(), group.port), (GROUP_DATABASE, 3400));
        let group = Config::parse("[database.group]\nport = 3800\n").unwrap().database.group();
        assert_eq!((group.name.as_str(), group.port), (GROUP_DATABASE, 3800));
    }

    #[test]
    fn empty_file_gives_defaults_and_unknown_keys_are_refused() {
        let config = Config::parse("").unwrap();
        assert!(config.sts.enabled && config.auth.enabled && config.world.enabled);
        assert!(config.sts.bind.ip().is_loopback());
        assert_eq!(config.auth.server_config().realm_check_timeout, Duration::from_secs(2));
        assert!(Config::parse("[sts]\nport = 1\n").is_err());
    }
}
