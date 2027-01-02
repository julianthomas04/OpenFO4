//! What the screen's actions do to the world: the sim's session, the lid of the container it
//! shows, and the sounds the frame loop plays for them.

use std::sync::Arc;

use super::input::ScreenAction;
use super::sounds::SoundRecords;
use crate::rendering::animated_objects::AnimatedObjects;
use crate::sim::container_menu::ContainerMenuError;
use crate::sim::quick_loot::{AimedContainer, LidMotion};
use crate::sim::{EntityId, FrameTimes, SimWorld, refr_entity_id};

/// What the frame loop carries out after the screen acted: sound records to play once and lines
/// for the HUD's message list, which shows over the screen as it shows over the Pip-Boy, and the
/// lids the screen set moving.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ScreenFeedback {
    pub sounds: Vec<String>,
    pub messages: Vec<Arc<str>>,
    pub moved_lids: Vec<EntityId>,
    /// The lids the screen took control of, moved or not: a quick-loot take still waiting to move
    /// one of them is void.
    pub claimed_lids: Vec<EntityId>,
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
        feedback.claimed_lids.push(refr_entity_id(ref_key));
        move_lid(world.lids, ref_key, open, feedback);
    }
}

/// Seconds from the list changing to the lid starting, for a quick-loot take. Measured in the
/// original at 60 fps, job `20261214-1215-cl_quick`: the list changes, and the drawer motion starts
/// about 0.05 s later. The transfer screen's lid start has not been measured this way and starts
/// at once.
pub const QUICK_LOOT_LID_LAG_SECONDS: f32 = 0.05;

/// Seconds from a quick-loot take that empties a closed container to its lid starting to close
/// again; the lid opens after [`QUICK_LOOT_LID_LAG_SECONDS`] and holds open in between. Measured in
/// the original at 60 fps, job `20261218-1609-cl_lid_lookaway` segment 6 (the only stack of the
/// closed drawer, a 100 ms tap of E), one sample, each time +-0.017 s: the list changed at 1.329 s,
/// the drawer moved from 1.378 s to 1.712 s, held, and started to close at 2.262 s, 0.933 s after
/// the take (a hold of 0.55 s after the opening's last motion).
pub const EMPTIED_CLOSED_LID_CLOSES_AFTER_SECONDS: f32 = 0.933;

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
    lid: EntityId,
    motion: LidMotion,
    seconds_left: f32,
    /// Whether a frame has passed since the take. The take came in during the frame that releases
    /// it first, at a moment the frame does not know, so that frame does not count.
    counting: bool,
}

impl PendingLid {
    fn new(ref_key: &str, motion: LidMotion, seconds_left: f32) -> Self {
        Self {
            ref_key: ref_key.to_owned(),
            lid: refr_entity_id(ref_key),
            motion,
            seconds_left,
            counting: false,
        }
    }
}

/// The lids that run on the frame's own time, and the quick-loot lids waiting to start. Each
/// moving lid runs on the frame's own time until its clip ends, so it moves in sight while a
/// screen pauses the world, also a lid still closing when the next container's screen opens. A
/// waiting lid counts down on the same time and starts whatever the aim does in the meantime; the
/// screen taking control of its container voids it.
#[derive(Debug, Default)]
pub struct LidsOnFrameTime {
    lids: Vec<EntityId>,
    pending: Vec<PendingLid>,
    /// The lids [`Self::release_due`] started this frame, with the seconds of the frame that
    /// passed after their deadline.
    started: Vec<(EntityId, f32)>,
}

/// How far each clip advances in one frame, from [`LidsOnFrameTime::clock`].
pub struct LidClock<'a> {
    moving: &'a [EntityId],
    started: &'a [(EntityId, f32)],
}

