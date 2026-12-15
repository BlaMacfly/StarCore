//! The world server (NexusForever's `WorldServer`), port 24000: the realm handshake, the character screen and the first
//! steps in a world peopled with the creatures of NexusForever's world database.
//!
//! - [`game_data`]: the game tables the world server reads, with [`customisation`], [`names`] and [`spell_data`];
//!   [`maps`]: the base maps;
//! - [`account`]: an account once logged in (tier, character slots, reward properties);
//! - [`character_list`]: the packets of the character screen;
//! - [`character_create`], [`character_delete`]: creating and deleting characters;
//! - [`realm_list`]: the realm selection screen;
//! - [`player`]: a character as it enters the world, and the messages that bring it there;
//! - [`inventory`]: its bags and what the client does with its items; [`items`]: what an equipped item gives;
//!   [`equipment`]: what equipping changes on the player, and who is told;
//! - [`entities`]: what the maps spawn from the world database (creatures, doors, mailboxes...);
//! - [`players`]: the characters in the world and the entities around them, who sees whom and what, movement and
//!   local chat;
//! - [`spell`]: casting spells; [`telegraph`]: the shapes they hit; [`damage`]: how much they deal; [`combat`]:
//!   targets, threat, damage taken, death and regeneration;
//! - [`currency`]: a character's currencies; [`prices`]: what items cost and sell for; [`loot`]: what creatures
//!   leave; [`vendor`]: vendor lists, purchases, sales and buybacks; [`trade`]: loot and vendors as a connection
//!   handles them;
//! - [`quest_data`]: the quest tables; [`quest`]: a character's quests; [`questing`]: quests as a connection handles
//!   them;
//! - [`mail`]: the letters of a character; [`mailing`]: the mail as a connection handles it, the letters of the
//!   commands and those whose time is over;
//! - [`game`]: a character in the world: entry, movement, chat, commands, inventory, spells, logout and save;
//! - [`session`], [`server`]: connections.

pub mod account;
pub mod ai;
pub mod character_create;
pub mod character_delete;
pub mod character_list;
pub mod chatting;
pub mod combat;
pub mod currency;
pub mod customisation;
pub mod damage;
pub mod death;
pub mod entities;
pub mod equipment;
pub mod friending;
pub mod friends;
pub mod game;
pub mod game_data;
pub mod grouping;
pub mod groups;
pub mod guilding;
pub mod guilds;
pub mod inventory;
pub mod items;
pub mod loot;
pub mod mail;
pub mod mailing;
pub mod maps;
pub mod names;
pub mod net_dictionary;
pub mod player;
pub mod players;
pub mod prices;
pub mod quest;
pub mod quest_data;
pub mod questing;
pub mod realm_list;
pub mod server;
pub mod session;
pub mod social;
pub mod spell;
pub mod spell_data;
pub mod telegraph;
pub mod trade;
pub mod vendor;
pub mod xp;

pub use game_data::GameData;
pub use server::{DEFAULT_PORT, serve};
pub use session::WorldConfig;
