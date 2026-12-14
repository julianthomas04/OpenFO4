//! What the screen's actions do to the world: the sim's session, the lid of the container it
//! shows, and the sounds the frame loop plays for them.

use std::sync::Arc;

use super::input::ScreenAction;
use super::sounds::SoundRecords;
use crate::rendering::animated_objects::AnimatedObjects;
use crate::sim::container_menu::{ContainerMenuError, Pane};
use crate::sim::{EntityId, SimWorld, refr_entity_id};

/// What the frame loop carries out after the screen acted: sound records to play once and lines
/// for the HUD's message list, which shows over the screen as it shows over the Pip-Boy.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ScreenFeedback {
    pub sounds: Vec<String>,
    pub messages: Vec<Arc<str>>,
}

impl ScreenFeedback {
    fn sound(&mut self, descriptor: Option<&str>) {
        self.sounds.extend(descriptor.map(str::to_owned));
    }
}

/// The texts the screen shows the player through the HUD's message list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenNotices {
    /// The text of [`crate::sim::container_menu::CANT_STORE_SETTING`].
    pub cant_store: Arc<str>,
}

/// The parts of the world the screen changes.
pub struct ScreenWorld<'a> {
    pub sim: &'a mut SimWorld,
    pub lids: &'a mut AnimatedObjects,
}

/// Opens the transfer screen on the container the quick-loot list looks into, with the
/// container's open sound. Gap, pending positional one-shots: the container's open, close and
/// take-all sounds play at the listener, as every one-shot does, since the audio path has no
/// placement at a point in the world (`SourcePlacement` is the speakers or the listener).
pub fn open(world: &mut ScreenWorld<'_>, feedback: &mut ScreenFeedback) {
    if let Err(error) = world.sim.open_container_menu() {
        tracing::debug!("the transfer screen does not open: {error}");
        return;
    }
    feedback.sound(world.sim.container_menu().and_then(|menu| menu.open_sound));
    move_lid(world, true);
}

/// Opens or closes the lid of the container the transfer screen shows, where its model has one.
/// Assumption, unmeasured, pending vanilla capture: the lid opens with the screen and closes with
/// it, and the quick-loot list never moves it.
fn move_lid(world: &mut ScreenWorld<'_>, open: bool) {
    let Some(ref_key) = world.sim.container_menu_ref() else {
        return;
    };
    let entity = refr_entity_id(ref_key);
    if !world.lids.contains(entity) {
        return;
    }
    if let Err(error) = world.lids.move_to(entity, open) {
        tracing::warn!("container lid of {ref_key}: {error}");
    }
}

/// The container whose lid runs on the frame's own time: `shown`, the reference the open screen
/// shows, while the screen pauses the world. Once the screen closes the world runs again and the
/// closing lid follows it.
pub fn lid_on_frame_time(shown: Option<&str>, paused: bool) -> Option<EntityId> {
    shown.filter(|_| paused).map(refr_entity_id)
}

/// The seconds the clip of `entity` advances in a frame of `frame_dt` that carries `world_dt` of
/// world time: the frame's own time for `lid_on_frame_time`'s container, so its lid moves in sight
/// while the world stands still, and the world's for every other clip.
pub fn clip_seconds(
    entity: EntityId,
    lid_on_frame_time: Option<EntityId>,
    world_dt: f32,
    frame_dt: f32,
) -> f32 {
    if lid_on_frame_time == Some(entity) {
        frame_dt
    } else {
        world_dt
    }
}

/// Closes the transfer screen with the container's close sound.
fn close(world: &mut ScreenWorld<'_>, feedback: &mut ScreenFeedback) {
    let close_sound = world
        .sim
        .container_menu()
        .and_then(|menu| menu.close_sound.map(str::to_owned));
    move_lid(world, false);
    if world.sim.close_container_menu() {
        feedback.sound(close_sound.as_deref());
    }
}

