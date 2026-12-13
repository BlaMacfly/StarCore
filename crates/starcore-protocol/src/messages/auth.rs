//! Messages of the auth server (port 23115), from NexusForever's `NexusForever.Network.Auth`.
//!
//! Each message implements the trait its direction needs on the server, plus the opposite one for StarCore's test
//! client.

use super::shared::{read_guid, write_guid};
use crate::Guid;
use crate::bitstream::{BitReader, BitWriter, ReadError};
use crate::message::{ClientMessage, ClientMessageWrite, ServerMessage, ServerMessageRead};
use crate::opcode::Opcode;

/// CPU description sent by the client.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CpuInformation {
    pub manufacturer: String,
    pub name: String,
    pub description: String,
    pub family: u32,
    pub level: u32,
    pub revision: u32,
    pub max_clock_speed: u32,
    pub number_of_cores: u32,
}

/// GPU description sent by the client.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GpuInformation {
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub sub_sys_id: u32,
    pub revision: u32,
    pub adapter_ram_mb: u32,
}

/// Hardware description sent by the client.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HardwareInformation {
    pub cpu: CpuInformation,
    pub memory_physical: u32,
    pub gpu: GpuInformation,
    pub architecture: u32,
    pub os_version: u32,
    pub service_pack: u32,
    pub product_type: u32,
}

impl HardwareInformation {
    fn read(r: &mut BitReader<'_>) -> Result<Self, ReadError> {
        Ok(Self {
            cpu: CpuInformation {
                manufacturer: r.read_wide_string()?,
                name: r.read_wide_string()?,
                description: r.read_wide_string()?,
                family: r.read_u32()?,
                level: r.read_u32()?,
                revision: r.read_u32()?,
                max_clock_speed: r.read_u32()?,
                number_of_cores: r.read_u32()?,
            },
            memory_physical: r.read_u32()?,
            gpu: GpuInformation {
                name: r.read_wide_string()?,
                vendor_id: r.read_u32()?,
                device_id: r.read_u32()?,
                sub_sys_id: r.read_u32()?,
                revision: r.read_u32()?,
                adapter_ram_mb: r.read_u32()?,
            },
            architecture: r.read_u32()?,
            os_version: r.read_u32()?,
            service_pack: r.read_u32()?,
            product_type: r.read_u32()?,
        })
    }

    fn write(&self, w: &mut BitWriter) {
        w.write_wide_string(&self.cpu.manufacturer);
        w.write_wide_string(&self.cpu.name);
        w.write_wide_string(&self.cpu.description);
        w.write_u32(self.cpu.family);
        w.write_u32(self.cpu.level);
        w.write_u32(self.cpu.revision);
        w.write_u32(self.cpu.max_clock_speed);
        w.write_u32(self.cpu.number_of_cores);
        w.write_u32(self.memory_physical);
        w.write_wide_string(&self.gpu.name);
        w.write_u32(self.gpu.vendor_id);
        w.write_u32(self.gpu.device_id);
        w.write_u32(self.gpu.sub_sys_id);
        w.write_u32(self.gpu.revision);
        w.write_u32(self.gpu.adapter_ram_mb);
        w.write_u32(self.architecture);
        w.write_u32(self.os_version);
        w.write_u32(self.service_pack);
        w.write_u32(self.product_type);
    }
}

/// The client's login request to the auth server, with the game token obtained from STS.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientHelloAuth {
    pub build: u32,
    pub crypt_key_integer: u64,
    /// The account email, as typed by the player.
    pub account: String,
    pub uuid_1: Guid,
    pub game_token: Guid,
    pub inet_address: u32,
    /// Raw `Language` value (see [`super::Language`]).
    pub language: u32,
    pub game_mode: u32,
    pub unused: u32,
    pub hardware: HardwareInformation,
    pub realm_data_center_id: u32,
}

impl ClientMessage for ClientHelloAuth {
    const OPCODE: Opcode = Opcode::ClientHelloAuth;

    fn read(r: &mut BitReader<'_>) -> Result<Self, ReadError> {
        Ok(Self {
            build: r.read_u32()?,
            crypt_key_integer: r.read_u64()?,
            account: r.read_fixed_wide_string()?,
            uuid_1: read_guid(r)?,
            game_token: read_guid(r)?,
            inet_address: r.read_u32()?,
            language: r.read_u32()?,
            game_mode: r.read_u32()?,
            unused: r.read_u32()?,
            hardware: HardwareInformation::read(r)?,
            realm_data_center_id: r.read_u32()?,
        })
    }
}

