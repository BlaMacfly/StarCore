//! The world listener.

use crate::grouping;
use crate::mailing;
use crate::session::{self, World};
use starcore_database::{AuthStore, CharacterStore};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tracing::Instrument;

/// The port the auth server sends clients to by default (`server` table).
pub const DEFAULT_PORT: u16 = 24000;

/// How often the world updates: spells, regeneration, charges. NexusForever updates as fast as it can, with a
/// millisecond's sleep in between.
pub const UPDATE_INTERVAL: Duration = Duration::from_millis(10);

/// Accepts world connections until `shutdown` is cancelled, then waits for the open connections to close.
pub async fn serve<A: AuthStore, C: CharacterStore>(
    listener: TcpListener,
    world: World<A, C>,
    shutdown: CancellationToken,
) {
    let world = Arc::new(world);
    let chat_writer = world.take_chat_writer().map(tokio::spawn);
    let friend_writer = world.take_friend_writer().map(tokio::spawn);
    let group_writer = world.take_group_writer().map(tokio::spawn);
    let guild_writer = world.take_guild_writer().map(tokio::spawn);
    let tracker = TaskTracker::new();
    if let Ok(address) = listener.local_addr() {
        tracing::info!(%address, realm = world.config.realm_id, "world server listening");
    }
    let updates = {
        let (world, shutdown) = (world.clone(), shutdown.clone());
        async move {
            let mut interval = tokio::time::interval(UPDATE_INTERVAL);
            interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    _ = interval.tick() => {
                        let now = Instant::now();
                        world.players.tick(&world.game, now);
                        grouping::tick(&world, now);
                    }
                }
            }
        }
    };
    tracker.spawn(updates.instrument(tracing::info_span!("world update")));
    tracker.spawn(mailing::run(world.clone(), shutdown.clone()).instrument(tracing::info_span!("mail")));
    loop {
        tokio::select! {
            () = shutdown.cancelled() => break,
            accepted = listener.accept() => match accepted {
                Ok((stream, peer)) => {
                    let (world, shutdown) = (world.clone(), shutdown.clone());
                    let connection = async move {
                        tracing::debug!("connection opened");
                        if let Err(error) = stream.set_nodelay(true) {
                            tracing::debug!(%error, "TCP_NODELAY not set");
                        }
                        match session::run(stream, &world, &shutdown).await {
                            Ok(()) => tracing::debug!("connection closed"),
                            Err(error) => tracing::warn!(%error, "connection closed"),
                        }
                    };
                    tracker.spawn(connection.instrument(tracing::info_span!("world", %peer)));
                }
                Err(error) => {
                    tracing::warn!(%error, "world accept failed");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }
    tracker.close();
    tracker.wait().await;
    // The characters have left: the chat, friendship, group and character databases get the last changes.
    world.social.close();
    world.friends.close();
    world.groups.close();
    world.guilds.close();
    if let Some(writer) = chat_writer
        && let Err(error) = writer.await
    {
        tracing::warn!(%error, "chat database writer failed");
    }
    if let Some(writer) = friend_writer
        && let Err(error) = writer.await
    {
        tracing::warn!(%error, "friendship database writer failed");
    }
    if let Some(writer) = group_writer
        && let Err(error) = writer.await
    {
        tracing::warn!(%error, "group database writer failed");
    }
    if let Some(writer) = guild_writer
        && let Err(error) = writer.await
    {
        tracing::warn!(%error, "guild writer failed");
    }
    tracing::info!("world server stopped");
}