/// Carries out what the screen asks for, with the interface sound the movie plays for it: a new
/// selection plays the focus sound, a switch of panes the sound of its side.
pub fn apply(
    action: ScreenAction,
    world: &mut ScreenWorld<'_>,
    sounds: &SoundRecords,
    notices: &ScreenNotices,
    feedback: &mut ScreenFeedback,
) {
    match action {
        ScreenAction::Move(step) => {
            if world.sim.move_container_menu_selection(step) {
                feedback.sound(sounds.focus.as_deref());
            }
        }
        ScreenAction::PointAt(pane, row) => {
            if world.sim.point_container_menu_at(pane, row) {
                feedback.sound(sounds.focus.as_deref());
            }
        }
        ScreenAction::SwitchTo(pane) => {
            if world.sim.switch_container_menu_pane(pane) {
                feedback.sound(match pane {
                    Pane::Player => sounds.to_player.as_deref(),
                    Pane::Container => sounds.to_container.as_deref(),
                });
            }
        }
        ScreenAction::Transfer => {
            report(
                world.sim.transfer_container_menu_selection(),
                "transfer",
                notices,
                feedback,
            );
        }
        ScreenAction::AcceptQuantity => {
            report(
                world.sim.accept_container_menu_quantity(),
                "transfer",
                notices,
                feedback,
            );
        }
        ScreenAction::CancelQuantity => {
            world.sim.cancel_container_menu_quantity();
        }
        ScreenAction::Quantity(step) => {
            if world.sim.adjust_container_menu_quantity(step) {
                feedback.sound(sounds.quantity.as_deref());
            }
        }
        ScreenAction::CycleFilter(step) => {
            if world.sim.cycle_container_menu_filter(step) {
                feedback.sound(if step > 0 {
                    sounds.next_filter.as_deref()
                } else {
                    sounds.previous_filter.as_deref()
                });
            }
        }
        ScreenAction::Sort => {
            world.sim.cycle_container_menu_sort();
        }
        ScreenAction::TakeAll => {
            let take_all_sound = world
                .sim
                .container_menu()
                .and_then(|menu| menu.take_all_sound.map(str::to_owned));
            if report(
                world.sim.take_all_from_container_menu(),
                "take all",
                notices,
                feedback,
            ) {
                feedback.sound(take_all_sound.as_deref());
            }
        }
        ScreenAction::EquipOrStore => {
            report(
                world.sim.equip_or_store_in_container_menu(),
                "equip or store",
                notices,
                feedback,
            );
        }
        ScreenAction::Close => close(world, feedback),
        ScreenAction::Inactive(role) => {
            tracing::debug!("container screen: {role:?} is not built");
        }
    }
}

/// Logs what the sim refused, as a debug line where the screen offered nothing to act on and as
/// an error where something failed; a key kept with the player shows its notice. True when the
/// sim did what was asked.
fn report<T>(
    result: Result<T, ContainerMenuError>,
    what: &str,
    notices: &ScreenNotices,
    feedback: &mut ScreenFeedback,
) -> bool {
    let Err(error) = result else {
        return true;
    };
    match error {
        ContainerMenuError::EmptyPane(_)
        | ContainerMenuError::QuantityOpen
        | ContainerMenuError::NoQuantity
        | ContainerMenuError::NotEquippable
        | ContainerMenuError::NoJunk => {
            tracing::debug!("container screen {what} ignored: {error}");
        }
        ContainerMenuError::EquipRefused(_) => {
            tracing::info!("container screen {what} refused: {error}");
        }
        ContainerMenuError::KeyNotStorable(_) => {
            tracing::info!("container screen {what} refused: {error}");
            feedback.messages.push(Arc::clone(&notices.cant_store));
        }
        ContainerMenuError::NothingLookedInto
        | ContainerMenuError::MenuOpen(_)
        | ContainerMenuError::NotOpen
        | ContainerMenuError::NoRecord
        | ContainerMenuError::UnknownItem(_)
        | ContainerMenuError::Take(_)
        | ContainerMenuError::Store(_)
        | ContainerMenuError::Remove(_) => {
            tracing::error!("container screen {what} failed, nothing changed: {error}");
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const LID: EntityId = EntityId(7);
    const DOOR: EntityId = EntityId(8);

    #[test]
    fn the_shown_containers_lid_runs_on_frame_time_and_every_other_clip_on_world_time() {
        assert_eq!(clip_seconds(LID, Some(LID), 0.0, 0.016), 0.016);
        assert_eq!(clip_seconds(DOOR, Some(LID), 0.0, 0.016), 0.0);
    }

    #[test]
    fn without_a_pausing_menu_showing_a_container_every_clip_follows_the_world() {
        assert_eq!(clip_seconds(LID, None, 0.5, 0.016), 0.5);
        assert_eq!(clip_seconds(LID, None, 0.0, 0.016), 0.0);
    }

    #[test]
    fn the_shown_containers_lid_runs_on_frame_time_only_while_the_screen_pauses_the_world() {
        const BIN_REF: &str = "0C2F01:Test.esm";

        assert_eq!(
            lid_on_frame_time(Some(BIN_REF), true),
            Some(refr_entity_id(BIN_REF))
        );
        assert_eq!(lid_on_frame_time(Some(BIN_REF), false), None);
        assert_eq!(lid_on_frame_time(None, true), None);
    }
}
