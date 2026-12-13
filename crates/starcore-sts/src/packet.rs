//! STS packets: an HTTP-like request line and headers, then an XML body (NexusForever's `ClientStsPacket`,
//! `FragmentedStsPacket` and `ServerStsPacket`).
//!
//! ```text
//! POST /Auth/LoginStart STS/1.0\r\n
//! l:93\r\n                          body length in bytes (mandatory)
//! s:2\r\n                           sequence number, echoed in the reply as "2R"
//! \r\n
//! <Request>…</Request>\n
//! ```

use std::collections::HashMap;

/// Largest header block accepted (NexusForever's buffer is 2 KiB).
const MAX_HEADER_SIZE: usize = 4096;
/// Largest body accepted. Login bodies are a few hundred bytes.
const MAX_BODY_SIZE: usize = 64 * 1024;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PacketError {
    #[error("invalid request line")]
    RequestLine,
    #[error("invalid header line")]
    HeaderLine,
    #[error("duplicate header {0}")]
    DuplicateHeader(String),
    #[error("missing or invalid length header")]
    Length,
    #[error("packet too large")]
    TooLarge,
    #[error("packet is not valid UTF-8")]
    Encoding,
}

/// A request from the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StsRequest {
    pub method: String,
    pub uri: String,
    pub protocol: String,
    pub headers: HashMap<String, String>,
    pub body: String,
}

impl StsRequest {
    /// The `s` header (sequence number), if present and numeric.
    pub fn sequence(&self) -> Option<u32> {
        self.headers.get("s").and_then(|s| s.parse().ok())
    }

    /// Encodes a request the way the client does (used by StarCore's test client).
    pub fn encode(method: &str, uri: &str, sequence: u32, body: &str) -> Vec<u8> {
        format!("{method} {uri} STS/1.0\r\nl:{}\r\ns:{sequence}\r\n\r\n{body}", body.len()).into_bytes()
    }
}

/// Splits the incoming byte stream into requests.
#[derive(Debug, Default)]
pub struct RequestParser {
    buffer: Vec<u8>,
}

impl RequestParser {
    pub fn push(&mut self, data: &[u8]) {
        self.buffer.extend_from_slice(data);
    }

    /// Bytes received but not yet parsed (they must be decrypted when the client switches to RC4).
    pub fn pending_mut(&mut self) -> &mut [u8] {
        &mut self.buffer
    }

    /// The next complete request, if one has fully arrived.
    pub fn next_request(&mut self) -> Result<Option<StsRequest>, PacketError> {
        let Some(header_end) = self.buffer.windows(4).position(|w| w == b"\r\n\r\n") else {
            if self.buffer.len() > MAX_HEADER_SIZE {
                return Err(PacketError::TooLarge);
            }
            return Ok(None);
        };
        if header_end > MAX_HEADER_SIZE {
            return Err(PacketError::TooLarge);
        }
        let header = std::str::from_utf8(&self.buffer[..header_end]).map_err(|_| PacketError::Encoding)?;
        let mut lines = header.split("\r\n");

        let request_line: Vec<&str> = lines.next().unwrap_or_default().split(' ').collect();
        let [method, uri, protocol] = request_line.as_slice() else {
            return Err(PacketError::RequestLine);
        };

        let mut headers = HashMap::new();
        for line in lines {
            let (name, value) = line.split_once(':').ok_or(PacketError::HeaderLine)?;
            if headers.insert(name.to_string(), value.trim().to_string()).is_some() {
                return Err(PacketError::DuplicateHeader(name.into()));
            }
        }
        let length: usize = headers.get("l").and_then(|l| l.parse().ok()).ok_or(PacketError::Length)?;
        if length > MAX_BODY_SIZE {
            return Err(PacketError::TooLarge);
        }

        let body_start = header_end + 4;
        if self.buffer.len() < body_start + length {
            return Ok(None);
        }
        let body = String::from_utf8(self.buffer[body_start..body_start + length].to_vec())
            .map_err(|_| PacketError::Encoding)?;
        let request = StsRequest {
            method: method.to_string(),
            uri: uri.to_string(),
            protocol: protocol.to_string(),
            headers,
            body,
        };
        self.buffer.drain(..body_start + length);
        Ok(Some(request))
    }
}

