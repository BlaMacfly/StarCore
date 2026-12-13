use crate::ClientError;
use starcore_crypto::Rc4;
use starcore_crypto::srp6::Srp6Client;
use starcore_sts::packet::{StsReply, StsRequest, parse_reply};
use starcore_sts::request::{decode_key_data, encode_key_data};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, ToSocketAddrs};

const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

/// An STS connection, as the client opens it on port 6600.
#[derive(Debug)]
pub struct StsClient {
    stream: TcpStream,
    sequence: u32,
    buffer: Vec<u8>,
    outgoing_rc4: Option<Rc4>,
    incoming_rc4: Option<Rc4>,
}

impl StsClient {
    pub async fn connect(address: impl ToSocketAddrs) -> Result<Self, ClientError> {
        let stream = TcpStream::connect(address).await?;
        stream.set_nodelay(true)?;
        Ok(Self { stream, sequence: 0, buffer: Vec::new(), outgoing_rc4: None, incoming_rc4: None })
    }

    /// Logs in and returns the game token, as the client does: Connect, LoginStart, KeyData (then RC4),
    /// LoginFinish, ListMyAccounts, RequestGameToken.
    pub async fn login(&mut self, login: &str, password: &str) -> Result<String, ClientError> {
        self.send("/Sts/Connect", "<Connect>\n<ConnType>400</ConnType>\n<ProductType>4</ProductType>\n</Connect>\n")
            .await?;

        let start = self
            .request("/Auth/LoginStart", &format!("<Request>\n<LoginName>{login}</LoginName>\n</Request>\n"))
            .await?;
        let values = decode_key_data(&element(&start.body, "KeyData")?, 2).map_err(ClientError::protocol)?;
        let proof = Srp6Client::respond(login, password, &values[0], &values[1]).map_err(ClientError::protocol)?;

        let key_data = encode_key_data(&[&proof.public_value, &proof.evidence]);
        let reply =
            self.request("/Auth/KeyData", &format!("<Request>\n<KeyData>{key_data}</KeyData>\n</Request>\n")).await?;
        let m2 = decode_key_data(&element(&reply.body, "KeyData")?, 1).map_err(ClientError::protocol)?;
        if m2[0] != proof.expected_server_evidence {
            return Err(ClientError::Protocol("server evidence M2 does not match".into()));
        }
        // The KeyData reply came in clear; everything after it is RC4-encrypted, both ways.
        self.outgoing_rc4 = Some(Rc4::new(&proof.session_key));
        let mut incoming = Rc4::new(&proof.session_key);
        incoming.apply(&mut self.buffer);
        self.incoming_rc4 = Some(incoming);

        self.request("/Auth/LoginFinish", "").await?;
        self.request("/GameAccount/ListMyAccounts", "").await?;
        let token = self.request("/Auth/RequestGameToken", "").await?;
        element(&token.body, "Token")
    }

    /// Sends a request without waiting for a reply.
    pub async fn send(&mut self, uri: &str, body: &str) -> Result<(), ClientError> {
        self.sequence += 1;
        let mut bytes = StsRequest::encode("POST", uri, self.sequence, body);
        if let Some(rc4) = self.outgoing_rc4.as_mut() {
            rc4.apply(&mut bytes);
        }
        self.stream.write_all(&bytes).await?;
        Ok(())
    }

    /// Sends a request and waits for its reply; an error reply is [`ClientError::Refused`].
    pub async fn request(&mut self, uri: &str, body: &str) -> Result<StsReply, ClientError> {
        self.send(uri, body).await?;
        let reply = self.reply().await?;
        if reply.headers.get("s").map(String::as_str) != Some(&format!("{}R", self.sequence)) {
            return Err(ClientError::Protocol(format!("unexpected sequence in reply to {uri}")));
        }
        match reply.status_code {
            200 => Ok(reply),
            _ => Err(ClientError::Refused),
        }
    }

    async fn reply(&mut self) -> Result<StsReply, ClientError> {
        loop {
            if let Some((reply, used)) = parse_reply(&self.buffer).map_err(ClientError::protocol)? {
                self.buffer.drain(..used);
                return Ok(reply);
            }
            let mut chunk = [0u8; 4096];
            let length = tokio::time::timeout(REPLY_TIMEOUT, self.stream.read(&mut chunk))
                .await
                .map_err(|_| ClientError::Timeout)??;
            if length == 0 {
                return Err(ClientError::Closed);
            }
            let data = &mut chunk[..length];
            if let Some(rc4) = self.incoming_rc4.as_mut() {
                rc4.apply(data);
            }
            self.buffer.extend_from_slice(data);
        }
    }
}

fn element(body: &str, name: &str) -> Result<String, ClientError> {
    let open = format!("<{name}>");
    let start = body.find(&open).ok_or_else(|| ClientError::Protocol(format!("no {name} in reply")))? + open.len();
    let end = body[start..].find('<').ok_or_else(|| ClientError::Protocol(format!("unterminated {name}")))?;
    Ok(body[start..start + end].to_string())
}
