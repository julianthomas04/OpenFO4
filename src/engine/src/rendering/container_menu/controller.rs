//! What the screen's actions do to the world: the sim's session, the lid of the container it
//! shows, and the sounds the frame loop plays for them.

use std::sync::Arc;

use super::input::ScreenAction;
use super::sounds::SoundRecords;
use crate::rendering::animated_objects::AnimatedObjects;
use crate::sim::container_menu::{ContainerMenuError, Pane};
use crate::sim::{EntityId, SimWorld, refr_entity_id};

/// What the frame loop carries out after the screen acted: sound records to play once and lines
/// for the HUD's message list, which shows over the screen as it shows over the Pip-Boy, and the
/// lids the screen set moving.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ScreenFeedback {
    pub sounds: Vec<String>,
    pub messages: Vec<Arc<str>>,
    pub moved_lids: Vec<EntityId>,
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
    move_lid(world, true, feedback);
}

/// Opens or closes the lid of the container the transfer screen shows, where its model has one.
/// Assumption, unmeasured, pending vanilla capture: the lid opens with the screen and closes with
/// it, and the quick-loot list never moves it.
fn move_lid(world: &mut ScreenWorld<'_>, open: bool, feedback: &mut ScreenFeedback) {
    let Some(ref_key) = world.sim.container_menu_ref() else {
        return;
    };
    let entity = refr_entity_id(ref_key);
    if !world.lids.contains(entity) {
        return;
    }
    match world.lids.move_to(entity, open) {
        Ok(true) => feedback.moved_lids.push(entity),
        Ok(false) => {}
        Err(error) => tracing::warn!("container lid of {ref_key}: {error}"),
    }
}

/// The lids the screen set moving. Each runs on the frame's own time until its clip ends, so it
/// moves in sight while a screen pauses the world, also a lid still closing when the next
/// container's screen opens.
#[derive(Debug, Default)]
pub struct LidsOnFrameTime {
    lids: Vec<EntityId>,
}

impl LidsOnFrameTime {
    pub fn set_moving(&mut self, lids: impl IntoIterator<Item = EntityId>) {
        for lid in lids {
            if !self.lids.contains(&lid) {
                self.lids.push(lid);
            }
        }
    }

    /// The lids still moving, by `playing`; a lid whose clip ended is forgotten.
    pub fn moving(&mut self, playing: impl Fn(EntityId) -> bool) -> &[EntityId] {
        self.lids.retain(|lid| playing(*lid));
        &self.lids
    }
}

