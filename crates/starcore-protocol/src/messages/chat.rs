//! Chat messages, from NexusForever's `NexusForever.Network.World` (`Message/Model/Chat` and `Chat/Model`).

use crate::bitstream::{BitReader, BitWriter, ReadError};
use crate::messages::world::Identity;
use crate::{Field, Message};

/// A chat channel: 14-bit `ChatChannelType` and, for custom channels, its id.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct Channel {
    #[field(bits = 14)]
    pub channel_type: u16,
    pub chat_id: u64,
}

/// A linked item with all its details (`ChatFormatItemFull`).
#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct ItemFull {
    pub item_guid: u64,
    #[field(bits = 18)]
    pub item2_id: u32,
    pub maker_character_id: u64,
    pub circuit_data: u64,
    pub rune_data: u32,
    pub threshold_data: u64,
    pub unknown1: u32,
    pub world_requirements: u32,
    pub unknown2: u8,
    #[field(bits = 18)]
    pub world_requirement_item2_id: u32,
    #[field(count = 3)]
    pub charge_amounts: Vec<f32>,
    #[field(count = 4)]
    pub rune_slot_item2_ids: Vec<u32>,
}

/// What a formatted part of a chat message is (`ChatFormatType` and its model).
#[derive(Debug, Clone, PartialEq)]
pub enum ChatFormatModel {
    Format0 {
        unknown: bool,
    },
    /// NexusForever quirk (also for `Profanity`): the seed is read as 14 bits and written as 32.
    Alien {
        random_text_seed: u32,
    },
    Roleplay {
        unknown: bool,
    },
    Format3 {
        unknown: bool,
    },
    ItemId {
        item2_id: u32,
    },
    QuestId {
        quest2_id: u16,
    },
    ArchiveArticle {
        archive_article_id: u16,
    },
    Profanity {
        random_text_seed: u32,
    },
    ItemFull(ItemFull),
    ItemGuid {
        item_guid: u64,
    },
    NavPoint {
        map_zone_id: u16,
        x: f32,
        y: f32,
    },
    Loot {
        loot_unit_id: u32,
    },
}

impl ChatFormatModel {
    pub fn format_type(&self) -> u8 {
        match self {
            Self::Format0 { .. } => 0,
            Self::Alien { .. } => 1,
            Self::Roleplay { .. } => 2,
            Self::Format3 { .. } => 3,
            Self::ItemId { .. } => 4,
            Self::QuestId { .. } => 5,
            Self::ArchiveArticle { .. } => 6,
            Self::Profanity { .. } => 7,
            Self::ItemFull(_) => 8,
            Self::ItemGuid { .. } => 9,
            Self::NavPoint { .. } => 10,
            Self::Loot { .. } => 11,
        }
    }

    fn write(&self, w: &mut BitWriter) {
        match self {
            Self::Format0 { unknown } | Self::Roleplay { unknown } | Self::Format3 { unknown } => {
                w.write_bool(*unknown)
            }
            Self::Alien { random_text_seed } | Self::Profanity { random_text_seed } => w.write_u32(*random_text_seed),
            Self::ItemId { item2_id } => w.write_bits(u64::from(*item2_id), 18),
            Self::QuestId { quest2_id } => w.write_bits(u64::from(*quest2_id), 15),
            Self::ArchiveArticle { archive_article_id } => w.write_bits(u64::from(*archive_article_id), 14),
            Self::ItemFull(item) => item.write_field(w, None),
            Self::ItemGuid { item_guid } => w.write_u64(*item_guid),
            Self::NavPoint { map_zone_id, x, y } => {
                w.write_bits(u64::from(*map_zone_id), 14);
                w.write_f32(*x);
                w.write_f32(*y);
            }
            Self::Loot { loot_unit_id } => w.write_u32(*loot_unit_id),
        }
    }

