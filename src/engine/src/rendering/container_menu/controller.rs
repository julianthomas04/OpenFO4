//! What the screen's actions do to the world: the sim's session, the lid of the container it
//! shows, and the sounds the frame loop plays for them.

use super::input::ScreenAction;
use super::sounds::ScreenSounds;
use crate::rendering::animated_objects::AnimatedObjects;
use crate::sim::container_menu::{ContainerMenuError, Pane};
use crate::sim::{SimWorld, refr_entity_id};

/// What the frame loop carries out after the screen acted: sound records to play once.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ScreenFeedback {
    pub sounds: Vec<String>,
}

impl ScreenFeedback {
    fn sound(&mut self, descriptor: Option<&str>) {
        self.sounds.extend(descriptor.map(str::to_owned));
    }
}

/// The parts of the world the screen changes.
pub struct ScreenWorld<'a> {
    pub sim: &'a mut SimWorld,
    pub lids: &'a mut AnimatedObjects,
}

/// Opens the transfer screen on the container the quick-loot list looks into, with the
/// container's open sound.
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
    sounds: Option<&ScreenSounds>,
    feedback: &mut ScreenFeedback,
) {
    let sound = |pick: fn(&ScreenSounds) -> &String| sounds.map(|sounds| pick(sounds).as_str());
    match action {
        ScreenAction::Move(step) => {
            if world.sim.move_container_menu_selection(step) {
                feedback.sound(sound(|sounds| &sounds.focus));
            }
        }
        ScreenAction::PointAt(pane, row) => {
            if world.sim.point_container_menu_at(pane, row) {
                feedback.sound(sound(|sounds| &sounds.focus));
            }
        }
        ScreenAction::SwitchTo(pane) => {
            if world.sim.switch_container_menu_pane(pane) {
                feedback.sound(match pane {
                    Pane::Player => sound(|sounds| &sounds.to_player),
                    Pane::Container => sound(|sounds| &sounds.to_container),
                });
            }
        }
        ScreenAction::Transfer => match world.sim.transfer_container_menu_selection() {
            Ok(_) => {}
            Err(error @ ContainerMenuError::EmptyPane(_)) => {
                tracing::debug!("container screen transfer ignored: {error}");
            }
            Err(error) => {
                tracing::error!("container screen transfer failed, nothing changed: {error}");
            }
        },
        ScreenAction::Close => close(world, feedback),
        ScreenAction::Inactive(role) => {
            tracing::debug!("container screen: {role:?} is not built yet");
        }
    }
}
