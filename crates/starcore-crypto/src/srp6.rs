//! WildStar's SRP6 variant, ported from NexusForever's `Srp6Provider` and `PasswordProvider`.
//!
//! Every big integer is handled the way .NET's `BigInteger(bytes, isUnsigned: true)` and
//! `ToByteArray(isUnsigned: true)` handle it: little-endian, minimal length (high zero bytes stripped).
//! `num_bigint::BigUint::{from,to}_bytes_le` have exactly these semantics, which keeps every hash byte-identical with the
//! C# implementation, and therefore with the client.
//!
//! The server side ([`Srp6Server`]) is what the STS server runs. The client side ([`Srp6Client`]) mirrors what the
//! WildStar client does; StarCore uses it in tests and in its headless test client.

use num_bigint::BigUint;
use num_traits::Zero;
use sha2::{Digest, Sha256};

/// Prime modulus N, little-endian, as written in `Srp6Provider.N`.
const N_LE: [u8; 128] = [
    0xE3, 0x06, 0xEB, 0xC0, 0x2F, 0x1D, 0xC6, 0x9F, 0x5B, 0x43, 0x76, 0x83, 0xFE, 0x38, 0x51, 0xFD, 0x9A, 0xAA, 0x6E,
    0x97, 0xF4, 0xCB, 0xD4, 0x2F, 0xC0, 0x6C, 0x72, 0x05, 0x3C, 0xBC, 0xED, 0x68, 0xEC, 0x57, 0x0E, 0x66, 0x66, 0xF5,
    0x29, 0xC5, 0x85, 0x18, 0xCF, 0x7B, 0x29, 0x9B, 0x55, 0x82, 0x49, 0x5D, 0xB1, 0x69, 0xAD, 0xF4, 0x8E, 0xCE, 0xB6,
    0xD6, 0x54, 0x61, 0xB4, 0xD7, 0xC7, 0x5D, 0xD1, 0xDA, 0x89, 0x60, 0x1D, 0x5C, 0x49, 0x8E, 0xE4, 0x8B, 0xB9, 0x50,
    0xE2, 0xD8, 0xD5, 0xE0, 0xE0, 0xC6, 0x92, 0xD6, 0x13, 0x48, 0x3B, 0x38, 0xD3, 0x81, 0xEA, 0x96, 0x74, 0xDF, 0x74,
    0xD6, 0x76, 0x65, 0x25, 0x9C, 0x4C, 0x31, 0xA2, 0x9E, 0x0B, 0x3C, 0xFF, 0x75, 0x87, 0x61, 0x72, 0x60, 0xE8, 0xC5,
    0x8F, 0xFA, 0x0A, 0xF8, 0x33, 0x9C, 0xD6, 0x8D, 0xB3, 0xAD, 0xB9, 0x0A, 0xAF, 0xEE,
];

/// Size in bytes of the server's secret exponent `b` (`RandomProvider.GetUnsignedBigInteger(128)`).
pub const SERVER_SECRET_LEN: usize = 128;
/// Size in bytes of the salt generated for new accounts (`PasswordProvider`).
pub const SALT_LEN: usize = 16;

fn modulus() -> BigUint {
    BigUint::from_bytes_le(&N_LE)
}

fn generator() -> BigUint {
    BigUint::from(2u32)
}

/// Errors raised by the key exchange; all of them mean "reject this login".
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Srp6Error {
    #[error("public value is a multiple of N")]
    InvalidPublicValue,
    #[error("key exchange step called out of order")]
    OutOfOrder,
    #[error("shared secret too short to derive a session key")]
    DegenerateSecret,
}

/// `.NET BigInteger.ToByteArray(isUnsigned: true)`: minimal little-endian bytes, `[0]` for zero.
pub fn unsigned_bytes(n: &BigUint) -> Vec<u8> {
    n.to_bytes_le()
}

/// `.NET BigInteger.ToByteArray()` (signed) of a non-negative value: an extra zero byte when the top bit is set.
pub fn signed_bytes(n: &BigUint) -> Vec<u8> {
    let mut bytes = n.to_bytes_le();
    if bytes.last().is_some_and(|b| b & 0x80 != 0) {
        bytes.push(0);
    }
    bytes
}

/// `ReverseBytesAsUInt32`: reverses the order of the 4-byte groups, in place. Replicates the C# loop exactly, including
/// its behaviour on lengths that are not a multiple of 4.
fn reverse_u32_groups(bytes: &mut [u8]) {
    let len = bytes.len() as isize;
    let mut i = 0isize;
    let mut j = len - 4;
    while i < len / 2 {
        for k in 0..4 {
            bytes.swap((i + k) as usize, (j + k) as usize);
        }
        i += 4;
        j -= 4;
    }
}

