//! Checks the Rust implementation against outputs recorded from NexusForever's compiled assemblies.

use serde_json::Value;
use starcore_crypto::{packet_crypt, rc4::Rc4, srp6};

fn vectors() -> Value {
    let text = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../vectors/nexusforever-16042.json"));
    serde_json::from_str(text).expect("vector file is valid JSON")
}

fn bytes(value: &Value) -> Vec<u8> {
    hex::decode(value.as_str().expect("hex string")).expect("valid hex")
}

#[test]
fn srp6_server_matches_nexusforever() {
    let vectors = vectors();
    let cases = vectors["srp6"].as_array().unwrap();
    assert!(cases.len() >= 8);
    assert!(cases.iter().any(|c| c["S_has_zero_byte"] == true), "interleave path with a zero byte is covered");
    assert!(cases.iter().any(|c| c["S_has_zero_byte"] == false), "interleave path without a zero byte is covered");

    for case in cases {
        let login = case["login"].as_str().unwrap();
        let password = case["password"].as_str().unwrap();
        let salt = bytes(&case["salt"]);

        let verifier = srp6::generate_verifier(&salt, &srp6::normalise_identity(login), password);
        assert_eq!(verifier, bytes(&case["verifier"]), "verifier of {login}");

        let mut server = srp6::Srp6Server::with_secret(login, &salt, &verifier, &bytes(&case["b"]));
        assert_eq!(server.public_value(), bytes(&case["B"]));
        let key = server.process_client_public_value(&bytes(&case["A"])).unwrap();
        assert_eq!(key, bytes(&case["K"]));
        assert!(server.verify_client_proof(&bytes(&case["M1"])).unwrap());
        assert_eq!(server.server_proof().unwrap(), bytes(&case["M2"]));
    }
}

#[test]
fn srp6_client_matches_nexusforever() {
    for case in vectors()["srp6"].as_array().unwrap() {
        let proof = srp6::Srp6Client::respond_with_secret(
            case["login"].as_str().unwrap(),
            case["password"].as_str().unwrap(),
            &bytes(&case["salt"]),
            &bytes(&case["B"]),
            &bytes(&case["a"]),
        )
        .unwrap();
        assert_eq!(proof.public_value, bytes(&case["A"]));
        assert_eq!(proof.evidence, bytes(&case["M1"]));
        assert_eq!(proof.session_key, bytes(&case["K"]));
        assert_eq!(proof.expected_server_evidence, bytes(&case["M2"]));
    }
}

#[test]
fn signed_verifier_of_account_creation() {
    let vectors = vectors();
    let salt: Vec<u8> = (0..16u32).map(|i| (i * 17 + 3) as u8).collect();
    let verifier = srp6::generate_verifier(&salt, "joueur@starhome.local", "MotDePasse123");
    assert_eq!(verifier, bytes(&vectors["verifier_signed_bytes"]));
}

#[test]
fn packet_crypt_matches_nexusforever() {
    let vectors = vectors();
    let pc = &vectors["packet_crypt"];
    let build_key = packet_crypt::key_from_build(packet_crypt::CLIENT_BUILD, packet_crypt::AUTH_MESSAGE);
    assert_eq!(format!("{build_key:016X}"), pc["auth_key"].as_str().unwrap());

    let session_key: [u8; 16] = bytes(&pc["session_key"]).try_into().unwrap();
    let ticket_key = packet_crypt::key_from_session_key(&session_key);
    assert_eq!(format!("{ticket_key:016X}"), pc["ticket_key"].as_str().unwrap());

    for sample in pc["samples"].as_array().unwrap() {
        let crypt = match sample["key"].as_str().unwrap() {
            "auth" => packet_crypt::PacketCrypt::for_build(packet_crypt::CLIENT_BUILD, packet_crypt::AUTH_MESSAGE),
            _ => packet_crypt::PacketCrypt::for_session_key(&session_key),
        };
        let plain = bytes(&sample["plain"]);
        let encrypted = bytes(&sample["encrypted"]);
        assert_eq!(crypt.encrypt(&plain), encrypted);
        assert_eq!(crypt.decrypt(&encrypted), plain);
        assert_eq!(crypt.decrypt(&plain), bytes(&sample["decrypt_of_plain"]));
    }
}

#[test]
fn rc4_matches_nexusforever() {
    let vectors = vectors();
    let arc4 = &vectors["arc4"];
    let mut rc4 = Rc4::new(&bytes(&arc4["key"]));
    let mut first = bytes(&arc4["first_plain"]);
    rc4.apply(&mut first);
    assert_eq!(first, bytes(&arc4["first_encrypted"]));
    // the key stream continues across calls
    let mut second = bytes(&arc4["second_plain"]);
    rc4.apply(&mut second);
    assert_eq!(second, bytes(&arc4["second_encrypted"]));
}
