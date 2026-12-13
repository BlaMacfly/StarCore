//! Game packet cipher used on the auth (23115) and world (24000) connections, ported from NexusForever's
//! `PacketCrypt` (itself based on Drake Fish's NxsEmu). Each packet is processed independently: the cipher keeps no
//! state between packets, so encrypting is a pure function of the key and the plaintext.

const KEY_SIZE: usize = 1024 / 8;
const MULTIPLIER: u64 = 0xAA7F_8EA9;
const MULTIPLIER_2: u32 = 0xAA7F_8EAA;
const KEY_INITIAL_VALUE: u64 = 0x718D_A907_4F2D_EB91;

/// Client build supported by StarCore (WildStar 1.7.8.16042).
pub const CLIENT_BUILD: u32 = 16042;
/// `AuthMessage` value sent in `ServerHello` and mixed into the initial key.
pub const AUTH_MESSAGE: u32 = 0x0979_98A0;

#[derive(Clone)]
pub struct PacketCrypt {
    key: [u8; KEY_SIZE],
    key_value: u64,
}

impl std::fmt::Debug for PacketCrypt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // the key is secret
        f.debug_struct("PacketCrypt").finish_non_exhaustive()
    }
}

impl PacketCrypt {
    pub fn new(key_integer: u64) -> Self {
        let mut key = [0u8; KEY_SIZE];
        let mut key_value = KEY_INITIAL_VALUE;
        let mut v2 = key_value.wrapping_add(key_integer).wrapping_mul(MULTIPLIER);
        for chunk in key.as_chunks_mut::<8>().0 {
            *chunk = v2.to_le_bytes();
            key_value = key_value.wrapping_add(v2).wrapping_mul(MULTIPLIER);
            v2 = key_integer.wrapping_add(v2).wrapping_mul(MULTIPLIER);
        }
        Self { key, key_value }
    }

    /// Cipher for the first exchanges of a connection, before the world session key is known.
    pub fn for_build(build: u32, auth_message: u32) -> Self {
        Self::new(key_from_build(build, auth_message))
    }

    /// Cipher of a world connection, keyed by the 16-byte session key issued by the auth server.
    pub fn for_session_key(session_key: &[u8; 16]) -> Self {
        Self::new(key_from_session_key(session_key))
    }

    pub fn encrypt(&self, data: &[u8]) -> Vec<u8> {
        self.apply(data, true)
    }

    pub fn decrypt(&self, data: &[u8]) -> Vec<u8> {
        self.apply(data, false)
    }

    fn apply(&self, data: &[u8], encrypt: bool) -> Vec<u8> {
        let mut state = self.key_value.to_le_bytes();
        let mut v4 = MULTIPLIER_2.wrapping_mul(data.len() as u32);
        let mut offset = 0usize;
        let mut output = Vec::with_capacity(data.len());
        for (i, &byte) in data.iter().enumerate() {
            let index = i % 8;
            if index == 0 {
                offset = ((v4 & 0xF) * 8) as usize;
                v4 = v4.wrapping_add(1);
            }
            let out = state[index] ^ byte ^ self.key[offset + index];
            output.push(out);
            // the chaining byte is always the ciphertext
            state[index] = if encrypt { out } else { byte };
        }
        output
    }
}

/// `PacketCrypt.GetKeyFromAuthBuildAndMessage`, generalised over the build and auth message.
pub fn key_from_build(build: u32, auth_message: u32) -> u64 {
    let mut key = KEY_INITIAL_VALUE.wrapping_add(0x5B88_D611_3961_9662).wrapping_mul(MULTIPLIER);
    key = key.wrapping_add(u64::from(build)).wrapping_mul(MULTIPLIER);
    key.wrapping_add(u64::from(auth_message)).wrapping_mul(MULTIPLIER)
}

/// `PacketCrypt.GetKeyFromTicket`.
pub fn key_from_session_key(session_key: &[u8; 16]) -> u64 {
    let mut key = KEY_INITIAL_VALUE;
    for &b in session_key {
        key = key.wrapping_add(u64::from(b)).wrapping_mul(MULTIPLIER);
    }
    key.wrapping_add(key_from_build(CLIENT_BUILD, AUTH_MESSAGE)).wrapping_mul(MULTIPLIER)
}