/// `Srp6Provider.Hash`: SHA-256 over each integer's unsigned bytes, each padded with zeros to a multiple of 4 bytes.
fn hash(reverse: bool, integers: &[&BigUint]) -> BigUint {
    let mut sha = Sha256::new();
    for n in integers {
        let mut bytes = unsigned_bytes(n);
        let padding = bytes.len() % 4;
        if padding != 0 {
            bytes.resize(bytes.len() + 4 - padding, 0);
        }
        sha.update(&bytes);
    }
    let mut digest = sha.finalize().to_vec();
    if reverse {
        reverse_u32_groups(&mut digest);
    }
    BigUint::from_bytes_le(&digest)
}

/// `Srp6Provider.ShaInterleave`, a variable length SHA_Interleave (RFC 2945) with the client's quirks: only the most
/// significant bytes up to the first zero byte of the little-endian secret are used, or 4 bytes when there is none.
fn sha_interleave(secret: &BigUint) -> Result<BigUint, Srp6Error> {
    let key_bytes = unsigned_bytes(secret);
    let t: Vec<u8> = key_bytes.iter().rev().copied().collect();

    let mut length = 4usize;
    if let Some(first_zero) = key_bytes.iter().position(|&b| b == 0)
        && (first_zero as isize) < t.len() as isize - 4
    {
        length = t.len() - first_zero;
    }
    if length > t.len() {
        return Err(Srp6Error::DegenerateSecret);
    }

    let e: Vec<u8> = (0..length / 2).map(|i| t[i * 2]).collect();
    let f: Vec<u8> = (0..length / 2).map(|i| t[i * 2 + 1]).collect();
    let g = Sha256::digest(&e);
    let h = Sha256::digest(&f);

    let mut k = [0u8; 64];
    for i in 0..32 {
        k[i * 2] = g[i];
        k[i * 2 + 1] = h[i];
    }
    Ok(BigUint::from_bytes_le(&k))
}

/// x = H(s, SHA256("identity:password")), the private key derived from the password.
fn private_key(salt: &[u8], identity: &str, password: &str) -> BigUint {
    let p = Sha256::digest(format!("{identity}:{password}").as_bytes());
    hash(true, &[&BigUint::from_bytes_le(salt), &BigUint::from_bytes_le(&p)])
}

/// M1 = H(H(N) xor H(g), H(I), s, A, B, K), the client's evidence message.
fn client_evidence(identity: &[u8], salt: &BigUint, a: &BigUint, b: &BigUint, key: &BigUint) -> BigUint {
    let identity_hash = BigUint::from_bytes_le(&Sha256::digest(identity));
    let ng = hash(false, &[&modulus()]) ^ hash(false, &[&generator()]);
    hash(false, &[&ng, &identity_hash, salt, a, b, key])
}

/// M2 = H(A, M1, K) with its 4-byte groups reversed, the server's evidence message.
fn server_evidence(a: &BigUint, m1: &BigUint, key: &BigUint) -> Vec<u8> {
    let mut bytes = unsigned_bytes(&hash(true, &[a, m1, key]));
    reverse_u32_groups(&mut bytes);
    bytes
}

/// NexusForever's identity normalisation for verifiers: the email, lower-cased.
pub fn normalise_identity(email: &str) -> String {
    email.to_lowercase()
}

/// Password verifier with the signed byte encoding (`Srp6Provider.GenerateVerifier`), as stored in `account.v`.
/// `identity` must already be normalised (see [`normalise_identity`]).
pub fn generate_verifier(salt: &[u8], identity: &str, password: &str) -> Vec<u8> {
    let x = private_key(salt, identity, password);
    signed_bytes(&generator().modpow(&x, &modulus()))
}

/// Salt and verifier for a new account, upper-case hex like `PasswordProvider.GenerateSaltAndVerifier`
/// (the `account.s` and `account.v` columns).
pub fn generate_salt_and_verifier(email: &str, password: &str) -> Result<(String, String), getrandom::Error> {
    let salt = crate::random_bytes::<SALT_LEN>()?;
    let verifier = generate_verifier(&salt, &normalise_identity(email), password);
    Ok((hex::encode_upper(salt), hex::encode_upper(verifier)))
}

/// One server-side SRP6 exchange (STS `/Auth/LoginStart`, then `/Auth/KeyData`).
pub struct Srp6Server {
    identity: Vec<u8>,
    salt: BigUint,
    verifier: BigUint,
    b: BigUint,
    big_b: BigUint,
    big_a: BigUint,
    secret: BigUint,
    session_key: BigUint,
    client_proof: BigUint,
}

