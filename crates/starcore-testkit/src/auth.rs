use crate::ClientError;
use futures::{SinkExt, StreamExt};
use starcore_crypto::PacketCrypt;
use starcore_protocol::frame::FrameCodec;
use starcore_protocol::message::{Packet, encrypt_client_message, unwrap_server_frame};
use starcore_protocol::messages::auth::{
    ClientHelloAuth, ServerAuthAccepted, ServerAuthDenied, ServerRealmInfo, ServerRealmMessages,
};
use starcore_protocol::messages::shared::ServerHello;
use starcore_protocol::{CLIENT_BUILD, Guid, Opcode};
use std::time::Duration;
use tokio::net::{TcpStream, ToSocketAddrs};
use tokio_util::codec::Framed;

const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

/// What the auth server answered.
#[derive(Debug, Clone, PartialEq)]
pub enum AuthOutcome {
    Accepted { messages: ServerRealmMessages, realm: ServerRealmInfo },
    Denied(ServerAuthDenied),
}

/// An auth connection, as the client opens it on port 23115.
#[derive(Debug)]
pub struct AuthClient {
    framed: Framed<TcpStream, FrameCodec>,
    crypt: PacketCrypt,
    hello: ServerHello,
}

impl AuthClient {
    /// Connects and reads the server's `ServerHello`.
    pub async fn connect(address: impl ToSocketAddrs) -> Result<Self, ClientError> {
        let stream = TcpStream::connect(address).await?;
        stream.set_nodelay(true)?;
        let mut client = Self {
            framed: Framed::new(stream, FrameCodec::default()),
            crypt: starcore_auth::login::packet_crypt(),
            hello: ServerHello::default(),
        };
        let packet = client.next_packet().await?;
        client.hello = packet.decode_server::<ServerHello>().map_err(ClientError::protocol)?;
        Ok(client)
    }

    /// The `ServerHello` the server sent on connect.
    pub fn server_hello(&self) -> &ServerHello {
        &self.hello
    }

    /// Presents a game token (as the STS server formatted it) for `email`.
    pub async fn login(&mut self, email: &str, game_token: &str) -> Result<AuthOutcome, ClientError> {
        let game_token: Guid = game_token.parse().map_err(ClientError::protocol)?;
        self.login_with(&ClientHelloAuth {
            build: CLIENT_BUILD,
            account: email.into(),
            game_token,
            language: 3,
            ..Default::default()
        })
        .await
    }

    /// Sends a `ClientHelloAuth` and reads the outcome.
    pub async fn login_with(&mut self, hello: &ClientHelloAuth) -> Result<AuthOutcome, ClientError> {
        self.framed.send(encrypt_client_message(hello, &self.crypt)).await.map_err(ClientError::protocol)?;
        let first = self.next_packet().await?;
        if first.opcode == Opcode::ServerAuthDenied as u16 {
            return Ok(AuthOutcome::Denied(first.decode_server().map_err(ClientError::protocol)?));
        }
        first.decode_server::<ServerAuthAccepted>().map_err(ClientError::protocol)?;
        let messages = self.next_packet().await?.decode_server().map_err(ClientError::protocol)?;
        let realm = self.next_packet().await?.decode_server().map_err(ClientError::protocol)?;
        Ok(AuthOutcome::Accepted { messages, realm })
    }

    async fn next_packet(&mut self) -> Result<Packet, ClientError> {
        let frame = tokio::time::timeout(REPLY_TIMEOUT, self.framed.next())
            .await
            .map_err(|_| ClientError::Timeout)?
            .ok_or(ClientError::Closed)?
            .map_err(ClientError::protocol)?;
        unwrap_server_frame(&frame, &self.crypt).map_err(ClientError::protocol)
    }
}