    fn read(format_type: u8, r: &mut BitReader<'_>) -> Result<Self, ReadError> {
        Ok(match format_type {
            0 => Self::Format0 { unknown: r.read_bool()? },
            1 => Self::Alien { random_text_seed: r.read_bits(14)? as u32 },
            2 => Self::Roleplay { unknown: r.read_bool()? },
            3 => Self::Format3 { unknown: r.read_bool()? },
            4 => Self::ItemId { item2_id: r.read_bits(18)? as u32 },
            5 => Self::QuestId { quest2_id: r.read_bits(15)? as u16 },
            6 => Self::ArchiveArticle { archive_article_id: r.read_bits(14)? as u16 },
            7 => Self::Profanity { random_text_seed: r.read_bits(14)? as u32 },
            8 => Self::ItemFull(ItemFull::read_field(r, None)?),
            9 => Self::ItemGuid { item_guid: r.read_u64()? },
            10 => Self::NavPoint { map_zone_id: r.read_bits(14)? as u16, x: r.read_f32()?, y: r.read_f32()? },
            11 => Self::Loot { loot_unit_id: r.read_u32()? },
            _ => return Err(ReadError::InvalidValue("chat format type")),
        })
    }
}

/// A formatted part of a chat message, between two character indexes.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatFormat {
    pub start_index: u16,
    pub stop_index: u16,
    pub model: ChatFormatModel,
}

impl Field for ChatFormat {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_bits(u64::from(self.model.format_type()), 4);
        w.write_u16(self.start_index);
        w.write_u16(self.stop_index);
        self.model.write(w);
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let format_type = r.read_bits(4)? as u8;
        let start_index = r.read_u16()?;
        let stop_index = r.read_u16()?;
        Ok(Self { start_index, stop_index, model: ChatFormatModel::read(format_type, r)? })
    }
}

/// A chat message from the client. Messages starting with `!` are commands.
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(client, opcode = ClientChat)]
pub struct ClientChat {
    pub channel: Channel,
    pub message: String,
    #[field(count = 5)]
    pub formats: Vec<ChatFormat>,
    /// Incremented by the client, echoed by `ServerChatAccept` and `ServerChatResult`.
    pub chat_message_id: u16,
}

/// A chat message for the client.
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerChat)]
pub struct ServerChat {
    pub channel: Channel,
    pub gm: bool,
    pub from_self: bool,
    pub auto_response: bool,
    /// The sender across realms; NexusForever leaves it empty for local chat (say, yell, emote).
    pub from: Identity,
    pub from_name: String,
    pub from_realm: String,
    /// `AccountPresenceState`.
    #[field(bits = 3)]
    pub presence_state: u8,
    pub text: String,
    #[field(count = 5)]
    pub formats: Vec<ChatFormat>,
    pub cross_faction: bool,
    /// Always 0.
    pub chat_message_id: u16,
    /// The sender's unit (written as 32 bits).
    #[field(bits = 32)]
    pub unit_id: u64,
    pub premium_tier: u8,
}

/// Confirms a chat message to its sender.
#[derive(Debug, Clone, PartialEq, Message)]
#[message(server, opcode = ServerChatAccept)]
pub struct ServerChatAccept {
    pub chat_message_id: u16,
    pub gm: bool,
    /// Item links, written without their format header.
    #[field(count = 5)]
    pub formats: Vec<ItemFull>,
    pub sender_name: String,
    pub realm_name: String,
    pub unit_id: u32,
    /// NexusForever: 1.
    pub premium_tier: u8,
}

/// NexusForever's defaults: no item links, premium tier 1.
impl Default for ServerChatAccept {
    fn default() -> Self {
        Self {
            chat_message_id: 0,
            gm: false,
            formats: Vec::new(),
            sender_name: String::new(),
            realm_name: String::new(),
            unit_id: 0,
            premium_tier: 1,
        }
    }
}