impl std::fmt::Debug for Srp6Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // never print secrets
        f.debug_struct("Srp6Server").field("identity", &String::from_utf8_lossy(&self.identity)).finish_non_exhaustive()
    }
}

impl Srp6Server {
    /// Starts an exchange with a random server secret.
    ///
    /// `identity` is the login name exactly as the client sent it (NexusForever does not normalise it here);
    /// `salt` and `verifier` are the decoded `account.s` and `account.v` columns.
    pub fn new(identity: &str, salt: &[u8], verifier: &[u8]) -> Result<Self, getrandom::Error> {
        let b = crate::random_bytes::<SERVER_SECRET_LEN>()?;
        Ok(Self::with_secret(identity, salt, verifier, &b))
    }

    /// Starts an exchange with a given server secret `b` (little-endian). Deterministic: for tests.
    pub fn with_secret(identity: &str, salt: &[u8], verifier: &[u8], b: &[u8]) -> Self {
        let n = modulus();
        let g = generator();
        let verifier = BigUint::from_bytes_le(verifier);
        let b = BigUint::from_bytes_le(b);
        let k = hash(true, &[&n, &g]);
        let big_b = (k * &verifier + g.modpow(&b, &n)) % &n;
        Self {
            identity: identity.as_bytes().to_vec(),
            salt: BigUint::from_bytes_le(salt),
            verifier,
            b,
            big_b,
            big_a: BigUint::zero(),
            secret: BigUint::zero(),
            session_key: BigUint::zero(),
            client_proof: BigUint::zero(),
        }
    }

    /// Server public value B, sent to the client in the `/Auth/LoginStart` reply.
    pub fn public_value(&self) -> Vec<u8> {
        unsigned_bytes(&self.big_b)
    }

    /// Processes the client's public value A and derives the shared secret and the session key K.
    /// Returns K, which also keys the RC4 streams of the STS connection.
    pub fn process_client_public_value(&mut self, client_a: &[u8]) -> Result<Vec<u8>, Srp6Error> {
        let n = modulus();
        let a = BigUint::from_bytes_le(client_a);
        if (&a % &n).is_zero() {
            return Err(Srp6Error::InvalidPublicValue);
        }
        let u = hash(true, &[&a, &self.big_b]);
        self.secret = (&a * self.verifier.modpow(&u, &n)).modpow(&self.b, &n);
        self.big_a = a;
        self.session_key = sha_interleave(&self.secret)?;
        Ok(unsigned_bytes(&self.session_key))
    }

    /// Checks the client's evidence message M1 (byte-exact comparison, as in C#).
    pub fn verify_client_proof(&mut self, client_m1: &[u8]) -> Result<bool, Srp6Error> {
        if self.big_a.is_zero() || self.secret.is_zero() {
            return Err(Srp6Error::OutOfOrder);
        }
        let expected = client_evidence(&self.identity, &self.salt, &self.big_a, &self.big_b, &self.session_key);
        if client_m1 != unsigned_bytes(&expected).as_slice() {
            return Ok(false);
        }
        self.client_proof = BigUint::from_bytes_le(client_m1);
        Ok(true)
    }

    /// Server evidence message M2, sent in the `/Auth/KeyData` reply once M1 is verified.
    pub fn server_proof(&self) -> Result<Vec<u8>, Srp6Error> {
        if self.big_a.is_zero() || self.client_proof.is_zero() || self.session_key.is_zero() {
            return Err(Srp6Error::OutOfOrder);
        }
        Ok(server_evidence(&self.big_a, &self.client_proof, &self.session_key))
    }
}

/// Values the client sends in `/Auth/KeyData`, plus what it needs to check the server's reply.
#[derive(Clone, PartialEq, Eq)]
pub struct Srp6ClientProof {
    /// Client public value A.
    pub public_value: Vec<u8>,
    /// Evidence message M1.
    pub evidence: Vec<u8>,
    /// Session key K (keys the RC4 streams).
    pub session_key: Vec<u8>,
    /// The M2 the server must answer with.
    pub expected_server_evidence: Vec<u8>,
}

impl std::fmt::Debug for Srp6ClientProof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Srp6ClientProof").finish_non_exhaustive()
    }
}

/// Client side of the exchange, as the WildStar client performs it.
#[derive(Debug)]
pub struct Srp6Client;

