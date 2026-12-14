//! A throwaway MariaDB server for integration tests: fresh data directory in the temporary folder, loopback only,
//! ephemeral port, killed and deleted on drop.
//!
//! The binaries come from the folder named by the `STARCORE_TEST_MARIADB_BIN` environment variable (for instance
//! StarHome's portable MariaDB, `..\Server\Database\mariadb\bin`): `mariadbd`, `mariadb-install-db` and `mariadb`.
//! Nothing outside the temporary data directory is written, and `--no-defaults` keeps every option file out.

use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The environment variable naming the folder of the MariaDB binaries.
pub const BIN_VARIABLE: &str = "STARCORE_TEST_MARIADB_BIN";

/// Ports a test must never use: StarHome's MariaDB and the usual MariaDB port.
const RESERVED_PORTS: [u16; 2] = [3306, 3317];

const ROOT_PASSWORD: &str = "starcore-test";

#[derive(Debug)]
pub struct DisposableMariaDb {
    bin: PathBuf,
    data: PathBuf,
    port: u16,
    server: Child,
}

impl DisposableMariaDb {
    /// The binaries folder from [`BIN_VARIABLE`], if set. A relative path is taken from the repository root (tests
    /// run in their crate's folder).
    pub fn bin_from_env() -> Option<PathBuf> {
        let path = PathBuf::from(std::env::var_os(BIN_VARIABLE)?);
        Some(if path.is_relative() { Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(path) } else { path })
    }

    /// Initialises a data directory and starts the server; waits until it accepts connections.
    pub fn start(bin: &Path) -> std::io::Result<Self> {
        let bin = bin.canonicalize()?;
        let port = free_port()?;
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let data = std::env::temp_dir().join(format!("starcore-mariadb-{}-{nanos}", std::process::id()));

        let install = Command::new(executable(&bin, "mariadb-install-db"))
            .arg(format!("--datadir={}", data.display()))
            .arg(format!("--password={ROOT_PASSWORD}"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        if !install.success() {
            return Err(std::io::Error::other(format!("mariadb-install-db failed: {install}")));
        }

        let server = Command::new(executable(&bin, "mariadbd"))
            .arg("--no-defaults")
            .arg(format!("--datadir={}", data.display()))
            .arg(format!("--port={port}"))
            .arg("--bind-address=127.0.0.1")
            .arg("--character-set-server=utf8mb4")
            .arg("--collation-server=utf8mb4_general_ci")
            .arg(format!("--log-error={}", data.join("error.log").display()))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let instance = Self { bin, data, port, server };

        let deadline = Instant::now() + Duration::from_secs(60);
        while instance.sql(None, "SELECT 1").is_err() {
            if Instant::now() > deadline {
                return Err(std::io::Error::other("the test MariaDB did not start within 60 seconds"));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Ok(instance)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn user(&self) -> &'static str {
        "root"
    }

    pub fn password(&self) -> &'static str {
        ROOT_PASSWORD
    }

    /// Runs SQL statements with the `mariadb` client, in `database` if given.
    pub fn sql(&self, database: Option<&str>, statements: &str) -> std::io::Result<()> {
        let mut command = Command::new(executable(&self.bin, "mariadb"));
        command
            .arg("--no-defaults")
            .arg("--protocol=TCP")
            .arg("--host=127.0.0.1")
            .arg(format!("--port={}", self.port))
            .arg(format!("--user={}", self.user()))
            .arg(format!("--password={ROOT_PASSWORD}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if let Some(database) = database {
            command.arg(database);
        }
        let mut child = command.spawn()?;
        child.stdin.take().expect("piped stdin").write_all(statements.as_bytes())?;
        let output = child.wait_with_output()?;
        if output.status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(String::from_utf8_lossy(&output.stderr).trim().to_string()))
        }
    }

    /// Creates a database with NexusForever's auth schema (the tables StarCore uses, from the fixture).
    pub fn create_auth_database(&self, name: &str) -> std::io::Result<()> {
        self.sql(None, &format!("CREATE DATABASE `{name}` CHARACTER SET utf8mb4 COLLATE utf8mb4_general_ci;"))?;
        self.sql(Some(name), include_str!("../fixtures/nexus_forever_auth.sql"))
    }

    /// Creates a database with NexusForever's character schema (the tables StarCore uses, from the fixture).
    pub fn create_character_database(&self, name: &str) -> std::io::Result<()> {
        self.sql(None, &format!("CREATE DATABASE `{name}` CHARACTER SET utf8mb4 COLLATE utf8mb4_general_ci;"))?;
        self.sql(Some(name), include_str!("../fixtures/nexus_forever_character.sql"))
    }

    /// Creates a database with NexusForever's world schema (the tables StarCore uses, from the fixture).
    pub fn create_world_database(&self, name: &str) -> std::io::Result<()> {
        self.sql(None, &format!("CREATE DATABASE `{name}` CHARACTER SET utf8mb4 COLLATE utf8mb4_general_ci;"))?;
        self.sql(Some(name), include_str!("../fixtures/nexus_forever_world.sql"))
    }

    /// Creates a database with NexusForever's chat schema (the tables StarCore uses, from the fixture).
    pub fn create_chat_database(&self, name: &str) -> std::io::Result<()> {
        self.sql(None, &format!("CREATE DATABASE `{name}` CHARACTER SET utf8mb4 COLLATE utf8mb4_general_ci;"))?;
        self.sql(Some(name), include_str!("../fixtures/nexus_forever_chat.sql"))
    }

    /// Creates a database with NexusForever's friendship schema (`fixtures/nexus_forever_friendship.sql`).
    pub fn create_friendship_database(&self, name: &str) -> std::io::Result<()> {
        self.sql(None, &format!("CREATE DATABASE `{name}` CHARACTER SET utf8mb4 COLLATE utf8mb4_general_ci;"))?;
        self.sql(Some(name), include_str!("../fixtures/nexus_forever_friendship.sql"))
    }

    /// Creates a database with NexusForever's group schema (`fixtures/nexus_forever_group.sql`).
    pub fn create_group_database(&self, name: &str) -> std::io::Result<()> {
        self.sql(None, &format!("CREATE DATABASE `{name}` CHARACTER SET utf8mb4 COLLATE utf8mb4_general_ci;"))?;
        self.sql(Some(name), include_str!("../fixtures/nexus_forever_group.sql"))
    }
}

impl Drop for DisposableMariaDb {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
        // The server may hold its files for a moment after exiting.
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.data).is_ok() || !self.data.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

fn executable(bin: &Path, name: &str) -> PathBuf {
    bin.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

/// An ephemeral loopback port, never one of [`RESERVED_PORTS`].
fn free_port() -> std::io::Result<u16> {
    loop {
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        if !RESERVED_PORTS.contains(&port) {
            return Ok(port);
        }
    }
}