/// A reply, exactly as NexusForever's `StsSession` writes it: note the two spaces between the status code and the
/// status text, and the `\n` appended to the body. NexusForever's `l` header counts UTF-16 characters; StarCore counts
/// bytes, which is the same for the ASCII bodies it sends.
pub fn encode_reply(status_code: u32, status: &str, body_xml: &str, sequence: u32) -> Vec<u8> {
    let body = format!("{body_xml}\n");
    format!("STS/1.0 {status_code}  {status}\r\nl:{}\r\ns:{sequence}R\r\n\r\n{body}", body.len()).into_bytes()
}

/// A reply received by the client (used by StarCore's test client).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StsReply {
    pub status_code: u32,
    pub status: String,
    pub headers: HashMap<String, String>,
    pub body: String,
}

/// Parses one reply from the start of `buffer`; returns it and the number of bytes it used.
pub fn parse_reply(buffer: &[u8]) -> Result<Option<(StsReply, usize)>, PacketError> {
    let Some(header_end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Ok(None);
    };
    let header = std::str::from_utf8(&buffer[..header_end]).map_err(|_| PacketError::Encoding)?;
    let mut lines = header.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let mut parts = status_line.splitn(3, ' ');
    let (Some("STS/1.0"), Some(code), Some(status)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(PacketError::RequestLine);
    };
    let status_code = code.parse().map_err(|_| PacketError::RequestLine)?;
    let mut headers = HashMap::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(PacketError::HeaderLine)?;
        headers.insert(name.to_string(), value.to_string());
    }
    let length: usize = headers.get("l").and_then(|l| l.parse().ok()).ok_or(PacketError::Length)?;
    let body_start = header_end + 4;
    if buffer.len() < body_start + length {
        return Ok(None);
    }
    let body =
        String::from_utf8(buffer[body_start..body_start + length].to_vec()).map_err(|_| PacketError::Encoding)?;
    let reply = StsReply { status_code, status: status.trim_start().to_string(), headers, body };
    Ok(Some((reply, body_start + length)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fragmented_and_pipelined_requests() {
        let mut stream =
            StsRequest::encode("POST", "/Sts/Connect", 1, "<Connect>\n<ConnType>400</ConnType>\n</Connect>\n");
        stream.extend(StsRequest::encode(
            "POST",
            "/Auth/LoginStart",
            2,
            "<Request><LoginName>a@b.c</LoginName></Request>",
        ));
        let mut parser = RequestParser::default();
        let mut requests = Vec::new();
        for chunk in stream.chunks(7) {
            parser.push(chunk);
            while let Some(request) = parser.next_request().unwrap() {
                requests.push(request);
            }
        }
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].uri, "/Sts/Connect");
        assert_eq!(requests[1].sequence(), Some(2));
        assert_eq!(requests[1].body, "<Request><LoginName>a@b.c</LoginName></Request>");
    }

    #[test]
    fn rejects_malformed_requests() {
        let mut parser = RequestParser::default();
        parser.push(b"POST /Sts/Connect\r\nl:0\r\n\r\n");
        assert_eq!(parser.next_request(), Err(PacketError::RequestLine));

        let mut parser = RequestParser::default();
        parser.push(b"POST /Sts/Connect STS/1.0\r\ns:1\r\n\r\n");
        assert_eq!(parser.next_request(), Err(PacketError::Length));

        let mut parser = RequestParser::default();
        parser.push(b"POST /Sts/Connect STS/1.0\r\nl:0\r\nl:0\r\n\r\n");
        assert_eq!(parser.next_request(), Err(PacketError::DuplicateHeader("l".into())));
    }

    #[test]
    fn reply_round_trip() {
        let reply = encode_reply(400, "Bad Request", "<Error code=\"3002\" />", 7);
        let (parsed, used) = parse_reply(&reply).unwrap().unwrap();
        assert_eq!(used, reply.len());
        assert_eq!(parsed.status_code, 400);
        assert_eq!(parsed.status, "Bad Request");
        assert_eq!(parsed.headers["s"], "7R");
        assert_eq!(parsed.body, "<Error code=\"3002\" />\n");
    }
}
