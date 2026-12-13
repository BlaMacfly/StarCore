//! Cryptography of the WildStar 1.7.8.16042 protocol, bit-exact with NexusForever's `NexusForever.Cryptography`.
//!
//! - [`srp6`]: password verifiers and the SRP6 key exchange of the STS login server;
//! - [`rc4`]: the RC4 stream cipher of the STS connection after login;
//! - [`packet_crypt`]: the per-packet cipher of the auth and world connections.
//!
//! Correctness is checked against vectors recorded from NexusForever's own assemblies
//! (`vectors/nexusforever-16042.json`, produced by `tools/reference-vectors`).

pub mod packet_crypt;
pub mod rc4;
pub mod srp6;

pub use packet_crypt::PacketCrypt;
pub use rc4::Rc4;

/// `N` bytes from the operating system's secure random source.
pub fn random_bytes<const N: usize>() -> Result<[u8; N], getrandom::Error> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes)?;
    Ok(bytes)
}