impl LidClock<'_> {
    /// The seconds the clip of `entity` advances in a frame of `times`: a lid that started this
    /// frame, the part of the frame after its deadline; a lid on frame time, the frame's own
    /// time; every other clip, the world's.
    pub fn seconds(&self, entity: EntityId, times: FrameTimes) -> f32 {
        if let Some((_, after_deadline)) = self.started.iter().find(|(lid, _)| *lid == entity) {
            after_deadline.min(times.frame)
        } else if self.moving.contains(&entity) {
            times.frame
        } else {
            times.world
        }
    }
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
    /// [`LidMotion`]) [`QUICK_LOOT_LID_LAG_SECONDS`] after the take's own frame.
    pub fn schedule_quick_loot_take(&mut self, ref_key: &str, motion: LidMotion) {
        self.schedule(ref_key, motion);
    }

    /// Tells the sim which placed container the aim rests on, `None` for none, and closes the lid
    /// of the container whose quick-loot list that took away, unless the transfer screen shows
    /// that container: the screen owns its lid and closes it with itself.
    pub fn follow_aim(&mut self, sim: &mut SimWorld, aimed: Option<AimedContainer>) {
        let Some(left) = sim.set_aimed_container(aimed) else {
            return;
        };
        if sim.container_menu_ref() == Some(left.as_str()) {
            return;
        }
        self.schedule_target_lost(&left);
    }

    /// Queues the lid of the container `ref_key`, whose quick-loot list the aim just lost, to
    /// close; a lid that is closed stays as it is. The original closed the drawer within 0.39 s
    /// of a look away (job `20261218-1609-cl_lid_lookaway`, drawer out of view, so neither the
    /// start nor the speed was measured); the take's lag and the container's own `Close` sequence
    /// fit that bound and are assumed, not measured.
    fn schedule_target_lost(&mut self, ref_key: &str) {
        self.schedule(ref_key, LidMotion::Close);
    }

    fn schedule(&mut self, ref_key: &str, motion: LidMotion) {
        self.pending
            .push(PendingLid::new(ref_key, motion, QUICK_LOOT_LID_LAG_SECONDS));
    }

    /// Voids the quick-loot takes still waiting to move the lids `claimed`.
    fn void_pending(&mut self, claimed: &[EntityId]) {
        self.pending
            .retain(|waiting| !claimed.contains(&waiting.lid));
    }

    /// Follows what the screen did to the lids: its claims void the waiting takes, its moves run
    /// on frame time.
    pub fn follow_screen(&mut self, feedback: &ScreenFeedback) {
        self.void_pending(&feedback.claimed_lids);
        self.set_moving(feedback.moved_lids.iter().copied());
    }

    /// Lets `frame_dt` pass for the waiting lids and starts the due ones, in the order of their
    /// deadlines (the order they were taken in for equal ones), through the path the transfer
    /// screen uses, then runs them on frame time. Each lid takes at most one command per frame,
    /// the earliest due; a later one waits for the next frame, so the second of two takes of one
    /// container in a frame starts up to one frame late.
    pub fn release_due(&mut self, frame_dt: f32, lids: &mut AnimatedObjects) {
        self.started.clear();
        for waiting in &mut self.pending {
            if waiting.counting {
                waiting.seconds_left -= frame_dt;
            }
            waiting.counting = true;
        }
        let mut queue = std::mem::take(&mut self.pending);
        queue.sort_by(|a, b| a.seconds_left.total_cmp(&b.seconds_left));
        let mut released = Vec::new();
        for waiting in queue {
            if waiting.seconds_left > 0.0 || released.contains(&waiting.lid) {
                self.pending.push(waiting);
                continue;
            }
            released.push(waiting.lid);
            let past_deadline = (-waiting.seconds_left).min(frame_dt);
            let mut feedback = ScreenFeedback::default();
            match waiting.motion {
                LidMotion::Open => move_lid(lids, &waiting.ref_key, true, &mut feedback),
                LidMotion::Close => move_lid(lids, &waiting.ref_key, false, &mut feedback),
                LidMotion::Emptied => match lids.target_is_open(waiting.lid) {
                    Some(false) => {
                        move_lid(lids, &waiting.ref_key, true, &mut feedback);
                        if !feedback.moved_lids.is_empty() {
                            self.queue_hold_close(&waiting.ref_key, past_deadline);
                        }
                    }
                    Some(true) | None => move_lid(lids, &waiting.ref_key, false, &mut feedback),
                },
            }
            self.started.extend(
                feedback
                    .moved_lids
                    .iter()
                    .map(|moved| (*moved, past_deadline)),
            );
            self.set_moving(feedback.moved_lids);
        }
    }

    /// Queues the close that ends the hold of a lid an emptying take opened from closed: due
    /// [`EMPTIED_CLOSED_LID_CLOSES_AFTER_SECONDS`] after the take, the opening having been due
    /// `past_deadline` before the end of this frame. Assumption, unmeasured: a lid still closing
    /// when the take empties its container opens and holds the same way.
    fn queue_hold_close(&mut self, ref_key: &str, past_deadline: f32) {
        let mut close = PendingLid::new(
            ref_key,
            LidMotion::Close,
            EMPTIED_CLOSED_LID_CLOSES_AFTER_SECONDS - QUICK_LOOT_LID_LAG_SECONDS - past_deadline,
        );
        close.counting = true;
        self.pending.push(close);
    }

    /// The clip clock of this frame; a lid whose clip ended is forgotten, by `playing`.
    pub fn clock(&mut self, playing: impl Fn(EntityId) -> bool) -> LidClock<'_> {
        self.lids.retain(|lid| playing(*lid));
        LidClock {
            moving: &self.lids,
            started: &self.started,
        }
    }

    /// One frame of the clips: the lids due start, then every playing clip advances by the
    /// seconds its [`LidClock`] gives it, `times.world` being the step the world gives a clip.
    pub fn advance_clips(&mut self, objects: &mut AnimatedObjects, times: FrameTimes) {
        self.release_due(times.frame, objects);
        let clock = self.clock(|entity| objects.is_playing(entity));
        objects.tick_each(|entity| clock.seconds(entity, times));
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
        let mut lids = LidsOnFrameTime::default();
        lids.set_moving([LID]);

        let clock = lids.clock(|_| true);

        assert_eq!(
            clock.seconds(
                LID,
                FrameTimes {
                    world: 0.0,
                    frame: 0.016
                }
            ),
            0.016
        );
        assert_eq!(
            clock.seconds(
                DOOR,
                FrameTimes {
                    world: 0.0,
                    frame: 0.016
                }
            ),
            0.0
        );
        assert_eq!(
            clock.seconds(
                DOOR,
                FrameTimes {
                    world: 0.5,
                    frame: 0.016
                }
            ),
            0.5
        );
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

        let clock = lids.clock(|_| true);
        assert_eq!(
            clock.seconds(
                LID,
                FrameTimes {
                    world: 0.0,
                    frame: 0.016
                }
            ),
            0.016
        );
        assert_eq!(
            clock.seconds(
                OTHER_LID,
                FrameTimes {
                    world: 0.0,
                    frame: 0.016
                }
            ),
            0.016
        );

        let clock = lids.clock(|lid| lid == OTHER_LID);
        assert_eq!(
            clock.seconds(
                LID,
                FrameTimes {
                    world: 0.0,
                    frame: 0.016
                }
            ),
            0.0
        );
        assert_eq!(
            clock.seconds(
                OTHER_LID,
                FrameTimes {
                    world: 0.0,
                    frame: 0.016
                }
            ),
            0.016
        );
        assert_eq!(
            lids.clock(|_| true).seconds(
                LID,
                FrameTimes {
                    world: 0.0,
                    frame: 0.016
                }
            ),
            0.0,
            "a finished lid is forgotten"
        );
    }

    mod lid {
        use super::*;
        use crate::anim::Cycle;
        use crate::rendering::animated_objects::AnimatedObjectEvent;
        use crate::rendering::animated_objects::tests::{placed, rig};
        use crate::sim::container_menu::tests::{
            BIN_REF, GIZMO, PISTOL, SPROCKET, entry, the_bin, world_looking_into_with,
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

        /// The lag of the original between the list changing and the drawer starting, measured at
        /// 60 fps in job `20261214-1215-cl_quick`; written out so that a changed production
        /// constant does not move the expectation along.
        const MEASURED_LAG: f32 = 0.05;

        fn lid() -> EntityId {
            refr_entity_id(BIN_REF)
        }

        /// The take's own frame, which counts nothing, then a frame of `seconds`.
        fn release_after(
            on_frame_time: &mut LidsOnFrameTime,
            lids: &mut AnimatedObjects,
            seconds: f32,
        ) {
            on_frame_time.release_due(0.0, lids);
            on_frame_time.release_due(seconds, lids);
        }

        fn runs_on_frame_time(on_frame_time: &mut LidsOnFrameTime) -> bool {
            on_frame_time.clock(|_| true).seconds(
                lid(),
                FrameTimes {
                    world: -1.0,
                    frame: 1.0,
                },
            ) >= 0.0
        }

        fn take_from_list(sim: &mut SimWorld, lids: &mut AnimatedObjects) -> Vec<EntityId> {
            let motion = sim.take_selected(BIN_REF).unwrap();
            let mut on_frame_time = LidsOnFrameTime::default();
            on_frame_time.schedule_quick_loot_take(BIN_REF, motion);
            release_after(&mut on_frame_time, lids, MEASURED_LAG);
            if runs_on_frame_time(&mut on_frame_time) {
                vec![lid()]
            } else {
                vec![]
            }
        }

        /// Asking for the state the lid already heads for moves nothing.
        fn heads_for(lids: &mut AnimatedObjects, open: bool) -> bool {
            !lids.move_to(lid(), open).unwrap()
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

            assert_eq!(first, [lid()]);
            assert_eq!(second, [] as [EntityId; 0]);
            assert!(heads_for(&mut lids, true));
        }

        #[test]
        fn a_take_starts_the_lid_at_the_measured_lag_and_runs_it_on_frame_time() {
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Open);

            on_frame_time.release_due(0.0, &mut lids);
            assert!(!lids.is_playing(lid()), "no motion in the take's own frame");
            on_frame_time.release_due(MEASURED_LAG - 0.001, &mut lids);
            assert!(!lids.is_playing(lid()), "no motion before the lag");
            on_frame_time.release_due(0.002, &mut lids);

            assert!(lids.is_playing(lid()), "motion once the lag has passed");
            let clock = on_frame_time.clock(|entity| lids.is_playing(entity));
            assert!(
                (clock.seconds(
                    lid(),
                    FrameTimes {
                        world: 0.0,
                        frame: 1.0
                    }
                ) - 0.001)
                    .abs()
                    < 1e-6
            );
            on_frame_time.release_due(0.016, &mut lids);
            let clock = on_frame_time.clock(|entity| lids.is_playing(entity));
            assert_eq!(
                clock.seconds(
                    lid(),
                    FrameTimes {
                        world: 0.0,
                        frame: 0.016
                    }
                ),
                0.016
            );
        }

        #[test]
        fn a_take_counts_the_frames_own_time_while_the_world_stands_still() {
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Open);
            let paused = |frame| FrameTimes { world: 0.0, frame };

            on_frame_time.advance_clips(&mut lids, paused(0.0));
            assert!(!lids.is_playing(lid()), "no motion in the take's own frame");
            on_frame_time.advance_clips(&mut lids, paused(MEASURED_LAG + 0.01));

            assert!(lids.is_playing(lid()), "motion once the lag has passed");
        }

        #[test]
        fn a_slow_frame_starts_the_lid_and_advances_it_only_by_the_time_past_the_deadline() {
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Open);

            on_frame_time.release_due(0.1, &mut lids);
            assert!(
                !lids.is_playing(lid()),
                "the take's own frame counts nothing"
            );
            on_frame_time.release_due(0.1, &mut lids);

            assert!(lids.is_playing(lid()));
            let advance = on_frame_time.clock(|_| true).seconds(
                lid(),
                FrameTimes {
                    world: 0.0,
                    frame: 0.1,
                },
            );
            assert!((advance - (0.1 - MEASURED_LAG)).abs() < 1e-6, "{advance}");
        }

        #[test]
        fn a_frame_of_clips_starts_a_due_lid_before_it_advances_it_by_the_time_past_the_deadline() {
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Open);
            let slow_frame = FrameTimes {
                world: 0.0,
                frame: 0.1,
            };

            on_frame_time.advance_clips(&mut lids, slow_frame);
            on_frame_time.advance_clips(&mut lids, slow_frame);

            let steps = lids.steps();
            assert_eq!(steps.len(), 1, "{steps:?}");
            assert_eq!(steps[0].0, lid());
            assert!(
                (steps[0].1 - (0.1 - MEASURED_LAG)).abs() < 1e-6,
                "{steps:?}"
            );
        }

        #[test]
        fn the_screen_taking_control_voids_the_waiting_take_of_its_container() {
            let mut sim = world_looking_into_with(vec![entry(GIZMO, 2), entry(SPROCKET, 1)], None);
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            let motion = sim.take_selected(BIN_REF).unwrap();
            on_frame_time.schedule_quick_loot_take(BIN_REF, motion);
            on_frame_time.release_due(0.0, &mut lids);
            let mut world = ScreenWorld {
                sim: &mut sim,
                lids: &mut lids,
            };
            let mut screen = ScreenFeedback::default();
            open(&mut world, &mut screen);
            close(&mut world, &mut screen);
            on_frame_time.follow_screen(&screen);

            on_frame_time.release_due(MEASURED_LAG, &mut lids);

            assert!(
                heads_for(&mut lids, false),
                "the take did not reopen the lid"
            );
        }

        #[test]
        fn the_screen_taking_control_of_another_container_leaves_the_waiting_take() {
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Open);
            on_frame_time.follow_screen(&ScreenFeedback {
                claimed_lids: vec![OTHER_LID],
                ..ScreenFeedback::default()
            });

            release_after(&mut on_frame_time, &mut lids, MEASURED_LAG);

            assert!(lids.is_playing(lid()));
        }

        #[test]
        fn an_open_and_a_later_close_due_in_one_slow_frame_start_in_two_frames() {
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Open);
            release_after(&mut on_frame_time, &mut lids, 0.02);
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Close);
            on_frame_time.release_due(0.0, &mut lids);

            on_frame_time.release_due(0.06, &mut lids);
            let clock = on_frame_time.clock(|entity| lids.is_playing(entity));
            assert!(
                (clock.seconds(
                    lid(),
                    FrameTimes {
                        world: 0.0,
                        frame: 0.06
                    }
                ) - 0.03)
                    .abs()
                    < 1e-6
            );
            assert!(
                heads_for(&mut lids, true),
                "the close waits for the next frame"
            );

            on_frame_time.release_due(0.016, &mut lids);
            let clock = on_frame_time.clock(|entity| lids.is_playing(entity));
            assert_eq!(
                clock.seconds(
                    lid(),
                    FrameTimes {
                        world: 0.0,
                        frame: 0.016
                    }
                ),
                0.016,
                "charged the time past its deadline, capped at the frame"
            );
            assert!(heads_for(&mut lids, false));
        }

        #[test]
        fn two_staggered_opens_charge_the_lid_only_for_the_first() {
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Open);
            release_after(&mut on_frame_time, &mut lids, 0.02);
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Open);
            on_frame_time.release_due(0.0, &mut lids);

            on_frame_time.release_due(0.06, &mut lids);
            let clock = on_frame_time.clock(|entity| lids.is_playing(entity));
            assert!(
                (clock.seconds(
                    lid(),
                    FrameTimes {
                        world: 0.0,
                        frame: 0.06
                    }
                ) - 0.03)
                    .abs()
                    < 1e-6
            );

            on_frame_time.release_due(0.016, &mut lids);
            let clock = on_frame_time.clock(|entity| lids.is_playing(entity));
            assert_eq!(
                clock.seconds(
                    lid(),
                    FrameTimes {
                        world: 0.0,
                        frame: 0.016
                    }
                ),
                0.016
            );
        }

        /// The player advances a clip by at most 0.1 s a frame, so a one second clip takes about ten
        /// frames, in each of which a no-op open is due.
        #[test]
        fn a_clip_that_finishes_in_a_frame_with_another_take_due_still_writes_its_pose() {
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Open);
            release_after(&mut on_frame_time, &mut lids, MEASURED_LAG);
            let mut finished_with_a_pose = false;

            for _ in 0..15 {
                on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Open);
                on_frame_time.release_due(0.1, &mut lids);
                let clock = on_frame_time.clock(|entity| lids.is_playing(entity));
                lids.tick_each(|entity| {
                    clock.seconds(
                        entity,
                        FrameTimes {
                            world: 0.0,
                            frame: 0.1,
                        },
                    )
                });
                if !lids.is_playing(lid()) {
                    finished_with_a_pose = lids.has_updates();
                    break;
                }
            }

            assert!(
                finished_with_a_pose,
                "the finishing frame writes its final pose"
            );
        }

        #[test]
        fn a_released_take_is_gone() {
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Open);
            release_after(&mut on_frame_time, &mut lids, MEASURED_LAG);
            lids.move_to(lid(), false).unwrap();

            on_frame_time.release_due(MEASURED_LAG, &mut lids);

            assert!(heads_for(&mut lids, false), "the take did not run twice");
        }

        #[test]
        fn an_open_and_a_close_due_together_start_in_two_frames_and_the_lid_ends_closing() {
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Open);
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Close);

            release_after(&mut on_frame_time, &mut lids, MEASURED_LAG);
            assert!(heads_for(&mut lids, true), "the open releases first");

            on_frame_time.release_due(0.016, &mut lids);
            assert!(heads_for(&mut lids, false), "the close follows next frame");
        }

        #[test]
        fn entries_queued_out_of_deadline_order_release_the_earliest_first() {
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Close);
            on_frame_time.pending[0].seconds_left = -0.01;
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Open);
            on_frame_time.pending[1].seconds_left = -0.03;

            on_frame_time.release_due(0.0, &mut lids);
            assert!(
                heads_for(&mut lids, true),
                "the earlier deadline went first"
            );

            on_frame_time.release_due(0.016, &mut lids);
            assert!(heads_for(&mut lids, false), "the later one followed");
        }

        /// Takes a stack that leaves others, so the lid opens, and runs the take until it started.
        fn open_by_a_take(
            sim: &mut SimWorld,
            lids: &mut AnimatedObjects,
            on_frame_time: &mut LidsOnFrameTime,
        ) {
            let motion = sim.take_selected(BIN_REF).unwrap();
            on_frame_time.schedule_quick_loot_take(BIN_REF, motion);
            release_after(on_frame_time, lids, MEASURED_LAG);
        }

        fn aim(sim: &mut SimWorld, on_frame_time: &mut LidsOnFrameTime, at_bin: bool) {
            on_frame_time.follow_aim(sim, at_bin.then(the_bin));
        }

        fn partly_looted_open_bin() -> (SimWorld, AnimatedObjects, LidsOnFrameTime) {
            let mut sim = world_looking_into_with(vec![entry(GIZMO, 1), entry(SPROCKET, 1)], None);
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            open_by_a_take(&mut sim, &mut lids, &mut on_frame_time);
            (sim, lids, on_frame_time)
        }

        #[test]
        fn losing_the_list_of_a_partly_looted_container_closes_its_lid_after_the_take_lag() {
            let (mut sim, mut lids, mut on_frame_time) = partly_looted_open_bin();

            aim(&mut sim, &mut on_frame_time, false);
            on_frame_time.release_due(0.0, &mut lids);
            on_frame_time.release_due(MEASURED_LAG - 0.001, &mut lids);
            assert!(heads_for(&mut lids, true), "still open within the lag");
            on_frame_time.release_due(0.002, &mut lids);

            assert!(heads_for(&mut lids, false));
        }

        #[test]
        fn losing_the_list_while_the_screen_shows_the_container_leaves_its_lid_to_the_screen() {
            let (mut sim, mut lids, mut on_frame_time) = partly_looted_open_bin();
            let mut screen = ScreenFeedback::default();
            open(
                &mut ScreenWorld {
                    sim: &mut sim,
                    lids: &mut lids,
                },
                &mut screen,
            );
            on_frame_time.follow_screen(&screen);

            aim(&mut sim, &mut on_frame_time, false);
            release_after(&mut on_frame_time, &mut lids, 1.0);

            assert!(heads_for(&mut lids, true), "open while the screen shows it");
        }

        #[test]
        fn the_screen_taking_control_voids_a_waiting_look_away_close() {
            let (mut sim, mut lids, mut on_frame_time) = partly_looted_open_bin();
            aim(&mut sim, &mut on_frame_time, false);
            on_frame_time.release_due(0.0, &mut lids);

            on_frame_time.follow_screen(&ScreenFeedback {
                claimed_lids: vec![lid()],
                ..ScreenFeedback::default()
            });
            on_frame_time.release_due(MEASURED_LAG, &mut lids);

            assert!(heads_for(&mut lids, true), "the look-away close was voided");
        }

        #[test]
        fn keeping_the_list_leaves_the_lid_open() {
            let (mut sim, mut lids, mut on_frame_time) = partly_looted_open_bin();

            aim(&mut sim, &mut on_frame_time, true);
            release_after(&mut on_frame_time, &mut lids, 5.16);

            assert!(heads_for(&mut lids, true));
        }

        #[test]
        fn aiming_at_and_away_from_a_container_without_a_take_moves_nothing() {
            let mut sim = world_looking_into_with(vec![entry(GIZMO, 1), entry(SPROCKET, 1)], None);
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();

            aim(&mut sim, &mut on_frame_time, false);
            aim(&mut sim, &mut on_frame_time, true);
            release_after(&mut on_frame_time, &mut lids, 1.0);

            assert!(!lids.is_playing(lid()));
            assert!(heads_for(&mut lids, false));
        }

        /// The shortest look away measured, 0.385 s, closed the drawer.
        #[test]
        fn a_short_look_away_closes_the_lid_and_the_return_does_not_reopen_it() {
            let (mut sim, mut lids, mut on_frame_time) = partly_looted_open_bin();

            aim(&mut sim, &mut on_frame_time, false);
            on_frame_time.release_due(0.0, &mut lids);
            on_frame_time.release_due(0.016, &mut lids);
            aim(&mut sim, &mut on_frame_time, true);
            for _ in 0..30 {
                on_frame_time.release_due(0.016, &mut lids);
            }

            assert!(heads_for(&mut lids, false));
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

        /// The original's close after an emptying take on a closed drawer, from the take, written
        /// out so that a changed production constant does not move the expectation along.
        const MEASURED_CLOSE_AFTER_TAKE: f32 = 0.933;

        #[test]
        fn the_take_that_empties_a_closed_container_opens_its_lid_holds_it_and_closes_it() {
            let mut sim = world_looking_into_with(vec![entry(GIZMO, 1)], None);
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            let motion = sim.take_selected(BIN_REF).unwrap();
            on_frame_time.schedule_quick_loot_take(BIN_REF, motion);

            release_after(&mut on_frame_time, &mut lids, MEASURED_LAG);
            assert!(heads_for(&mut lids, true), "opens after the lag");
            on_frame_time.release_due(MEASURED_CLOSE_AFTER_TAKE - MEASURED_LAG - 0.002, &mut lids);
            assert!(heads_for(&mut lids, true), "held until the measured close");
            on_frame_time.release_due(0.004, &mut lids);

            assert!(heads_for(&mut lids, false), "closes after the hold");
        }

        /// The emptied list stays the container's, so the aim kept on it every frame neither cuts
        /// the hold short nor adds a close.
        #[test]
        fn an_emptied_container_kept_in_aim_holds_its_lid_for_the_whole_hold() {
            let mut sim = world_looking_into_with(vec![entry(GIZMO, 1)], None);
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            let motion = sim.take_selected(BIN_REF).unwrap();
            on_frame_time.schedule_quick_loot_take(BIN_REF, motion);
            on_frame_time.release_due(0.0, &mut lids);
            let frame = 0.01;
            let frames_before_close = ((MEASURED_CLOSE_AFTER_TAKE - 0.005) / frame) as usize;

            for _ in 0..frames_before_close {
                aim(&mut sim, &mut on_frame_time, true);
                on_frame_time.release_due(frame, &mut lids);
            }
            assert!(heads_for(&mut lids, true), "held through the aim syncs");
            for _ in 0..100 {
                aim(&mut sim, &mut on_frame_time, true);
                on_frame_time.release_due(frame, &mut lids);
            }

            assert!(heads_for(&mut lids, false), "closed once, after the hold");
            assert!(on_frame_time.pending.is_empty(), "nothing else queued");
        }

        #[test]
        fn the_close_after_the_hold_starts_by_the_time_past_its_deadline() {
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Emptied);
            on_frame_time.release_due(0.0, &mut lids);
            on_frame_time.release_due(MEASURED_LAG + 0.01, &mut lids);

            on_frame_time.release_due(MEASURED_CLOSE_AFTER_TAKE - MEASURED_LAG, &mut lids);

            let advance = on_frame_time.clock(|_| true).seconds(
                lid(),
                FrameTimes {
                    world: 0.0,
                    frame: MEASURED_CLOSE_AFTER_TAKE,
                },
            );
            assert!((advance - 0.01).abs() < 1e-5, "{advance}");
            assert!(heads_for(&mut lids, false));
        }

        /// Opens a closed lid through an emptying take and leaves its hold's close waiting.
        fn holding_after_an_emptying_take() -> (AnimatedObjects, LidsOnFrameTime) {
            let mut lids = lids_with_closed_cabinet();
            let mut on_frame_time = LidsOnFrameTime::default();
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Emptied);
            release_after(&mut on_frame_time, &mut lids, MEASURED_LAG);
            (lids, on_frame_time)
        }

        #[test]
        fn the_screen_taking_control_voids_the_waiting_close_of_a_hold() {
            let (mut lids, mut on_frame_time) = holding_after_an_emptying_take();

            on_frame_time.follow_screen(&ScreenFeedback {
                claimed_lids: vec![lid()],
                ..ScreenFeedback::default()
            });
            on_frame_time.release_due(MEASURED_CLOSE_AFTER_TAKE, &mut lids);

            assert!(heads_for(&mut lids, true), "the screen owns the lid now");
        }

        #[test]
        fn a_lid_unloaded_during_its_hold_is_left_alone() {
            let (mut lids, mut on_frame_time) = holding_after_an_emptying_take();
            lids.apply_events(vec![AnimatedObjectEvent::Removed(lid())]);

            on_frame_time.release_due(MEASURED_CLOSE_AFTER_TAKE, &mut lids);

            assert!(!lids.contains(lid()));
            assert!(on_frame_time.pending.is_empty(), "the close was spent");
            let clock = on_frame_time.clock(|entity| lids.is_playing(entity));
            assert_eq!(
                clock.seconds(
                    lid(),
                    FrameTimes {
                        world: 0.0,
                        frame: 0.016
                    }
                ),
                0.0,
                "nothing set moving"
            );
        }

        #[test]
        fn the_hold_close_is_due_the_measured_time_after_the_take() {
            let mut on_frame_time = LidsOnFrameTime::default();

            on_frame_time.queue_hold_close(BIN_REF, 0.01);

            let [close] = on_frame_time.pending.as_slice() else {
                panic!("one close queued: {:?}", on_frame_time.pending);
            };
            assert_eq!(close.motion, LidMotion::Close);
            let expected = MEASURED_CLOSE_AFTER_TAKE - MEASURED_LAG - 0.01;
            assert!((close.seconds_left - expected).abs() < 1e-6, "{close:?}");
            assert!(close.counting, "counts from the next frame on");
        }

        /// Chosen, unmeasured: a lid still closing when the take empties its container opens, holds
        /// and closes as a closed one does.
        #[test]
        fn the_take_that_empties_a_container_whose_lid_is_closing_opens_holds_and_closes_it() {
            let mut lids = lids_with_closed_cabinet();
            lids.move_to(lid(), true).unwrap();
            lids.move_to(lid(), false).unwrap();
            let mut on_frame_time = LidsOnFrameTime::default();
            on_frame_time.schedule_quick_loot_take(BIN_REF, LidMotion::Emptied);

            release_after(&mut on_frame_time, &mut lids, MEASURED_LAG);
            assert!(heads_for(&mut lids, true), "opens again");
            on_frame_time.release_due(MEASURED_CLOSE_AFTER_TAKE - MEASURED_LAG + 0.002, &mut lids);

            assert!(heads_for(&mut lids, false), "closes after the hold");
        }

        #[test]
        fn the_take_that_empties_an_open_container_closes_it_without_opening_it_again() {
            let (mut sim, mut lids, mut on_frame_time) = partly_looted_open_bin();
            let motion = sim.take_selected(BIN_REF).unwrap();
            on_frame_time.schedule_quick_loot_take(BIN_REF, motion);
            release_after(&mut on_frame_time, &mut lids, MEASURED_LAG);
            assert!(heads_for(&mut lids, false), "closes at once");

            for _ in 0..80 {
                on_frame_time.release_due(0.016, &mut lids);
            }

            assert!(heads_for(&mut lids, false), "no hold and no second close");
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