impl ClientMessageWrite for ClientHelloAuth {
    const OPCODE: Opcode = Opcode::ClientHelloAuth;

    fn write(&self, w: &mut BitWriter) {
        w.write_u32(self.build);
        w.write_u64(self.crypt_key_integer);
        w.write_fixed_wide_string(&self.account);
        write_guid(w, &self.uuid_1);
        write_guid(w, &self.game_token);
        w.write_u32(self.inet_address);
        w.write_u32(self.language);
        w.write_u32(self.game_mode);
        w.write_u32(self.unused);
        self.hardware.write(w);
        w.write_u32(self.realm_data_center_id);
    }
}

/// The login was accepted; realm messages and realm information follow.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerAuthAccepted {
    pub disconnected_for_lag: u32,
}

impl ServerMessage for ServerAuthAccepted {
    const OPCODE: Opcode = Opcode::ServerAuthAccepted;

    fn write(&self, w: &mut BitWriter) {
        w.write_u32(self.disconnected_for_lag);
    }
}

impl ServerMessageRead for ServerAuthAccepted {
    const OPCODE: Opcode = Opcode::ServerAuthAccepted;

    fn read(r: &mut BitReader<'_>) -> Result<Self, ReadError> {
        Ok(Self { disconnected_for_lag: r.read_u32()? })
    }
}

/// Reasons the auth server can give for refusing a login (NexusForever's `NpLoginResult`). The client shows a
/// localised message for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u32)]
pub enum LoginResult {
    #[default]
    ErrorUnknown = 0,
    Success = 1,
    ErrorDb = 2,
    ErrorUnknownDbCallback = 3,
    ErrorDuplicateLogin = 4,
    ErrorCannotGetNpConnection = 5,
    ErrorHandleClientLogin = 6,
    ErrorInitializeNcPlatformLogin = 7,
    ErrorNcPlatform = 8,
    ErrorInvalidData = 9,
    InvalidAuthenticationMethod = 10,
    ErrorStartTimeout = 11,
    ErrorFinishTimeout = 12,
    ErrorNoRoles = 13,
    ErrorInvalidToken = 16,
    ErrorNoDataCenterPermissions = 17,
    NoRealmsAvailableAtThisTime = 18,
    ClientServerVersionMismatch = 19,
    ErrorAccountBanned = 20,
    AccountSuspended = 21,
    ErrorGettingSubscription = 22,
    ErrorEmailAddressMismatch = 23,
    ErrorTwoStepVerificationRequired = 24,
    ErrorPaymentConfig = 25,
    ErrorInvalidClientIp = 26,
    ErrorRegionMismatch = 27,
}

impl LoginResult {
    pub fn from_u32(value: u32) -> Option<Self> {
        use LoginResult::*;
        Some(match value {
            0 => ErrorUnknown,
            1 => Success,
            2 => ErrorDb,
            3 => ErrorUnknownDbCallback,
            4 => ErrorDuplicateLogin,
            5 => ErrorCannotGetNpConnection,
            6 => ErrorHandleClientLogin,
            7 => ErrorInitializeNcPlatformLogin,
            8 => ErrorNcPlatform,
            9 => ErrorInvalidData,
            10 => InvalidAuthenticationMethod,
            11 => ErrorStartTimeout,
            12 => ErrorFinishTimeout,
            13 => ErrorNoRoles,
            16 => ErrorInvalidToken,
            17 => ErrorNoDataCenterPermissions,
            18 => NoRealmsAvailableAtThisTime,
            19 => ClientServerVersionMismatch,
            20 => ErrorAccountBanned,
            21 => AccountSuspended,
            22 => ErrorGettingSubscription,
            23 => ErrorEmailAddressMismatch,
            24 => ErrorTwoStepVerificationRequired,
            25 => ErrorPaymentConfig,
            26 => ErrorInvalidClientIp,
            27 => ErrorRegionMismatch,
            _ => return None,
        })
    }
}

