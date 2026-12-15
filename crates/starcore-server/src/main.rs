//! `starcore`: the StarCore server executable.
//!
//! ```text
//! starcore [--config starcore.toml] run                      start the enabled servers (default)
//! starcore check                                             check the databases and the game data
//! starcore account create <email> <password> [--role R]      create an account
//! starcore account delete <email>                            delete an account
//! starcore account list                                      list the accounts
//! ```

mod config;

use anyhow::{Context, bail};
use clap::{Parser, Subcommand, ValueEnum};
use config::Config;
use starcore_command::{Commands, Context as CommandContext, Shutdown, letter_counter};
use starcore_database::rbac::role;
use starcore_database::schema::{self, SchemaStatus};
use starcore_database::{
    AuthDatabase, AuthStore, CharacterDatabase, CharacterStore, ChatDatabase, FriendDatabase, GroupDatabase,
    WorldDatabase,
};
use starcore_locale::Language;
use starcore_world::GameData;
use std::collections::BTreeSet;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

#[derive(Debug, Parser)]
#[command(name = "starcore", version, about = "StarCore: a WildStar 16042 server core")]
struct Cli {
    /// Configuration file.
    #[arg(long, short, global = true, default_value = "starcore.toml", env = "STARCORE_CONFIG")]
    config: PathBuf,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Start the enabled servers (the default).
    Run,
    /// Check the database connection and schema version.
    Check,
    /// Manage accounts in the auth database.
    #[command(subcommand)]
    Account(AccountCommand),
}

#[derive(Debug, Subcommand)]
enum AccountCommand {
    /// Create an account (the email is the login name).
    Create {
        email: String,
        password: String,
        #[arg(long, value_enum, default_value_t = Role::Player)]
        role: Role,
    },
    /// Delete an account and everything attached to it.
    Delete { email: String },
    /// List the accounts.
    List,
}

/// NexusForever's RBAC roles that make sense for an account.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum Role {
    Player = 1,
    GameMaster = 2,
    Administrator = 3,
}

fn role_name(id: u32) -> String {
    match id {
        1 => "Player".into(),
        2 => "GameMaster".into(),
        3 => "Administrator".into(),
        4 => "Console".into(),
        5 => "WebSocket".into(),
        other => other.to_string(),
    }
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let config = Config::load(&cli.config)?;
    let _log_guard = init_logging(&config, matches!(cli.command, None | Some(Command::Run)))?;
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    runtime.block_on(async {
        match cli.command.unwrap_or(Command::Run) {
            Command::Run => run(config).await,
            Command::Check => check(&config).await,
            Command::Account(command) => account(&config, command).await,
        }
    })
}

/// Console logs, plus `starcore.log` when a directory is configured. Commands other than `run` only show warnings.
fn init_logging(config: &Config, server: bool) -> anyhow::Result<Option<tracing_appender::non_blocking::WorkerGuard>> {
    let level = if server { config.log.level.as_str() } else { "warn" };
    let filter = EnvFilter::try_from_default_env().or_else(|_| EnvFilter::try_new(level)).context("log level")?;
    let console = tracing_subscriber::fmt::layer().with_target(false);
    let (file, guard) = match (&config.log.directory, server) {
        (Some(directory), true) => {
            std::fs::create_dir_all(directory).with_context(|| format!("log directory {}", directory.display()))?;
            let (writer, guard) =
                tracing_appender::non_blocking(tracing_appender::rolling::never(directory, "starcore.log"));
            (Some(tracing_subscriber::fmt::layer().with_ansi(false).with_writer(writer)), Some(guard))
        }
        _ => (None, None),
    };
    tracing_subscriber::registry().with(filter).with(console).with(file).init();
    Ok(guard)
}

async fn connect(config: &Config) -> anyhow::Result<AuthDatabase> {
    let db = &config.database.auth;
    AuthDatabase::connect(db)
        .await
        .with_context(|| format!("cannot connect to the auth database {} on {}:{}", db.name, db.host, db.port))
}

async fn connect_character(config: &Config) -> anyhow::Result<CharacterDatabase> {
    let db = &config.database.character;
    CharacterDatabase::connect(db)
        .await
        .with_context(|| format!("cannot connect to the character database {} on {}:{}", db.name, db.host, db.port))
}

async fn connect_world(config: &Config) -> anyhow::Result<WorldDatabase> {
    let db = config.database.world();
    WorldDatabase::connect(&db)
        .await
        .with_context(|| format!("cannot connect to the world database {} on {}:{}", db.name, db.host, db.port))
}

