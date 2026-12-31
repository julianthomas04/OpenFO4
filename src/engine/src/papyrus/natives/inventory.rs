//! Inventory natives on the player: `AddItem`, `RemoveItem`, `RemoveAllItems`, `EquipItem` and
//! `UnequipItem`. Another actor or container is refused, as is a transfer to another container;
//! `RemoveAllItems` is refused for want of a source for what it does.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, done};
use crate::papyrus::LOG_TARGET;
use crate::papyrus::effects::{HostIdentity, HostInventoryError};

natives! {
    "ObjectReference"."AddItem" => add_item,
    "ObjectReference"."RemoveItem" => remove_item,
    "ObjectReference"."RemoveAllItems" => remove_all_items,
    "Actor"."EquipItem" => equip_item,
    "Actor"."UnequipItem" => unequip_item,
}

/// What the info line of a player call says; `None` leaves out what the native has no argument for.
pub(super) fn player_call_line(
    native: &str,
    item: &str,
    count: Option<i32>,
    transfer_present: Option<bool>,
) -> String {
    let count = count.map_or_else(String::new, |count| format!(", count {count}"));
    let transfer = transfer_present.map_or_else(String::new, |present| {
        let answer = if present { "yes" } else { "no" };
        format!(", transfer target present: {answer}")
    });
    format!("{native} on the player: item {item}{count}{transfer}")
}

fn log_player_call(
    native: &str,
    item: &HostIdentity,
    count: Option<i32>,
    transfer_present: Option<bool>,
) {
    tracing::info!(
        target: LOG_TARGET,
        "{}",
        player_call_line(native, &item.key, count, transfer_present)
    );
}

/// Passes when the call is on the player; says so at debug level when it is not.
fn require_player(call: &NativeCall<'_>, native: &str) -> Result<(), NativeError> {
    let target = call.self_identity()?;
    let is_player = call
        .host
        .player()
        .is_some_and(|player| player.identity.key == target.key);
    if is_player {
        return Ok(());
    }
    tracing::debug!(target: LOG_TARGET, "{native} refused: {} is not the player", target.key);
    Err(NativeError::NotThePlayer)
}

fn units(count: i32) -> Result<u32, NativeError> {
    u32::try_from(count)
        .ok()
        .filter(|&units| units >= 1)
        .ok_or_else(|| HostInventoryError::InvalidCount { count }.into())
}

fn add_item(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    require_player(call, "AddItem")?;
    let item = call.identity(call.some_object(0)?);
    let count = call.int(1)?;
    log_player_call("AddItem", &item, Some(count), None);
    call.quests.add_player_item(&item, units(count)?)?;
    Ok(done())
}

fn remove_item(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    require_player(call, "RemoveItem")?;
    let item = call.identity(call.some_object(0)?);
    let count = call.int(1)?;
    let transfer_present = call.object(3)?.is_some();
    log_player_call("RemoveItem", &item, Some(count), Some(transfer_present));
    let units = units(count)?;
    if transfer_present {
        return Err(NativeError::TransferUnsupported);
    }
    call.quests.remove_player_item(&item, units)?;
    Ok(done())
}

fn remove_all_items(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    require_player(call, "RemoveAllItems")?;
    let error = NativeError::RemoveAllItemsPendingSource;
    tracing::info!(target: LOG_TARGET, "RemoveAllItems on the player refused: {error}");
    Err(error)
}

fn equip_item(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    require_player(call, "EquipItem")?;
    let item = call.identity(call.some_object(0)?);
    log_player_call("EquipItem", &item, None, None);
    call.quests.equip_player_item(&item)?;
    Ok(done())
}

fn unequip_item(call: &mut NativeCall<'_>) -> Result<NativeOutcome, NativeError> {
    require_player(call, "UnequipItem")?;
    let item = call.identity(call.some_object(0)?);
    log_player_call("UnequipItem", &item, None, None);
    call.quests.unequip_player_item(&item)?;
    Ok(done())
}
