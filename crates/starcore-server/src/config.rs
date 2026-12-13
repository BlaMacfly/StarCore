//! `starcore.toml`. Every key is optional; see `starcore.example.toml` at the repository root.

use serde::Deserialize;
use starcore_database::DatabaseConfig;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub database: Databases,
    pub sts: StsSection,
    pub auth: AuthSection,
    pub log: LogSection,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Databases {
    /// NexusForever's auth database (`nexus_forever_auth`).
    pub auth: DatabaseConfig,
}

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
        toml::from_str(text)
    }

    /// Reads the configuration file. A missing file gives the defaults; relative paths in it are resolved against
    /// its folder.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let mut config = match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(anyhow::anyhow!("{}: {error}", path.display())),
        };
        if let (Some(directory), Some(base)) = (&config.log.directory, path.parent())
            && directory.is_relative()
        {
            config.log.directory = Some(base.join(directory));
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
    }

    #[test]
    fn empty_file_gives_defaults_and_unknown_keys_are_refused() {
        let config = Config::parse("").unwrap();
        assert!(config.sts.enabled && config.auth.enabled);
        assert!(config.sts.bind.ip().is_loopback());
        assert_eq!(config.auth.server_config().realm_check_timeout, Duration::from_secs(2));
        assert!(Config::parse("[sts]\nport = 1\n").is_err());
    }
}