async fn connect_chat(config: &Config) -> anyhow::Result<ChatDatabase> {
    let db = config.database.chat();
    ChatDatabase::connect(&db)
        .await
        .with_context(|| format!("cannot connect to the chat database {} on {}:{}", db.name, db.host, db.port))
}

async fn connect_friendship(config: &Config) -> anyhow::Result<FriendDatabase> {
    let db = config.database.friendship();
    FriendDatabase::connect(&db)
        .await
        .with_context(|| format!("cannot connect to the friendship database {} on {}:{}", db.name, db.host, db.port))
}

async fn connect_group(config: &Config) -> anyhow::Result<GroupDatabase> {
    let db = config.database.group();
    GroupDatabase::connect(&db)
        .await
        .with_context(|| format!("cannot connect to the group database {} on {}:{}", db.name, db.host, db.port))
}

/// A schema older than expected is an error; a newer one only a warning.
fn require_schema(what: &str, expected: &str, status: SchemaStatus) -> anyhow::Result<()> {
    match status {
        SchemaStatus::Expected => Ok(()),
        SchemaStatus::Newer { latest } => {
            tracing::warn!(%latest, "the {what} database has NexusForever migrations newer than StarCore knows");
            Ok(())
        }
        SchemaStatus::Missing { latest } => bail!(
            "the {what} database is not at NexusForever migration {expected} (latest applied: {}); run NexusForever's \
             migrations",
            latest.as_deref().unwrap_or("none")
        ),
    }
}

/// Connects and verifies the schema.
async fn connect_checked(config: &Config) -> anyhow::Result<AuthDatabase> {
    let database = connect(config).await?;
    let status = database.check_schema().await.context("cannot read the auth database migrations")?;
    require_schema("auth", schema::AUTH_MIGRATION, status)?;
    Ok(database)
}

async fn connect_character_checked(config: &Config) -> anyhow::Result<CharacterDatabase> {
    let database = connect_character(config).await?;
    let status = database.check_schema().await.context("cannot read the character database migrations")?;
    require_schema("character", schema::CHARACTER_MIGRATION, status)?;
    Ok(database)
}

async fn connect_world_checked(config: &Config) -> anyhow::Result<WorldDatabase> {
    let database = connect_world(config).await?;
    let status = database.check_schema().await.context("cannot read the world database migrations")?;
    require_schema("world", schema::WORLD_MIGRATION, status)?;
    Ok(database)
}

async fn connect_chat_checked(config: &Config) -> anyhow::Result<ChatDatabase> {
    let database = connect_chat(config).await?;
    let status = database.check_schema().await.context("cannot read the chat database migrations")?;
    require_schema("chat", schema::CHAT_MIGRATION, status)?;
    Ok(database)
}

async fn connect_friendship_checked(config: &Config) -> anyhow::Result<FriendDatabase> {
    let database = connect_friendship(config).await?;
    let status = database.check_schema().await.context("cannot read the friendship database migrations")?;
    require_schema("friendship", schema::FRIENDSHIP_MIGRATION, status)?;
    Ok(database)
}

async fn connect_group_checked(config: &Config) -> anyhow::Result<GroupDatabase> {
    let database = connect_group(config).await?;
    let status = database.check_schema().await.context("cannot read the group database migrations")?;
    require_schema("group", schema::GROUP_MIGRATION, status)?;
    Ok(database)
}

/// What the world server needs besides the auth database.
struct WorldResources {
    characters: CharacterDatabase,
    world: WorldDatabase,
    chat: ChatDatabase,
    friendship: FriendDatabase,
    group: GroupDatabase,
    game: Arc<GameData>,
}

fn load_game_data(config: &Config) -> anyhow::Result<GameData> {
    let tbl = config.world.data_directory.join("tbl");
    let started = std::time::Instant::now();
    let game = GameData::load(&tbl).with_context(|| {
        format!("cannot load the game tables from {} (see `data_directory` in the configuration)", tbl.display())
    })?;
    tracing::info!(items = game.items.len(), elapsed_ms = started.elapsed().as_millis(), "game tables loaded");
    Ok(game)
}