/// The seconds the clip of `entity` advances in a frame of `frame_dt` that carries `world_dt` of
/// world time: the frame's own time for a lid of `on_frame_time`, the world's for every other
/// clip.
pub fn clip_seconds(
    entity: EntityId,
    on_frame_time: &[EntityId],
    world_dt: f32,
    frame_dt: f32,
) -> f32 {
    if on_frame_time.contains(&entity) {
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
    move_lid(world, false, feedback);
    if world.sim.close_container_menu() {
        feedback.sound(close_sound.as_deref());
    }
}

/// Carries out what the screen asks for, with the interface sound the movie plays for it: a new
/// selection plays the focus sound, a switch of panes the sound of its side;
/// `first_shown` is the first row each list shows (see [`SimWorld::switch_container_menu_pane`]).
pub fn apply(
    action: ScreenAction,
    first_shown: [usize; 2],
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
        ScreenAction::SwitchPanes => {
            if let Some(focus) = world.sim.container_menu().map(|menu| menu.focus) {
                switch_to(focus.other(), first_shown, world, sounds, feedback);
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
        ScreenAction::TransferWhole => {
            report(
                world.sim.transfer_whole_container_menu_selection(),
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
            let result = world.sim.take_all_from_container_menu();
            let moved = result.as_ref().is_ok_and(|took| took.moved > 0);
            report(result, "take all", notices, feedback);
            if moved {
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

/// Gives the focus to `pane` with the sound of its side.
fn switch_to(
    pane: Pane,
    first_shown: [usize; 2],
    world: &mut ScreenWorld<'_>,
    sounds: &SoundRecords,
    feedback: &mut ScreenFeedback,
) {
    if world
        .sim
        .switch_container_menu_pane(pane, first_shown[pane.index()])
    {
        feedback.sound(match pane {
            Pane::Player => sounds.to_player.as_deref(),
            Pane::Container => sounds.to_container.as_deref(),
        });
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
    const OTHER_LID: EntityId = EntityId(9);

    #[test]
    fn a_lid_the_screen_moved_runs_on_frame_time_and_every_other_clip_on_world_time() {
        assert_eq!(clip_seconds(LID, &[LID], 0.0, 0.016), 0.016);
        assert_eq!(clip_seconds(DOOR, &[LID], 0.0, 0.016), 0.0);
        assert_eq!(clip_seconds(DOOR, &[LID], 0.5, 0.016), 0.5);
    }

    /// Takes all from the test bin, whose record has its own take-all sound, and returns the
    /// sounds the screen asked for.
    fn take_all_sounds(sim: &mut SimWorld) -> Vec<String> {
        let mut lids = AnimatedObjects::default();
        let mut world = ScreenWorld {
            sim,
            lids: &mut lids,
        };
        let notices = ScreenNotices {
            cant_store: Arc::from(""),
        };
        let mut feedback = ScreenFeedback::default();
        apply(
            ScreenAction::TakeAll,
            [0, 0],
            &mut world,
            &SoundRecords::default(),
            &notices,
            &mut feedback,
        );
        feedback.sounds
    }

    #[test]
    fn take_all_plays_the_containers_sound_only_when_a_stack_moved() {
        use crate::sim::container_menu::tests::{
            BIN_TAKES_ALL, GIZMO, entry, make_unmovable, world_looking_into_with,
        };
        let mut sim = world_looking_into_with(vec![entry(GIZMO, 2)], Some(BIN_TAKES_ALL));
        sim.open_container_menu().unwrap();
        let mut unmovable = world_looking_into_with(vec![entry(GIZMO, 2)], Some(BIN_TAKES_ALL));
        unmovable.open_container_menu().unwrap();
        make_unmovable(&mut unmovable, 0);

        assert_eq!(take_all_sounds(&mut sim), [BIN_TAKES_ALL]);
        assert_eq!(take_all_sounds(&mut unmovable), [] as [&str; 0]);
    }

    #[test]
    fn the_capture_aids_pane_switch_gives_the_focus_to_the_other_pane_with_its_sound() {
        use crate::sim::container_menu::tests::{GIZMO, entry, world_looking_into_with};
        let mut sim = world_looking_into_with(vec![entry(GIZMO, 2)], None);
        sim.open_container_menu().unwrap();
        let mut lids = AnimatedObjects::default();
        let mut world = ScreenWorld {
            sim: &mut sim,
            lids: &mut lids,
        };
        let sounds = SoundRecords {
            to_player: Some("TestToPlayer".to_owned()),
            to_container: Some("TestToContainer".to_owned()),
            ..SoundRecords::default()
        };
        let notices = ScreenNotices {
            cant_store: Arc::from(""),
        };
        let mut switch = || {
            let mut feedback = ScreenFeedback::default();
            apply(
                ScreenAction::SwitchPanes,
                [0, 0],
                &mut world,
                &sounds,
                &notices,
                &mut feedback,
            );
            (world.sim.container_menu().unwrap().focus, feedback.sounds)
        };

        assert_eq!(switch(), (Pane::Player, vec!["TestToPlayer".to_owned()]));
        assert_eq!(
            switch(),
            (Pane::Container, vec!["TestToContainer".to_owned()])
        );
    }

    #[test]
    fn a_closing_lid_keeps_frame_time_while_the_next_screen_opens_until_its_clip_ends() {
        let mut lids = LidsOnFrameTime::default();
        lids.set_moving([LID]);
        lids.set_moving([OTHER_LID, LID]);

        let moving = lids.moving(|_| true).to_vec();
        assert_eq!(moving, [LID, OTHER_LID], "each lid once");
        assert_eq!(clip_seconds(LID, &moving, 0.0, 0.016), 0.016);

        let moving = lids.moving(|lid| lid == OTHER_LID).to_vec();
        assert_eq!(moving, [OTHER_LID]);
        assert_eq!(clip_seconds(LID, &moving, 0.0, 0.016), 0.0);
        assert_eq!(
            lids.moving(|_| true),
            [OTHER_LID],
            "a finished lid is forgotten"
        );
    }
}