impl Srp6Client {
    /// Computes A, M1 and K from the server's salt and B, with a random client secret.
    pub fn respond(login: &str, password: &str, salt: &[u8], server_b: &[u8]) -> Result<Srp6ClientProof, Srp6Error> {
        let a = crate::random_bytes::<32>().map_err(|_| Srp6Error::DegenerateSecret)?;
        Self::respond_with_secret(login, password, salt, server_b, &a)
    }

    /// Same as [`Srp6Client::respond`] with a given client secret `a` (little-endian). Deterministic: for tests.
    pub fn respond_with_secret(
        login: &str,
        password: &str,
        salt: &[u8],
        server_b: &[u8],
        a: &[u8],
    ) -> Result<Srp6ClientProof, Srp6Error> {
        let n = modulus();
        let g = generator();
        let big_b = BigUint::from_bytes_le(server_b);
        if (&big_b % &n).is_zero() {
            return Err(Srp6Error::InvalidPublicValue);
        }
        let a = BigUint::from_bytes_le(a);
        let big_a = g.modpow(&a, &n);
        let x = private_key(salt, &normalise_identity(login), password);
        let k = hash(true, &[&n, &g]);
        let u = hash(true, &[&big_a, &big_b]);
        let kv = (k * g.modpow(&x, &n)) % &n;
        let base = ((&big_b % &n) + &n - kv) % &n;
        let secret = base.modpow(&(&a + &u * &x), &n);
        let session_key = sha_interleave(&secret)?;
        let salt = BigUint::from_bytes_le(salt);
        let m1 = client_evidence(login.as_bytes(), &salt, &big_a, &big_b, &session_key);
        Ok(Srp6ClientProof {
            public_value: unsigned_bytes(&big_a),
            evidence: unsigned_bytes(&m1),
            session_key: unsigned_bytes(&session_key),
            expected_server_evidence: server_evidence(&big_a, &m1, &session_key),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverse_groups_matches_csharp_loop() {
        let mut even: Vec<u8> = (0..8).collect();
        reverse_u32_groups(&mut even);
        assert_eq!(even, [4, 5, 6, 7, 0, 1, 2, 3]);
        let mut twelve: Vec<u8> = (0..12).collect();
        reverse_u32_groups(&mut twelve);
        assert_eq!(twelve, [8, 9, 10, 11, 4, 5, 6, 7, 0, 1, 2, 3]);
    }

    #[test]
    fn verifier_uses_signed_encoding() {
        assert_eq!(signed_bytes(&BigUint::from(0x80u32)), [0x80, 0x00]);
        assert_eq!(signed_bytes(&BigUint::from(0x7Fu32)), [0x7F]);
        assert_eq!(unsigned_bytes(&BigUint::zero()), [0]);
    }

    #[test]
    fn random_exchange_round_trip() {
        let (salt, verifier) = generate_salt_and_verifier("Player@Example.com", "secret").unwrap();
        let salt = hex::decode(salt).unwrap();
        let verifier = hex::decode(verifier).unwrap();
        for _ in 0..8 {
            let mut server = Srp6Server::new("Player@Example.com", &salt, &verifier).unwrap();
            let proof = Srp6Client::respond("Player@Example.com", "secret", &salt, &server.public_value()).unwrap();
            assert_eq!(server.process_client_public_value(&proof.public_value).unwrap(), proof.session_key);
            assert!(server.verify_client_proof(&proof.evidence).unwrap());
            assert_eq!(server.server_proof().unwrap(), proof.expected_server_evidence);
        }
    }

    #[test]
    fn wrong_password_is_rejected() {
        let (salt, verifier) = generate_salt_and_verifier("a@b.c", "right").unwrap();
        let salt = hex::decode(salt).unwrap();
        let verifier = hex::decode(verifier).unwrap();
        let mut server = Srp6Server::new("a@b.c", &salt, &verifier).unwrap();
        let proof = Srp6Client::respond("a@b.c", "wrong", &salt, &server.public_value()).unwrap();
        server.process_client_public_value(&proof.public_value).unwrap();
        assert!(!server.verify_client_proof(&proof.evidence).unwrap());
        assert_eq!(server.server_proof(), Err(Srp6Error::OutOfOrder));
    }

    #[test]
    fn zero_public_value_is_rejected() {
        let mut server = Srp6Server::with_secret("a@b.c", &[1; 16], &[2; 128], &[3; 128]);
        assert_eq!(server.process_client_public_value(&[0]), Err(Srp6Error::InvalidPublicValue));
        assert_eq!(server.process_client_public_value(&N_LE), Err(Srp6Error::InvalidPublicValue));
    }
}
