//! What the screen's actions do to the world: the sim's session, the lid of the container it
//! shows, and the sounds the frame loop plays for them.

use std::sync::Arc;

use super::input::ScreenAction;
use super::sounds::SoundRecords;
use crate::rendering::animated_objects::AnimatedObjects;
use crate::sim::container_menu::ContainerMenuError;
use crate::sim::quick_loot::LidMotion;
use crate::sim::{EntityId, SimWorld, refr_entity_id};

/// What the frame loop carries out after the screen acted: sound records to play once and lines
/// for the HUD's message list, which shows over the screen as it shows over the Pip-Boy, and the
/// lids the screen or a quick-loot take set moving.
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
    move_screen_lid(world, true, feedback);
}

/// Opens or closes the lid of the container the transfer screen shows, where its model has one.
/// Assumption, unmeasured, pending vanilla capture: the lid opens with the screen and closes with
/// it.
fn move_screen_lid(world: &mut ScreenWorld<'_>, open: bool, feedback: &mut ScreenFeedback) {
    if let Some(ref_key) = world.sim.container_menu_ref() {
        move_lid(world.lids, ref_key, open, feedback);
    }
}

/// Seconds from the list changing to the lid starting, for a quick-loot take. Measured in the
/// original at 60 fps, job `20261214-1215-cl_quick`: the list changes, and the drawer motion starts
/// about 0.05 s later. The transfer screen's lid start has not been measured this way and starts
/// at once.
pub const QUICK_LOOT_LID_LAG_SECONDS: f32 = 0.05;

fn move_lid(lids: &mut AnimatedObjects, ref_key: &str, open: bool, feedback: &mut ScreenFeedback) {
    let entity = refr_entity_id(ref_key);
    if !lids.contains(entity) {
        return;
    }
    match lids.move_to(entity, open) {
        Ok(true) => feedback.moved_lids.push(entity),
        Ok(false) => {}
        Err(error) => tracing::warn!("container lid of {ref_key}: {error}"),
    }
}

/// A quick-loot take whose lid has not started yet.
#[derive(Debug)]
struct PendingLid {
    ref_key: String,
    motion: LidMotion,
    seconds_left: f32,
}

/// The lids that run on the frame's own time, and the quick-loot lids waiting to start. Each
/// moving lid runs on the frame's own time until its clip ends, so it moves in sight while a
/// screen pauses the world, also a lid still closing when the next container's screen opens. A
/// waiting lid counts down on the same time and starts whatever the screen or the aim does in the
/// meantime.
#[derive(Debug, Default)]
pub struct LidsOnFrameTime {
    lids: Vec<EntityId>,
    pending: Vec<PendingLid>,
}

impl LidsOnFrameTime {
    pub fn set_moving(&mut self, lids: impl IntoIterator<Item = EntityId>) {
        for lid in lids {
            if !self.lids.contains(&lid) {
                self.lids.push(lid);
            }
        }
    }

    /// Queues the lid of the container `ref_key` to move as a quick-loot take asked (see
    /// [`LidMotion`]) [`QUICK_LOOT_LID_LAG_SECONDS`] from now.
    pub fn schedule_quick_loot_take(&mut self, ref_key: &str, motion: LidMotion) {
        self.pending.push(PendingLid {
            ref_key: ref_key.to_owned(),
            motion,
            seconds_left: QUICK_LOOT_LID_LAG_SECONDS,
        });
    }

