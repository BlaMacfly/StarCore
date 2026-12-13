//! The world server (NexusForever's `WorldServer`), port 24000. So far: the realm handshake and the character screen.
//!
//! - [`game_data`]: the game tables the world server reads, with [`customisation`] and [`names`];
//! - [`account`]: an account once logged in (tier, character slots);
//! - [`character_list`]: the packets of the character screen;
//! - [`character_create`], [`character_delete`]: creating and deleting characters;
//! - [`realm_list`]: the realm selection screen;
//! - [`session`], [`server`]: connections.

pub mod account;
pub mod character_create;
pub mod character_delete;
pub mod character_list;
pub mod customisation;
pub mod game_data;
pub mod names;
pub mod realm_list;
pub mod server;
pub mod session;

pub use game_data::GameData;
pub use server::{DEFAULT_PORT, serve};
pub use session::WorldConfig;
