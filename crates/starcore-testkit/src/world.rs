use crate::ClientError;
use futures::{SinkExt, StreamExt};
use starcore_crypto::PacketCrypt;
use starcore_crypto::packet_crypt::AUTH_MESSAGE;
use starcore_protocol::frame::FrameCodec;
use starcore_protocol::message::{
    ClientMessageWrite, Packet, ServerMessageRead, encrypt_client_message, unwrap_server_frame,
};
use starcore_protocol::messages::shared::ServerHello;
use starcore_protocol::messages::world::{
    ClientCharacterCreate, ClientCharacterDelete, ClientCharacterList, ClientCharacterSelect, ClientHelloRealm,
    ClientRealmList, ServerCharacterCreate, ServerCharacterDeleteResult, ServerCharacterSelectFail, ServerRealmList,
};
use starcore_protocol::{CLIENT_BUILD, Opcode};
use starcore_world::character_list::CharacterScreen;
use std::time::Duration;
use tokio::net::{TcpStream, ToSocketAddrs};
use tokio_util::codec::Framed;

const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

/// A world connection, as the client opens it with the address and session key from the auth server.
#[derive(Debug)]
pub struct WorldClient {
    framed: Framed<TcpStream, FrameCodec>,
    crypt: PacketCrypt,
    hello: ServerHello,
}

impl WorldClient {
    /// Connects and reads the server's `ServerHello` (encrypted with the build key).
    pub async fn connect(address: impl ToSocketAddrs) -> Result<Self, ClientError> {
        let stream = TcpStream::connect(address).await?;
        stream.set_nodelay(true)?;
        let mut client = Self {
            framed: Framed::new(stream, FrameCodec::default()),
            crypt: PacketCrypt::for_build(CLIENT_BUILD, AUTH_MESSAGE),
            hello: ServerHello::default(),
        };
        client.hello = client.expect().await?;
        Ok(client)
    }

    pub fn server_hello(&self) -> &ServerHello {
        &self.hello
    }

    /// Presents the session key; from then on both sides encrypt with a key derived from it.
    pub async fn hello_realm(
        &mut self,
        account_id: u32,
        email: &str,
        session_key: [u8; 16],
    ) -> Result<(), ClientError> {
        let hello =
            ClientHelloRealm { account_id, session_key, account: email.into(), always_3: 3, ..Default::default() };
        self.send(&hello).await?;
        self.crypt = PacketCrypt::for_session_key(&session_key);
        Ok(())
    }

    /// Asks for the character list and reads the six packets of the character screen.
    pub async fn character_list(&mut self) -> Result<CharacterScreen, ClientError> {
        self.send(&ClientCharacterList).await?;
        Ok(CharacterScreen {
            currencies: self.expect().await?,
            generic_unlocks: self.expect().await?,
            entitlements: self.expect().await?,
            tier: self.expect().await?,
            max_level: self.expect().await?,
            list: self.expect().await?,
        })
    }

    pub async fn realm_list(&mut self) -> Result<ServerRealmList, ClientError> {
        self.send(&ClientRealmList).await?;
        self.expect().await
    }

    pub async fn create_character(
        &mut self,
        request: &ClientCharacterCreate,
    ) -> Result<ServerCharacterCreate, ClientError> {
        self.send(request).await?;
        self.expect().await
    }

    pub async fn delete_character(&mut self, character_id: u64) -> Result<ServerCharacterDeleteResult, ClientError> {
        self.send(&ClientCharacterDelete { character_id }).await?;
        self.expect().await
    }

    /// Asks to enter the world; StarCore refuses for now.
    pub async fn select_character(&mut self, character_id: u64) -> Result<ServerCharacterSelectFail, ClientError> {
        self.send(&ClientCharacterSelect { character_id }).await?;
        self.expect().await
    }

    /// Waits for the server to close the connection; fails if it sends something instead.
    pub async fn closed(&mut self) -> Result<(), ClientError> {
        match self.next_packet().await {
            // A reset connection is a close too.
            Err(ClientError::Closed | ClientError::Protocol(_) | ClientError::Io(_)) => Ok(()),
            Err(error) => Err(error),
            Ok(packet) => Err(ClientError::Protocol(format!("unexpected packet 0x{:04X}", packet.opcode))),
        }
    }

    async fn send<M: ClientMessageWrite>(&mut self, message: &M) -> Result<(), ClientError> {
        self.framed.send(encrypt_client_message(message, &self.crypt)).await.map_err(ClientError::protocol)
    }

    async fn expect<M: ServerMessageRead>(&mut self) -> Result<M, ClientError> {
        let packet = self.next_packet().await?;
        if packet.opcode != M::OPCODE as u16 {
            let name = Opcode::from_u16(packet.opcode).map_or_else(|| "unknown".into(), |o| format!("{o:?}"));
            return Err(ClientError::Protocol(format!("expected {:?}, got {name}", M::OPCODE)));
        }
        packet.decode_server().map_err(ClientError::protocol)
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