/// The login was refused.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServerAuthDenied {
    pub result: LoginResult,
    /// Inserted by the client in the localised message of some results.
    pub error_value: u32,
    /// Remaining suspension, for [`LoginResult::AccountSuspended`].
    pub suspended_days: f32,
}

impl ServerMessage for ServerAuthDenied {
    const OPCODE: Opcode = Opcode::ServerAuthDenied;

    fn write(&self, w: &mut BitWriter) {
        w.write_u32(self.result as u32);
        w.write_u32(self.error_value);
        w.write_f32(self.suspended_days);
    }
}

impl ServerMessageRead for ServerAuthDenied {
    const OPCODE: Opcode = Opcode::ServerAuthDenied;

    fn read(r: &mut BitReader<'_>) -> Result<Self, ReadError> {
        Ok(Self {
            result: LoginResult::from_u32(r.read_u32()?).ok_or(ReadError::InvalidValue("login result"))?,
            error_value: r.read_u32()?,
            suspended_days: r.read_f32()?,
        })
    }
}

/// One realm message: its texts, indexed by the client's language index (0 English, 1 German… as stored in
/// `server_message.language`); the client picks its own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RealmMessage {
    pub index: u32,
    pub messages: Vec<String>,
}

/// Messages shown by the client after login (message of the day…), from the `server_message` table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerRealmMessages {
    pub messages: Vec<RealmMessage>,
}

impl ServerMessage for ServerRealmMessages {
    const OPCODE: Opcode = Opcode::ServerRealmMessages;

    fn write(&self, w: &mut BitWriter) {
        w.write_u32(self.messages.len() as u32);
        for message in &self.messages {
            w.write_u32(message.index);
            w.write_bits(message.messages.len() as u64, 8);
            for text in &message.messages {
                w.write_wide_string(text);
            }
        }
    }
}

impl ServerMessageRead for ServerRealmMessages {
    const OPCODE: Opcode = Opcode::ServerRealmMessages;

    fn read(r: &mut BitReader<'_>) -> Result<Self, ReadError> {
        let count = r.read_u32()?;
        let mut messages = Vec::new();
        for _ in 0..count {
            let index = r.read_u32()?;
            let texts = r.read_bits(8)?;
            let messages_of_index = (0..texts).map(|_| r.read_wide_string()).collect::<Result<_, _>>()?;
            messages.push(RealmMessage { index, messages: messages_of_index });
        }
        Ok(Self { messages })
    }
}

/// Realm type (2 bits).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum RealmType {
    #[default]
    Pve = 0,
    Pvp = 1,
}

/// Where to connect next: the world server's address and the session key that authenticates the client there.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerRealmInfo {
    /// IPv4 address as a big-endian integer (127.0.0.1 is `0x7F000001`).
    pub address: u32,
    pub port: u16,
    pub session_key: [u8; 16],
    pub account_id: u32,
    pub realm_name: String,
    /// `RealmFlag` bits (0x10: faction restricted).
    pub flags: u32,
    pub realm_type: RealmType,
    /// 21 bits.
    pub note_text_id: u32,
}

impl ServerMessage for ServerRealmInfo {
    const OPCODE: Opcode = Opcode::ServerRealmInfo;

    fn write(&self, w: &mut BitWriter) {
        w.write_u32(self.address);
        w.write_u16(self.port);
        w.write_bytes(&self.session_key);
        w.write_u32(self.account_id);
        w.write_wide_string(&self.realm_name);
        w.write_u32(self.flags);
        w.write_bits(self.realm_type as u64, 2);
        w.write_bits(self.note_text_id.into(), 21);
    }
}

impl ServerMessageRead for ServerRealmInfo {
    const OPCODE: Opcode = Opcode::ServerRealmInfo;

    fn read(r: &mut BitReader<'_>) -> Result<Self, ReadError> {
        Ok(Self {
            address: r.read_u32()?,
            port: r.read_u16()?,
            session_key: r.read_bytes(16)?.try_into().map_err(|_| ReadError::UnexpectedEnd)?,
            account_id: r.read_u32()?,
            realm_name: r.read_wide_string()?,
            flags: r.read_u32()?,
            realm_type: if r.read_bits(2)? == 1 { RealmType::Pvp } else { RealmType::Pve },
            note_text_id: r.read_bits(21)? as u32,
        })
    }
}