async fn run(config: Config) -> anyhow::Result<()> {
    if !config.sts.enabled && !config.auth.enabled && !config.world.enabled && !config.soap.enabled {
        bail!("no server is enabled in the configuration");
    }
    let database = connect_checked(&config).await?;
    let world = if config.world.enabled {
        Some(WorldResources {
            characters: connect_character_checked(&config).await?,
            world: connect_world_checked(&config).await?,
            chat: connect_chat_checked(&config).await?,
            friendship: connect_friendship_checked(&config).await?,
            group: connect_group_checked(&config).await?,
            game: Arc::new(load_game_data(&config)?),
        })
    } else {
        None
    };
    let shutdown = CancellationToken::new();
    let mut commands = Commands::new(database.clone(), config.world.default_role, Shutdown::new(shutdown.clone()));
    if let Some(WorldResources { game, .. }) = &world {
        let mut currencies: Vec<(u32, String)> =
            game.currencies.iter().map(|(&id, entry)| (id, entry.description.clone())).collect();
        currencies.sort_unstable();
        commands = commands.with_currencies(currencies);
    }
    // The world posts the letters of the `send` commands.
    let (letters, orders) = letter_counter();
    if world.is_some() {
        commands = commands.with_letters(letters);
    }
    let mut servers = tokio::task::JoinSet::new();
    if config.sts.enabled {
        let listener = TcpListener::bind(config.sts.bind)
            .await
            .with_context(|| format!("cannot listen on {}", config.sts.bind))?;
        servers.spawn(starcore_sts::serve(listener, database.clone(), config.sts.server_config(), shutdown.clone()));
    }
    if config.auth.enabled {
        let listener = TcpListener::bind(config.auth.bind)
            .await
            .with_context(|| format!("cannot listen on {}", config.auth.bind))?;
        servers.spawn(starcore_auth::serve(listener, database.clone(), config.auth.server_config(), shutdown.clone()));
    }
    if let Some(resources) = &world {
        let listener = TcpListener::bind(config.world.bind)
            .await
            .with_context(|| format!("cannot listen on {}", config.world.bind))?;
        let state = starcore_world::session::World::new(
            database.clone(),
            resources.characters.clone(),
            Arc::clone(&resources.game),
            config.world.server_config(),
        )
        .await
        .context("cannot read the character database")?
        .with_commands(commands.clone())
        .with_letter_orders(orders)
        .with_world_store(resources.world.clone())
        .await
        .context("cannot read the world database's loot")?
        .with_chat_store(resources.chat.clone())
        .await
        .context("cannot read the chat database")?
        .with_friend_store(resources.friendship.clone())
        .await
        .context("cannot read the friendship database")?
        .with_group_store(resources.group.clone())
        .await
        .context("cannot read the group database")?
        .with_guild_store(resources.characters.clone())
        .await
        .context("cannot read the guilds of the character database")?;
        servers.spawn(starcore_world::serve(listener, state, shutdown.clone()));
    }
    if config.soap.enabled {
        let listener = TcpListener::bind(config.soap.bind)
            .await
            .with_context(|| format!("cannot listen on {}", config.soap.bind))?;
        let soap = config.soap.server_config(config.world.default_role);
        servers.spawn(starcore_soap::serve(listener, database.clone(), commands.clone(), soap, shutdown.clone()));
    }
    if config.console.enabled && std::io::stdin().is_terminal() {
        let permissions = database.role_permissions(role::CONSOLE).await.context("cannot read the Console role")?;
        tokio::spawn(console(commands.clone(), permissions, config.console.language, shutdown.clone()));
    }
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "StarCore started; Ctrl+C stops it");
    tokio::select! {
        signal = tokio::signal::ctrl_c() => signal.context("cannot wait for Ctrl+C")?,
        () = shutdown.cancelled() => {}
    }
    tracing::info!("stopping");
    shutdown.cancel();
    while servers.join_next().await.is_some() {}
    database.pool().close().await;
    if let Some(resources) = world {
        resources.characters.pool().close().await;
        resources.world.pool().close().await;
        resources.chat.pool().close().await;
        resources.friendship.pool().close().await;
        resources.group.pool().close().await;
    }
    Ok(())
}

