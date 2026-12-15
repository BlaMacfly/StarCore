//! Mail, from NexusForever's `NexusForever.Network.World` (`Message/Model/Mail`).

use crate::messages::world::Identity;
use crate::{Field, Message};

/// How many items a letter can carry: `ClientMailSend` always has as many slots.
pub const MAX_ATTACHMENTS: usize = 10;

/// `DeliverySpeed` (2 bits).
pub mod delivery_speed {
    pub const INSTANT: u8 = 0;
    pub const HOUR: u8 = 1;
    pub const DAY: u8 = 2;
}

/// `SenderType` (32 bits).
pub mod sender_type {
    pub const PLAYER: u32 = 0;
    pub const CREATURE: u32 = 1;
    pub const GM: u32 = 2;
    pub const COMMODITY_AUCTION: u32 = 4;
    pub const ITEM_AUCTION: u32 = 5;
    pub const ACCOUNT_ITEM: u32 = 6;
}

/// `ContentType` (14 bits): how the client lays the letter out.
pub mod content_type {
    pub const PLAYER_MESSAGE: u16 = 0;
    pub const AUCTION_WON: u16 = 5;
    pub const AUCTION_EXPIRED: u16 = 7;
    pub const ACCOUNT_ITEM: u16 = 23;
}

/// `MailFlag` (32 bits).
pub mod mail_flags {
    pub const IS_READ: u32 = 0x02;
    pub const IS_SAVED: u32 = 0x04;
    pub const NOT_RETURNABLE: u32 = 0x08;
    pub const NO_EXPIRY: u32 = 0x20;
    pub const IS_GIFT: u32 = 0x40;
}

/// What a `ServerMailResult` answers (its `Action`), as NexusForever fills it in. The client refreshes its letters
/// on 2 and 3.
pub mod action {
    /// A letter sent, and a letter returned.
    pub const SEND: u32 = 1;
    pub const TAKE_CASH: u32 = 2;
    pub const PAY_COD: u32 = 3;
    pub const DELETE: u32 = 5;
}

/// The `GenericError` values of the mail (8 bits).
pub mod mail_error {
    pub const OK: u8 = 0x00;
    pub const ITEM_INVENTORY_FULL: u8 = 0x1B;
    pub const CANNOT_FIND_PLAYER: u8 = 0x35;
    pub const FAILED_TO_CREATE: u8 = 0x36;
    pub const BUSY: u8 = 0x40;
    pub const MAIL_BOX_OUT_OF_RANGE: u8 = 0x41;
    pub const NO_ATTACHMENT: u8 = 0x42;
    pub const INSUFFICIENT_FUNDS: u8 = 0x43;
    pub const INVALID_INVENTORY_SLOT: u8 = 0x44;
    pub const UNIQUE_EXISTS: u8 = 0x45;
    pub const CANNOT_DELETE: u8 = 0x46;
    pub const DOES_NOT_EXIST: u8 = 0x47;
    pub const CANNOT_TRANSFER_ITEM: u8 = 0x5B;
    pub const INVALID_TEXT: u8 = 0x5C;
    pub const CANNOT_HAVE_COD_AND_GIFT: u8 = 0x5D;
    pub const INVALID_DELIVERY_SPEED: u8 = 0x65;
    pub const CANNOT_RETURN: u8 = 0x77;
    pub const CANNOT_MAIL_SELF: u8 = 0x78;
    pub const SQUELCHED: u8 = 0x86;
    pub const CANNOT_SEND_ATTACHMENTS: u8 = 0x9E;
}

// ---------------------------------------------------------------- from the client

/// Sends a letter.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientMailSend)]
pub struct ClientMailSend {
    pub name: String,
    pub realm: String,
    pub subject: String,
    pub message: String,
    pub credits_sent: u64,
    /// What the recipient must pay for the attachments.
    pub cash_on_delivery: u64,
    /// [`delivery_speed`].
    #[field(bits = 2)]
    pub delivery_speed: u8,
    pub mailbox_unit_id: u32,
    /// The ids of the attached items (0: none).
    pub items: [u64; MAX_ATTACHMENTS],
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientMailDelete)]
pub struct ClientMailDelete {
    pub mail_ids: Vec<u64>,
}

/// Letters read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientMailOpen)]
pub struct ClientMailOpen {
    pub mail_ids: Vec<u64>,
}

/// Pays what a letter asks for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientMailPayCod)]
pub struct ClientMailPayCod {
    pub mail_id: u64,
    pub mailbox_unit_id: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientMailReturn)]
pub struct ClientMailReturn {
    pub mail_id: u64,
}

/// Takes the credits and attachments of several letters (NexusForever does not handle it).
#[derive(Debug, Clone, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientMailTakeAllFromSelection)]
pub struct ClientMailTakeAllFromSelection {
    pub mail_ids: Vec<u64>,
    pub mailbox_unit_id: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientMailTakeAttachment)]
pub struct ClientMailTakeAttachment {
    pub mail_id: u64,
    /// The attachment's place among those left in the letter.
    pub index: u32,
    pub mailbox_unit_id: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(client, opcode = ClientMailTakeCash)]
pub struct ClientMailTakeCash {
    pub mail_id: u64,
    pub mailbox_unit_id: u32,
}

// ---------------------------------------------------------------- to the client

/// An item in a letter (NexusForever fills in the first three values only).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Field)]
pub struct MailAttachment {
    #[field(bits = 18)]
    pub item2_id: u32,
    pub stack_count: u32,
    pub charges: u32,
    pub random_circuit_data: u64,
    pub random_glyph_data: u32,
    pub threshold_data: u64,
    /// `Unknown7`.
    #[field(bits = 18)]
    pub unknown7: u32,
    pub microchip_item2_ids: [u32; 5],
    pub glyph_item2_ids: [u32; 8],
}

#[derive(Debug, Clone, Default, PartialEq, Field)]
pub struct MailEntry {
    pub mail_id: u64,
    /// [`sender_type`].
    pub sender_type: u32,
    /// [`content_type`].
    #[field(bits = 14)]
    pub content_type: u16,
    pub subject: String,
    pub message: String,
    /// A `LocalizedText` id; when set, the client leaves `subject` out.
    #[field(bits = 21)]
    pub subject_text_id: u32,
    /// A `LocalizedText` id; when set, the client leaves `message` out.
    #[field(bits = 21)]
    pub body_text_id: u32,
    #[field(bits = 18)]
    pub from_creature_id: u32,
    /// `CurrencySentType`: NexusForever always writes 0, for credits too.
    #[field(bits = 4)]
    pub currency_type: u8,
    pub currency_amount: u64,
    pub cash_on_delivery: u64,
    pub expiry_days: f32,
    /// [`mail_flags`].
    pub flags: u32,
    pub sender: Identity,
    pub attachments: Vec<MailAttachment>,
}

/// Letters added to the client's, or changed.
#[derive(Debug, Clone, Default, PartialEq, Message)]
#[message(server, opcode = ServerMailAvailable)]
pub struct ServerMailAvailable {
    pub new_mail: bool,
    pub mails: Vec<MailEntry>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerMailResult)]
pub struct ServerMailResult {
    /// [`action`].
    pub action: u32,
    pub mail_id: u64,
    /// [`mail_error`].
    pub result: u8,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerMailTakeAttachment)]
pub struct ServerMailTakeAttachment {
    pub mail_id: u64,
    /// [`mail_error`].
    pub result: u8,
    pub index: u32,
}

/// A letter gone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Message)]
#[message(server, opcode = ServerMailUnavailable)]
pub struct ServerMailUnavailable {
    pub mail_id: u64,
}
