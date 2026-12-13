//! STS replies compared byte for byte with NexusForever's (`vectors/nexusforever-16042.json`, section `sts`).

use starcore_sts::packet::encode_reply;
use starcore_sts::reply;

fn vectors() -> serde_json::Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../vectors/nexusforever-16042.json");
    let text = std::fs::read_to_string(path).expect("reference vectors");
    serde_json::from_str::<serde_json::Value>(&text).expect("valid JSON")["sts"].clone()
}

fn expected(vectors: &serde_json::Value, name: &str) -> Vec<u8> {
    vectors[name].as_str().unwrap_or_else(|| panic!("vector {name}")).as_bytes().to_vec()
}

#[test]
fn replies_match_nexusforever() {
    let v = vectors();
    assert_eq!(encode_reply(200, "OK", &reply::key_data("AAECAw=="), 2), expected(&v, "login_start"));
    assert_eq!(encode_reply(200, "OK", &reply::key_data("BAUGBw=="), 3), expected(&v, "key_data"));
    assert_eq!(
        encode_reply(400, "Bad Request", &reply::error(reply::INVALID_ACCOUNT_NAME_OR_PASSWORD), 2),
        expected(&v, "error")
    );
    assert_eq!(encode_reply(200, "OK", &reply::login_finish(), 4), expected(&v, "login_finish"));
    assert_eq!(encode_reply(200, "OK", &reply::list_my_accounts(), 5), expected(&v, "list_my_accounts"));
    let token = v["game_token_string"].as_str().unwrap();
    assert_eq!(encode_reply(200, "OK", &reply::game_token(token), 6), expected(&v, "game_token"));
}

#[test]
fn game_token_formats_match_nexusforever() {
    let v = vectors();
    let bytes: [u8; 16] = hex::decode(v["game_token_db_hex"].as_str().unwrap()).unwrap().try_into().unwrap();
    let guid = starcore_protocol::Guid(bytes);
    assert_eq!(guid.to_hex(), v["game_token_db_hex"].as_str().unwrap());
    assert_eq!(guid.to_string(), v["game_token_string"].as_str().unwrap());
}