/// Refuses a chat message (the client removes it from its log).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerChatResult)]
pub struct ServerChatResult {
    pub channel: Channel,
    /// `ChatResult`.
    #[field(bits = 5)]
    pub chat_result: u8,
    pub chat_message_id: u16,
}

/// `ChatResult` values.
pub mod chat_result {
    pub const OK: u8 = 0;
    pub const DOESNT_EXIST: u8 = 1;
    pub const BAD_PASSWORD: u8 = 2;
    pub const NO_PERMISSIONS: u8 = 3;
    pub const NO_SPEAKING: u8 = 4;
    pub const THROTTLED: u8 = 6;
    pub const NOT_IN_GROUP: u8 = 8;
    pub const NOT_IN_GUILD: u8 = 9;
    pub const NOT_IN_SOCIETY: u8 = 10;
    pub const NOT_GUILD_OFFICER: u8 = 11;
    pub const ALREADY_MEMBER: u8 = 12;
    pub const BAD_NAME: u8 = 13;
    pub const NOT_MEMBER: u8 = 14;
    pub const NOT_IN_WAR_PARTY: u8 = 15;
    pub const NOT_WAR_PARTY_OFFICER: u8 = 16;
    pub const INVALID_MESSAGE_TEXT: u8 = 17;
    pub const INVALID_PASSWORD_TEXT: u8 = 18;
    pub const INVALID_CHARACTER_NAME: u8 = 20;
    pub const TOO_MANY_CUSTOM_CHANNELS: u8 = 23;
}

/// `ChatChannelAction` values.
pub mod chat_action {
    pub const PASS_OWNER: u8 = 1;
    pub const ADD_MODERATOR: u8 = 2;
    pub const REMOVE_MODERATOR: u8 = 3;
    pub const MUTED: u8 = 4;
    pub const UNMUTED: u8 = 5;
    pub const KICKED: u8 = 6;
    pub const ADD_PASSWORD: u8 = 8;
    pub const REMOVE_PASSWORD: u8 = 9;
}

/// `ChatChannelLeaveReason` values.
pub mod leave_reason {
    pub const LEAVE: u8 = 0;
    pub const KICKED: u8 = 1;
}

/// `ChatChannelMemberFlags`.
pub mod member_flags {
    pub const OWNER: u32 = 0x01;
    pub const MODERATOR: u32 = 0x02;
    pub const MUTED: u32 = 0x04;
}

/// A whisper to a character, or to an account friend.
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(client, opcode = ClientChatWhisper)]
pub struct ClientChatWhisper {
    pub to_name: String,
    pub to_realm_name: String,
    pub message: String,
    #[field(count = 5)]
    pub formats: Vec<ChatFormat>,
    pub chat_message_id: u16,
    pub is_account_whisper: bool,
}

/// A whisper that found nobody to hear it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerChatWhisperFail)]
pub struct ServerChatWhisperFail {
    pub character_to: String,
    pub is_account_whisper: bool,
    pub chat_message_id: u16,
}

/// Joining a custom channel, created if it does not exist.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientChatJoin)]
pub struct ClientChatJoin {
    /// `ChatChannelType`.
    #[field(bits = 14)]
    pub channel_type: u16,
    pub name: String,
    pub password: String,
    pub order: u32,
}

/// Why a channel could not be joined.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerChatJoinResult)]
pub struct ServerChatJoinResult {
    #[field(bits = 14)]
    pub channel_type: u16,
    pub name: String,
    /// [`chat_result`].
    #[field(bits = 5)]
    pub result: u8,
}

/// The character is in a channel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerChatJoin)]
pub struct ServerChatJoin {
    pub channel: Channel,
    pub name: String,
    pub member_count: u32,
    /// [`member_flags`].
    pub flags: u32,
    pub order: u32,
}

/// Leaving a channel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientChatLeave)]
pub struct ClientChatLeave {
    pub channel: Channel,
}

