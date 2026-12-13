//! Request bodies the server reads (NexusForever's `IReadable` STS models).

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RequestError {
    #[error("invalid XML: {0}")]
    Xml(String),
    #[error("missing element {0}")]
    Missing(&'static str),
    #[error("invalid key data")]
    KeyData,
}

/// Text of the child element `child` of the root element `root`, like NexusForever's
/// `document[root][child].GetValue<string>()`. `Ok(None)` when the element is absent.
fn child_text(body: &str, root: &'static str, child: &'static str) -> Result<Option<String>, RequestError> {
    let document = roxmltree::Document::parse(body).map_err(|e| RequestError::Xml(e.to_string()))?;
    let root_element = document.root_element();
    if !root_element.has_tag_name(root) {
        return Err(RequestError::Missing(root));
    }
    Ok(root_element
        .children()
        .find(|node| node.is_element() && node.has_tag_name(child))
        .map(|node| node.text().unwrap_or_default().to_string()))
}

/// `/Auth/LoginStart`: `<Request><LoginName>…</LoginName><NetAddress>…</NetAddress></Request>`. Returns the login
/// name, or `None` when the element is missing (NexusForever then finds no account and answers error 3002).
pub fn login_start(body: &str) -> Result<Option<String>, RequestError> {
    child_text(body, "Request", "LoginName")
}

/// `/Auth/KeyData`: `<Request><KeyData>base64</KeyData></Request>`, the key data being `i32 length` + bytes for the
/// client public value A, then the same for the evidence message M1.
pub fn key_data(body: &str) -> Result<(Vec<u8>, Vec<u8>), RequestError> {
    let text = child_text(body, "Request", "KeyData")?.ok_or(RequestError::Missing("KeyData"))?;
    let data = BASE64.decode(text.trim()).map_err(|_| RequestError::KeyData)?;
    let mut rest = data.as_slice();
    let a = take_sized(&mut rest)?;
    let m1 = take_sized(&mut rest)?;
    Ok((a, m1))
}

fn take_sized(data: &mut &[u8]) -> Result<Vec<u8>, RequestError> {
    let (length, rest) = data.split_first_chunk::<4>().ok_or(RequestError::KeyData)?;
    let length = usize::try_from(i32::from_le_bytes(*length)).map_err(|_| RequestError::KeyData)?;
    if rest.len() < length {
        return Err(RequestError::KeyData);
    }
    let (value, rest) = rest.split_at(length);
    *data = rest;
    Ok(value.to_vec())
}

/// Encodes `i32 length` + bytes for each value, then base64: the `KeyData` format of both directions.
pub fn encode_key_data(values: &[&[u8]]) -> String {
    let mut data = Vec::new();
    for value in values {
        let length = i32::try_from(value.len()).expect("key data values are small");
        data.extend_from_slice(&length.to_le_bytes());
        data.extend_from_slice(value);
    }
    BASE64.encode(data)
}

/// Decodes key data written by [`encode_key_data`] (used by the test client on the server's replies).
pub fn decode_key_data(text: &str, count: usize) -> Result<Vec<Vec<u8>>, RequestError> {
    let data = BASE64.decode(text.trim()).map_err(|_| RequestError::KeyData)?;
    let mut rest = data.as_slice();
    (0..count).map(|_| take_sized(&mut rest)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_login_start() {
        let body =
            "<Request>\n<LoginName>Player@Example.com</LoginName>\n<NetAddress>127.0.0.1</NetAddress>\n</Request>\n";
        assert_eq!(login_start(body).unwrap().as_deref(), Some("Player@Example.com"));
        assert_eq!(login_start("<Request></Request>").unwrap(), None);
        assert_eq!(login_start("<Other/>"), Err(RequestError::Missing("Request")));
        assert!(matches!(login_start("<Request>"), Err(RequestError::Xml(_))));
    }

    #[test]
    fn key_data_round_trip() {
        let text = encode_key_data(&[&[1, 2, 3], &[4, 5]]);
        let body = format!("<Request><KeyData>{text}</KeyData></Request>");
        assert_eq!(key_data(&body).unwrap(), (vec![1, 2, 3], vec![4, 5]));
        assert_eq!(decode_key_data(&text, 2).unwrap(), vec![vec![1, 2, 3], vec![4, 5]]);
    }

    #[test]
    fn rejects_truncated_key_data() {
        let text = encode_key_data(&[&[1, 2, 3]]);
        let body = format!("<Request><KeyData>{text}</KeyData></Request>");
        assert_eq!(key_data(&body), Err(RequestError::KeyData));
        let negative = BASE64.encode((-1i32).to_le_bytes());
        assert_eq!(key_data(&format!("<Request><KeyData>{negative}</KeyData></Request>")), Err(RequestError::KeyData));
    }
}
