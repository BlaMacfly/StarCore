//! What a character in the game does with loot and vendors, as its connection handles it: taking loot
//! (`ClientLootItem`, `ClientLootVacuum`), talking to a vendor (`ClientEntityInteract`), buying, selling and buying
//! back. The world keeps the loot and the buyback lists ([`crate::loot`], [`crate::vendor`]); the character's
//! inventory and currencies are its connection's.

use crate::equipment::Outcome;
use crate::game::{InGame, deliver};
use crate::game_data::GameData;
use crate::inventory::{Creation, location};
use crate::loot::Loot;
use crate::player::PlayerState;
use crate::quest_data::objective_type;
use crate::session::{Connection, SessionError, World};
use crate::vendor::{OpenVendor, buyback_updated, vendor_list};
use starcore_database::{AuthStore, CharacterStore};
use starcore_protocol::messages::item::{ServerItemError, error, reason};
use starcore_protocol::messages::loot::{ClientLootItem, loot_type};
use starcore_protocol::messages::quest::ServerDialogStart;
use starcore_protocol::messages::vendor::{
    ClientBuybackItemFromVendor, ClientEntityInteract, ClientVendorPurchase, ClientVendorSell, interaction,
};
use std::cell::Cell;
use tokio::io::{AsyncRead, AsyncWrite};

/// `ClientEntityInteract`: what quests ask of the entity moves on, talking to a quest giver opens its dialog, talking
/// to a vendor opens its list (other interactions are not handled yet).
pub(crate) async fn interact<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    request: ClientEntityInteract,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    if let Some((creature_id, _)) = world.players.creature_in_sight(in_game.guid, request.unit_id) {
        let messages = in_game.player.quest_interact(&world.game, creature_id);
        crate::questing::send(connection, world, in_game, messages).await?;
    }
    if request.interaction == interaction::TALK_TO {
        return connection.send(&ServerDialogStart { dialog_unit_id: request.unit_id, unused: false }).await;
    }
    if request.interaction != interaction::VENDOR {
        tracing::debug!(unit = request.unit_id, interaction = request.interaction, "interaction not handled");
        return Ok(());
    }
    let Some(vendor) = world.players.vendor(in_game.guid, request.unit_id) else {
        tracing::debug!(unit = request.unit_id, "vendor out of sight");
        return Ok(());
    };
    connection.send(&vendor_list(request.unit_id, &vendor)).await?;
    in_game.vendor = Some(OpenVendor { unit: request.unit_id, vendor });
    Ok(())
}

/// `ClientVendorPurchase`, from the vendor the player talked to last.
pub(crate) async fn purchase<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    request: ClientVendorPurchase,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let Some(open) = in_game.vendor.clone() else { return Ok(()) };
    let (guid, stock, quantity) = (in_game.guid, request.stock_unique_id, request.purchase_quantity);
    let outcome = in_game.player.purchase(&world.game, &world.ids, guid, &open.vendor, stock, quantity);
    deliver(connection, world, in_game, outcome).await
}

/// `ClientVendorSell`, to the vendor the player talked to last: what was sold can be bought back.
pub(crate) async fn sell<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    request: ClientVendorSell,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let Some(open) = in_game.vendor.clone() else { return Ok(()) };
    let guid = in_game.guid;
    let (outcome, sale) =
        in_game.player.sell(&world.game, &world.ids, guid, &open.vendor, request.item_location, request.quantity);
    deliver(connection, world, in_game, outcome).await?;
    if let Some(sale) = sale {
        let buyback = world.players.add_buyback(in_game.player.details.character.id, sale);
        connection.send_packet(&buyback_updated(&buyback)).await?;
    }
    Ok(())
}

/// `ClientBuybackItemFromVendor` (from any vendor, as NexusForever).
pub(crate) async fn buy_back<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    request: ClientBuybackItemFromVendor,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let character_id = in_game.player.details.character.id;
    let Some(buyback) = world.players.buyback(character_id, request.unique_id) else { return Ok(()) };
    let (outcome, done) = in_game.player.buy_back(&world.game, in_game.guid, &buyback);
    if done {
        world.players.remove_buyback(character_id, buyback.id);
    }
    deliver(connection, world, in_game, outcome).await
}

/// `ClientLootItem`.
pub(crate) async fn loot_item<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    request: ClientLootItem,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    if take(connection, world, in_game, request.owner_unit_id, request.loot_unit_id).await? {
        connection.send(&inventory_full()).await?;
    }
    Ok(())
}

/// `ClientLootVacuum`: everything the player can take of the loot of the creatures it sees.
pub(crate) async fn loot_vacuum<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let mut full = false;
    for (owner, id) in world.players.vacuum_loot(in_game.guid) {
        full |= take(connection, world, in_game, owner, id).await?;
    }
    if full {
        connection.send(&inventory_full()).await?;
    }
    Ok(())
}

/// `LootManager.TakeLoot`, then `LootInstanceItem.DeliverLoot`: the grant, what the player gets, and the end of the
/// loot when nothing is left of it. Returns whether the inventory had no room for it (the loot stays).
async fn take<S, A, C>(
    connection: &mut Connection<S>,
    world: &World<A, C>,
    in_game: &mut InGame,
    owner: u32,
    id: u32,
) -> Result<bool, SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    A: AuthStore,
    C: CharacterStore,
{
    let full = Cell::new(false);
    let player = &in_game.player;
    let taken = world.players.take_loot(in_game.guid, owner, id, |loot| {
        let fits = fits(&world.game, player, loot);
        full.set(!fits);
        fits
    });
    let Some(loot) = taken.loot else { return Ok(full.get()) };
    connection.send_packets(&taken.before).await?;
    let outcome = match loot.kind {
        loot_type::VIRTUAL_ITEM => {
            // `LootInstanceItem.DeliverLoot`: what a quest collects goes to its objectives.
            let messages =
                in_game.player.quest_event(&world.game, objective_type::VIRTUAL_COLLECT, loot.static_id, loot.count);
            crate::questing::send(connection, world, in_game, messages).await?;
            Outcome::default()
        }
        loot_type::CASH => {
            let currency = u8::try_from(loot.static_id).unwrap_or_default();
            in_game.player.add_currency(&world.game, currency, u64::from(loot.count), true)
        }
        _ => {
            let creation = Creation {
                bag: location::INVENTORY,
                item_id: loot.static_id,
                count: loot.count,
                charges: 1,
                reason: reason::LOOT,
            };
            in_game.player.create_item(&world.game, &world.ids, in_game.guid, creation)
        }
    };
    deliver(connection, world, in_game, outcome).await?;
    connection.send_packets(&taken.after).await?;
    Ok(false)
}

fn fits(game: &GameData, player: &PlayerState, loot: &Loot) -> bool {
    loot.kind != loot_type::STATIC_ITEM || player.inventory.room_for(game, loot.static_id, loot.count)
}

/// What `Inventory.ItemCreate` answers when the bag is full.
fn inventory_full() -> ServerItemError {
    ServerItemError { item_guid: 0, error_code: error::ITEM_INVENTORY_FULL }
}