/// Commands typed in the server's window, run with the `Console` role's permissions (NexusForever's
/// `ConsoleCommandContext`). Stdin is read on a thread of its own, which the process leaves behind when it stops.
async fn console(
    commands: Commands<AuthDatabase>,
    permissions: BTreeSet<u32>,
    language: Language,
    shutdown: CancellationToken,
) {
    let (sender, mut lines) = tokio::sync::mpsc::unbounded_channel::<String>();
    let reader = std::thread::Builder::new().name("console".into()).spawn(move || {
        for line in std::io::stdin().lines() {
            let Ok(line) = line else { break };
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    if let Err(error) = reader {
        tracing::warn!(%error, "cannot read the console");
        return;
    }
    tracing::info!("console commands enabled: type `help`");
    loop {
        let line = tokio::select! {
            () = shutdown.cancelled() => break,
            line = lines.recv() => match line {
                Some(line) if line.trim().is_empty() => continue,
                Some(line) => line,
                None => break,
            },
        };
        let output =
            commands.execute(CommandContext { permissions: &permissions, language, player: false }, &line).await;
        for line in output.lines {
            if line.error { eprintln!("{}", line.text) } else { println!("{}", line.text) }
        }
    }
}

fn print_schema(expected: &str, status: SchemaStatus) -> anyhow::Result<()> {
    match status {
        SchemaStatus::Expected => println!("  schema: at migration {expected} (expected)"),
        SchemaStatus::Newer { latest } => println!("  schema: newer than expected (latest migration {latest})"),
        SchemaStatus::Missing { latest } => {
            bail!("schema: migration {expected} missing (latest applied: {})", latest.as_deref().unwrap_or("none"))
        }
    }
    Ok(())
}

async fn check(config: &Config) -> anyhow::Result<()> {
    let database = connect(config).await?;
    let db = &config.database.auth;
    println!("Auth database {} on {}:{}: connected.", db.name, db.host, db.port);
    print_schema(schema::AUTH_MIGRATION, database.check_schema().await?)?;
    if config.world.enabled {
        let characters = connect_character(config).await?;
        let db = &config.database.character;
        println!("Character database {} on {}:{}: connected.", db.name, db.host, db.port);
        print_schema(schema::CHARACTER_MIGRATION, characters.check_schema().await?)?;
        let starts = characters.start_locations().await?.len();
        println!("  start locations (character_create): {starts}");
        if starts == 0 {
            println!("  warning: without start locations, no character can be created");
        }
        let (guilds, members) = characters.guild_counts().await?;
        println!("  guilds (guild): {guilds}; members (guild_member): {members}");
        let world = connect_world(config).await?;
        let db = config.database.world();
        println!("World database {} on {}:{}: connected.", db.name, db.host, db.port);
        print_schema(schema::WORLD_MIGRATION, world.check_schema().await?)?;
        let entities = world.entity_count().await?;
        println!("  entities the maps spawn (entity): {entities}");
        if entities == 0 {
            println!("  warning: the worlds will be empty (apply NexusForever.WorldDatabase's files)");
        }
        let chat = connect_chat(config).await?;
        let db = config.database.chat();
        println!("Chat database {} on {}:{}: connected.", db.name, db.host, db.port);
        print_schema(schema::CHAT_MIGRATION, chat.check_schema().await?)?;
        println!("  custom chat channels (chat_channel): {}", chat.custom_channel_count().await?);
        let friendship = connect_friendship(config).await?;
        let db = config.database.friendship();
        println!("Friendship database {} on {}:{}: connected.", db.name, db.host, db.port);
        print_schema(schema::FRIENDSHIP_MIGRATION, friendship.check_schema().await?)?;
        let (friendships, account_friendships) = friendship.friendship_counts().await?;
        println!(
            "  friendships (friendship): {friendships}; account friendships (friendship_account): {account_friendships}"
        );
        let group = connect_group(config).await?;
        let db = config.database.group();
        println!("Group database {} on {}:{}: connected.", db.name, db.host, db.port);
        print_schema(schema::GROUP_MIGRATION, group.check_schema().await?)?;
        let (groups, members) = group.group_counts().await?;
        println!("  groups (group): {groups}; members (group_member): {members}");
        let game = load_game_data(config)?;
        println!("Game tables in {}: loaded ({} items).", config.world.data_directory.display(), game.items.len());
    }
    Ok(())
}

async fn account(config: &Config, command: AccountCommand) -> anyhow::Result<()> {
    let database = connect_checked(config).await?;
    match command {
        AccountCommand::Create { email, password, role } => {
            let email = starcore_crypto::srp6::normalise_identity(email.trim());
            if email.is_empty() || password.is_empty() {
                bail!("the email and the password must not be empty");
            }
            let (salt, verifier) = starcore_crypto::srp6::generate_salt_and_verifier(&email, &password)
                .context("random number generator failure")?;
            let Some(id) = database.create_account(&email, &salt, &verifier, role as u32).await? else {
                bail!("an account with the email {email} already exists");
            };
            println!("Account {id} created: {email} ({role:?}).");
        }
        AccountCommand::Delete { email } => {
            if !database.delete_account(email.trim()).await? {
                bail!("no account with the email {}", email.trim());
            }
            println!("Account {} deleted.", email.trim());
        }
        AccountCommand::List => {
            let accounts = database.list_accounts().await?;
            for account in &accounts {
                let created = account.created.map(|c| c.to_string()).unwrap_or_default();
                let roles: Vec<String> = account.roles.iter().map(|&r| role_name(r)).collect();
                println!("{:>6}  {:<40}  {:<19}  {}", account.id, account.email, created, roles.join(", "));
            }
            println!("{} account(s).", accounts.len());
        }
    }
    Ok(())
}