/// The character is no longer in a channel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerChatLeave)]
pub struct ServerChatLeave {
    pub channel: Channel,
    /// [`leave_reason`].
    #[field(bits = 2)]
    pub leave: u8,
}

/// Asking for the members of a channel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientChatList)]
pub struct ClientChatList {
    pub channel: Channel,
}

/// The members of a channel: their names, then their flags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatMembers(pub Vec<(String, u32)>);

impl Field for ChatMembers {
    fn write_field(&self, w: &mut BitWriter, _bits: Option<u32>) {
        w.write_bits(self.0.len() as u64, 32);
        self.0.iter().for_each(|(name, _)| w.write_wide_string(name));
        self.0.iter().for_each(|(_, flags)| w.write_bits(u64::from(*flags), 32));
    }
    fn read_field(r: &mut BitReader<'_>, _bits: Option<u32>) -> Result<Self, ReadError> {
        let count = r.read_bits(32)? as usize;
        if count > 10_000 {
            return Err(ReadError::InvalidValue("chat member count"));
        }
        let names = (0..count).map(|_| r.read_wide_string()).collect::<Result<Vec<_>, _>>()?;
        let flags = (0..count).map(|_| r.read_bits(32).map(|f| f as u32)).collect::<Result<Vec<_>, _>>()?;
        Ok(Self(names.into_iter().zip(flags).collect()))
    }
}

/// The members of a channel (NexusForever's `More` is not sent).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerChatList)]
pub struct ServerChatList {
    #[field(bits = 14)]
    pub channel_type: u16,
    pub chat_id: u64,
    pub members: ChatMembers,
}

/// Kicking a member of a custom channel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientChatKick)]
pub struct ClientChatKick {
    pub channel: Channel,
    pub character_name: String,
}

/// Making a member a moderator of a custom channel, or no longer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientChatModerator)]
pub struct ClientChatModerator {
    pub channel: Channel,
    pub character_name: String,
    pub make_moderator: bool,
}

/// Muting a member of a custom channel, or no longer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientChatMute)]
pub struct ClientChatMute {
    pub channel: Channel,
    pub character_name: String,
    pub muted: bool,
}

/// Handing a custom channel over to another member.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientChatOwner)]
pub struct ClientChatOwner {
    pub channel: Channel,
    pub character_name: String,
}

/// Setting or clearing the password of a custom channel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientChatPassword)]
pub struct ClientChatPassword {
    pub channel: Channel,
    pub password: String,
}

/// What a member did to a channel or to another member, for every member.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerChatAction)]
pub struct ServerChatAction {
    pub channel: Channel,
    pub name_actor: String,
    pub name_acted_on: String,
    /// [`chat_action`].
    #[field(bits = 4)]
    pub action: u8,
}

/// The zone of the zone channel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerChatZoneChange)]
pub struct ServerChatZoneChange {
    #[field(bits = 15)]
    pub world_zone_id: u16,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_round_trip_except_the_seeds() {
        let formats = [
            ChatFormatModel::ItemId { item2_id: 12345 },
            ChatFormatModel::NavPoint { map_zone_id: 7, x: 1.5, y: -2.0 },
            ChatFormatModel::ItemFull(ItemFull { item_guid: 9, charge_amounts: vec![1.0], ..Default::default() }),
        ];
        for model in formats {
            let format = ChatFormat { start_index: 1, stop_index: 4, model };
            let mut w = BitWriter::default();
            format.write_field(&mut w, None);
            let bytes = w.finish();
            assert_eq!(ChatFormat::read_field(&mut BitReader::new(&bytes), None).unwrap(), format);
        }
        // The seed is written as 32 bits but read as 14.
        let mut w = BitWriter::default();
        ChatFormat { start_index: 0, stop_index: 0, model: ChatFormatModel::Alien { random_text_seed: 3 } }
            .write_field(&mut w, None);
        assert_eq!(w.finish().len(), 9, "4 + 16 + 16 + 32 = 68 bits");
    }
}