    /// Lets `frame_dt` pass for the waiting lids and starts those whose lag is over, through the
    /// path the transfer screen uses, then runs them on frame time.
    pub fn release_due(&mut self, frame_dt: f32, lids: &mut AnimatedObjects) {
        for waiting in &mut self.pending {
            waiting.seconds_left -= frame_dt;
        }
        let (due, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|lid| lid.seconds_left <= 0.0);
        self.pending = waiting;
        let mut feedback = ScreenFeedback::default();
        for lid in due {
            move_lid(
                lids,
                &lid.ref_key,
                lid.motion == LidMotion::Open,
                &mut feedback,
            );
        }
        self.set_moving(feedback.moved_lids);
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
    move_screen_lid(world, false, feedback);
    if world.sim.close_container_menu() {
        feedback.sound(close_sound.as_deref());
    }
}

/// Carries out what the screen asks for, with the interface sound the movie plays for it: a new
/// selection plays the focus sound. The pointer giving the focus to the other pane plays no
/// pane-switch sound, as the movie's `onListMouseOver`, which switches the panes' header arrows
/// and sort label itself, names no sound where `SwitchToPlayerList` and `SwitchToContainerList`
/// name theirs.
///
/// A take all that moved a stack closes the screen, as closing does. Measured in the original, job
/// 20261214-1809-cl_xfer_click, part `cl_xfer_takeall`: the screen was gone in the frame taken
/// with no wait after R (`all_a`), and the quick-loot list of the emptied container showed after
/// it (`all_b` to `all_d`). Assumption, unmeasured: a take all that moves nothing, refused on an
/// empty container or with only unmovable stacks, leaves the screen open and plays no sound, and
/// the close after a moved stack plays the container's close sound after its take-all sound.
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
            let result = world.sim.take_all_from_container_menu();
            let moved = result.as_ref().is_ok_and(|took| took.moved > 0);
            if report(result, "take all", notices, feedback) && moved {
                feedback.sound(take_all_sound.as_deref());
                close(world, feedback);
            }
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
        | ContainerMenuError::NoSelection(_)
        | ContainerMenuError::QuantityOpen
        | ContainerMenuError::NoQuantity => {
            tracing::debug!("container screen {what} ignored: {error}");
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
            &mut world,
            &SoundRecords::default(),
            &notices,
            &mut feedback,
        );
        feedback.sounds
    }

    #[test]
    fn take_all_closes_the_screen_only_once_a_stack_moved() {
        use crate::sim::container_menu::tests::{
            GIZMO, entry, make_unmovable, world_looking_into_with,
        };
        let mut sim = world_looking_into_with(vec![entry(GIZMO, 2)], None);
        sim.open_container_menu().unwrap();
        let mut empty = world_looking_into_with(vec![], None);
        empty.open_container_menu().unwrap();
        let mut unmovable = world_looking_into_with(vec![entry(GIZMO, 2)], None);
        unmovable.open_container_menu().unwrap();
        make_unmovable(&mut unmovable, 0);

        take_all_sounds(&mut sim);
        take_all_sounds(&mut empty);
        take_all_sounds(&mut unmovable);

        assert!(sim.container_menu().is_none());
        assert!(empty.container_menu().is_some());
        assert!(unmovable.container_menu().is_some());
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

    mod lid {
        use super::*;
        use crate::anim::Cycle;
        use crate::rendering::animated_objects::tests::{placed, rig};
        use crate::sim::container_menu::tests::{
            BIN_REF, GIZMO, PISTOL, SPROCKET, entry, world_looking_into_with,
        };

        fn lids_with_closed_cabinet() -> AnimatedObjects {
            let mut lids = AnimatedObjects::default();
            lids.apply_events(vec![placed(
                BIN_REF,
                &rig(&[("Open", Cycle::Clamp), ("Close", Cycle::Clamp)]),
                true,
            )]);
            lids
        }

        fn take_from_list(sim: &mut SimWorld, lids: &mut AnimatedObjects) -> Vec<EntityId> {
            let motion = sim.take_selected(BIN_REF).unwrap();
            let mut on_frame_time = LidsOnFrameTime::default();
            on_frame_time.schedule_quick_loot_take(BIN_REF, motion);
            on_frame_time.release_due(QUICK_LOOT_LID_LAG_SECONDS, lids);
            on_frame_time.moving(|_| true).to_vec()
        }

        /// Asking for the state the lid already heads for moves nothing.
        fn heads_for(lids: &mut AnimatedObjects, open: bool) -> bool {
            !lids.move_to(refr_entity_id(BIN_REF), open).unwrap()
        }

        #[test]
        fn a_take_opens_a_closed_container_and_a_second_take_does_not_move_it_again() {
            let mut sim = world_looking_into_with(
                vec![entry(GIZMO, 1), entry(SPROCKET, 1), entry(PISTOL, 1)],
                None,
            );
            let mut lids = lids_with_closed_cabinet();

            let first = take_from_list(&mut sim, &mut lids);
            let second = take_from_list(&mut sim, &mut lids);

            assert_eq!(first, [refr_entity_id(BIN_REF)]);
            assert_eq!(second, [] as [EntityId; 0]);
            assert!(heads_for(&mut lids, true));
        }

        #[test]
        fn a_take_starts_the_lid_only_after_the_measured_lag_and_runs_it_on_frame_time() {
            let mut sim = world_looking_into_with(vec![entry(GIZMO, 1), entry(SPROCKET, 1)], None);
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            let lid = refr_entity_id(BIN_REF);
            let motion = sim.take_selected(BIN_REF).unwrap();
            on_frame_time.schedule_quick_loot_take(BIN_REF, motion);

            let early = QUICK_LOOT_LID_LAG_SECONDS - 0.01;
            on_frame_time.release_due(early, &mut lids);
            assert!(!lids.is_playing(lid), "no motion before the lag");
            assert_eq!(on_frame_time.moving(|_| true), [] as [EntityId; 0]);

            on_frame_time.release_due(0.02, &mut lids);
            let moving = on_frame_time
                .moving(|entity| lids.is_playing(entity))
                .to_vec();
            assert_eq!(moving, [lid], "motion once the lag has passed");
            assert_eq!(clip_seconds(lid, &moving, 0.0, 0.016), 0.016);
        }

        #[test]
        fn a_waiting_lid_starts_once_even_when_the_screen_opened_the_container_meanwhile() {
            let mut sim = world_looking_into_with(vec![entry(GIZMO, 2), entry(SPROCKET, 1)], None);
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            let motion = sim.take_selected(BIN_REF).unwrap();
            on_frame_time.schedule_quick_loot_take(BIN_REF, motion);
            let mut world = ScreenWorld {
                sim: &mut sim,
                lids: &mut lids,
            };
            let mut opened = ScreenFeedback::default();
            open(&mut world, &mut opened);

            on_frame_time.release_due(QUICK_LOOT_LID_LAG_SECONDS, &mut lids);
            on_frame_time.release_due(QUICK_LOOT_LID_LAG_SECONDS, &mut lids);

            assert_eq!(opened.moved_lids, [refr_entity_id(BIN_REF)]);
            assert!(
                on_frame_time.moving(|_| true).is_empty(),
                "the lid was moving already, and a take is released once"
            );
            assert!(heads_for(&mut lids, true));
        }

        #[test]
        fn a_take_from_a_container_without_a_resident_lid_moves_nothing() {
            let mut sim = world_looking_into_with(vec![entry(GIZMO, 1), entry(SPROCKET, 1)], None);
            let mut lids = AnimatedObjects::default();

            let opened = take_from_list(&mut sim, &mut lids);
            let closed = take_from_list(&mut sim, &mut lids);

            assert_eq!(opened, [] as [EntityId; 0]);
            assert_eq!(closed, [] as [EntityId; 0]);
        }

        #[test]
        fn the_take_that_empties_an_open_container_closes_it() {
            let mut sim = world_looking_into_with(vec![entry(GIZMO, 1), entry(SPROCKET, 1)], None);
            let mut lids = lids_with_closed_cabinet();
            take_from_list(&mut sim, &mut lids);

            let last = take_from_list(&mut sim, &mut lids);

            assert_eq!(last, [refr_entity_id(BIN_REF)]);
            assert!(heads_for(&mut lids, false));
        }

        #[test]
        fn take_all_closes_the_lid_the_screen_opened() {
            let mut sim = world_looking_into_with(vec![entry(GIZMO, 2)], None);
            let mut lids = lids_with_closed_cabinet();
            let mut world = ScreenWorld {
                sim: &mut sim,
                lids: &mut lids,
            };
            let mut opened = ScreenFeedback::default();
            open(&mut world, &mut opened);
            let notices = ScreenNotices {
                cant_store: Arc::from(""),
            };
            let mut taken = ScreenFeedback::default();

            apply(
                ScreenAction::TakeAll,
                &mut world,
                &SoundRecords::default(),
                &notices,
                &mut taken,
            );

            assert_eq!(opened.moved_lids, [refr_entity_id(BIN_REF)]);
            assert_eq!(taken.moved_lids, [refr_entity_id(BIN_REF)]);
            assert!(heads_for(&mut lids, false));
        }
    }
}
