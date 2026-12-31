//! Seating the player in furniture whose seating is built: which bases those are (the catalog's
//! verdict, [`seats_the_player`]), where on the reference the player is placed and what a player
//! activation of such furniture does: seat them, or ask both graphs for the exit. The simulation
//! ends the stay at the end of the exit animation.

use glam::Vec3;
use thiserror::Error;

use super::world_streamer::PlacementPoseError;
use crate::anim::actor::furniture_entry::EntryRefusal;
use crate::assets::db::DbClient;
use crate::assets::db::furniture::{FurnitureMarker, MarkerOffset};
use crate::assets::db::placed_pose::PlacedPose;
use crate::assets::furniture_catalog::{
    FurnitureCatalog, NotBuilt, UnknownFurniture, load_furniture_catalog,
};
use crate::bethesda_space::{
    position_from_engine, position_to_engine, rotation_to_engine,
    rotation_z_from_compass_heading_degrees, yaw_from_rotation_z,
};
use crate::rendering::activation::FurnitureUse;
use crate::rendering::camera::CameraController;
use crate::sim::{FurniturePhase, PlayerFurniture};

pub(super) use crate::anim::actor::EXIT_REQUEST_EVENT;

/// The furniture records of the database at `db_path`; `None`, after one error, when they cannot
/// be read: then no furniture seats the player.
pub(super) fn load_seating_catalog(db_path: &str) -> Option<FurnitureCatalog> {
    let db = match DbClient::new(db_path) {
        Ok(db) => db,
        Err(error) => {
            tracing::error!("furniture: seating is off, the database cannot be opened: {error:#}");
            return None;
        }
    };
    match load_furniture_catalog(&db) {
        Ok(catalog) => Some(catalog),
        Err(error) => {
            tracing::error!("furniture: seating is off, {error}");
            None
        }
    }
}

/// Whether the player's seating is built for the furniture `base`: the catalog holds it and it
/// meets the seating rule.
pub(super) fn seats_the_player(catalog: Option<&FurnitureCatalog>, base: Option<&str>) -> bool {
    catalog
        .zip(base)
        .is_some_and(|(catalog, base)| catalog.seats_player(base))
}

/// Where the player sits in a furniture reference: on its marker, in game units.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct FurnitureSeat {
    pub reference: String,
    pub position: [f32; 3],
    /// The Z rotation of the furniture reference, in radians.
    pub rotation_z: f32,
    /// The marker's heading relative to the reference.
    pub heading_degrees: f32,
    /// The keywords (form keys) of the furniture's base, which choose the player's animation.
    pub keywords: Vec<String>,
}

impl FurnitureSeat {
    fn with_keywords(self, keywords: &[String]) -> Self {
        Self {
            keywords: keywords.to_vec(),
            ..self
        }
    }

    pub(super) fn engine_position(&self) -> Vec3 {
        let [x, y, z] = self.position;
        position_to_engine(x, y, z)
    }
}

/// Why built furniture does not seat the player.
#[derive(Debug, Error)]
pub(super) enum SeatRefusal {
    #[error("the furniture catalog is not loaded")]
    CatalogUnavailable,
    #[error("its base is not known")]
    BaseUnknown,
    #[error(transparent)]
    UnknownFurniture(#[from] UnknownFurniture),
    #[error(transparent)]
    Placement(#[from] PlacementPoseError),
    #[error(
        "it is rotated by {0:?} radians and only a reference rotated about the vertical axis alone seats"
    )]
    Rotated([f32; 3]),
    #[error("its base has {0} markers and only a single marker seats")]
    MarkerCount(usize),
    #[error("its marker heading is {0} and is not finite")]
    MarkerHeadingNotFinite(f32),
    #[error("the player is in furniture {0}")]
    SeatedElsewhere(String),
    #[error(transparent)]
    Entry(#[from] EntryRefusal),
}

/// Why a furniture activation that the engine does not turn into a seat seats nobody.
#[derive(Debug, Error)]
pub(super) enum NotSeated {
    #[error("the activator is not the player")]
    ActivatorIsNotThePlayer,
    #[error(transparent)]
    NotBuilt(NotBuilt),
    #[error("no base is known to the script link, so no furniture seats the player")]
    BaseUnknown,
}

/// The seat of `reference`, from the catalog's markers of its `base` and its placement.
pub(super) fn seat_from(
    reference: &str,
    catalog: Option<&FurnitureCatalog>,
    base: Option<&str>,
    placement: impl FnOnce() -> Result<PlacedPose, PlacementPoseError>,
) -> Result<FurnitureSeat, SeatRefusal> {
    let catalog = catalog.ok_or(SeatRefusal::CatalogUnavailable)?;
    let base = base.ok_or(SeatRefusal::BaseUnknown)?;
    let definition = catalog.get(base)?;
    seat_on_marker(reference, &placement()?, &definition.markers)
        .map(|seat| seat.with_keywords(&definition.keywords))
}

/// The marker offset, local to the reference, in the world frame of a reference turned by
/// `rotation_z` about the vertical axis, in game units. The turn is done in engine space, which
/// holds the project's one rotation convention.
fn marker_offset_of_turned_reference(offset: &MarkerOffset, rotation_z: f32) -> [f32; 3] {
    let local = position_to_engine(offset.x, offset.y, offset.z);
    let turned = rotation_to_engine(0.0, 0.0, rotation_z) * local;
    position_from_engine(turned).to_array()
}

/// The seat on the single marker of a reference rotated about the vertical axis only. The frame
/// of a marker offset on a reference rotated about another axis is not known.
pub(super) fn seat_on_marker(
    reference: &str,
    placement: &PlacedPose,
    markers: &[FurnitureMarker],
) -> Result<FurnitureSeat, SeatRefusal> {
    let [rotation_x, rotation_y, rotation_z] = placement.rotation;
    if rotation_x != 0.0 || rotation_y != 0.0 {
        return Err(SeatRefusal::Rotated(placement.rotation));
    }
    let [marker] = markers else {
        return Err(SeatRefusal::MarkerCount(markers.len()));
    };
    if !marker.heading_degrees.is_finite() {
        return Err(SeatRefusal::MarkerHeadingNotFinite(marker.heading_degrees));
    }
    let [x, y, z] = placement.position;
    let [offset_x, offset_y, offset_z] =
        marker_offset_of_turned_reference(&marker.offset, rotation_z);
    Ok(FurnitureSeat {
        reference: reference.to_owned(),
        position: [x + offset_x, y + offset_y, z + offset_z],
        rotation_z,
        heading_degrees: marker.heading_degrees,
        keywords: Vec::new(),
    })
}

/// What a player activation of built furniture does.
#[derive(Debug)]
pub(super) enum FurnitureActivation {
    /// The player sits on the seat; nothing else happens.
    Sit(FurnitureSeat),
    /// The seated occupant asks to get out.
    RequestExit,
    /// The occupant is not seated (already leaving): the activation changes nothing.
    NotSeated(FurniturePhase),
    /// The activation goes on as before without seating the player.
    Refused(SeatRefusal),
}

/// What a player activation of built furniture `reference` does, given whom it seats.
pub(super) fn player_activation_of(
    reference: &str,
    occupant: Option<&PlayerFurniture>,
    seat: impl FnOnce() -> Result<FurnitureSeat, SeatRefusal>,
) -> FurnitureActivation {
    match occupant {
        None => seating_trigger(seat),
        Some(occupied) if occupied.reference.eq_ignore_ascii_case(reference) => {
            exit_request(occupied.phase)
        }
        Some(occupied) => {
            FurnitureActivation::Refused(SeatRefusal::SeatedElsewhere(occupied.reference.clone()))
        }
    }
}

/// The seating trigger: a player activation of built furniture the player does not occupy seats
/// them in it.
fn seating_trigger(
    seat: impl FnOnce() -> Result<FurnitureSeat, SeatRefusal>,
) -> FurnitureActivation {
    seat().map_or_else(FurnitureActivation::Refused, FurnitureActivation::Sit)
}

/// The exit request: an activation of the furniture by its seated occupant asks to get out, once.
fn exit_request(phase: FurniturePhase) -> FurnitureActivation {
    match phase {
        FurniturePhase::Seated => FurnitureActivation::RequestExit,
        FurniturePhase::Entering | FurniturePhase::Leaving => FurnitureActivation::NotSeated(phase),
    }
}

/// What a player activation of built furniture reaches.
pub(super) trait FurnitureWorld {
    fn occupant(&self) -> Option<PlayerFurniture>;
    fn camera(&mut self) -> &mut CameraController;
    /// The seat of `reference`, once its furniture's entry is checked before anyone moves.
    fn seat_of(&mut self, reference: &str) -> Result<FurnitureSeat, SeatRefusal>;
    /// Places the player on the seat, makes them its occupant and starts their furniture
    /// animation, entered by the event the furniture's graph names.
    fn sit(&mut self, seat: &FurnitureSeat);
    /// Sends `event` to the player's furniture graph and starts the player's leave.
    fn start_player_exit(&mut self, event: &'static str);
    /// Frees the player whose exit was asked for again while its animation never ended.
    fn release_stalled_exit(&mut self);
    /// Sends `event` to the furniture `reference` as its exit request.
    fn request_furniture_exit(&mut self, reference: &str, event: &'static str);
    /// The activation of `reference` as it was before furniture seating existed.
    fn activate_as_before(&mut self, reference: &str);
}

/// Inferred, not measured directly.
fn request_exit(world: &mut impl FurnitureWorld, reference: &str) {
    world.start_player_exit(EXIT_REQUEST_EVENT);
    world.request_furniture_exit(reference, EXIT_REQUEST_EVENT);
}

/// Turns the view the way the seat faces, keeping its pitch.
pub(super) fn face_the_seat(camera: &mut CameraController, seat: &FurnitureSeat) {
    let facing = seat.rotation_z + rotation_z_from_compass_heading_degrees(seat.heading_degrees);
    camera.set_look(yaw_from_rotation_z(facing), camera.pitch());
}

/// The player activates built furniture `reference`.
pub(super) fn player_activates_furniture(world: &mut impl FurnitureWorld, reference: &str) {
    let occupant = world.occupant();
    let activation =
        player_activation_of(reference, occupant.as_ref(), || world.seat_of(reference));
    match activation {
        FurnitureActivation::Sit(seat) => {
            let [x, y, z] = seat.position;
            tracing::info!(
                "furniture: the player sits in {reference} on its marker at ({x}, {y}, {z}); \
                 the view turns to reference rotation plus marker heading {} degrees \
                 (provisional: the original's facing is not measured)",
                seat.heading_degrees
            );
            world.sit(&seat);
            face_the_seat(world.camera(), &seat);
        }
        FurnitureActivation::RequestExit => {
            tracing::info!("furniture: the player asks to leave {reference}");
            request_exit(world, reference);
        }
        FurnitureActivation::NotSeated(phase) => {
            tracing::debug!(
                "furniture: {reference} activated by its occupant while {phase:?}: nothing is sent"
            );
            if phase == FurniturePhase::Leaving {
                world.release_stalled_exit();
            }
        }
        FurnitureActivation::Refused(refusal) => {
            tracing::warn!(
                "furniture: {reference} does not seat the player, {refusal}; activated as before"
            );
            world.activate_as_before(reference);
        }
    }
}

/// Why furniture seats nobody on this activation, when the catalog can say: a script's activation
/// of a catalog base is not the player's; the player's press seats nobody when the reference has
/// no known base or its catalog base lacks a clause of the seating rule. None when nothing explains
/// it: the catalog cannot judge the base, or the base is built.
pub(super) fn why_nobody_is_seated(
    catalog: Option<&FurnitureCatalog>,
    base: Option<&str>,
    activator: Option<&str>,
) -> Option<NotSeated> {
    let player_pressed = FurnitureUse::of_activator(activator) == FurnitureUse::Seats;
    let Some(base) = base else {
        return player_pressed.then_some(NotSeated::BaseUnknown);
    };
    let definition = catalog?.get(base).ok()?;
    if !player_pressed {
        return Some(NotSeated::ActivatorIsNotThePlayer);
    }
    definition.seating.clone().err().map(NotSeated::NotBuilt)
}

pub(super) fn log_not_seated(reference: &str, base: &str, reason: &NotSeated) {
    tracing::info!("activate {reference}: furniture {base} seats nobody: {reason}");
}

/// Says what a press with no default action did. A reference with no known base is a DEBUG line for
/// every activator. For a known base: the reason furniture seated nobody when the catalog gives one
/// (INFO), else, for the player's press, that the engine has no default action for it (DEBUG). A
/// player's press never ends without a line.
pub(super) fn log_press_without_default_action(
    reference: &str,
    catalog: Option<&FurnitureCatalog>,
    base: Option<&str>,
    activator: Option<&str>,
) {
    let Some(base) = base else {
        tracing::debug!("activate {reference}: {}", NotSeated::BaseUnknown);
        return;
    };
    match why_nobody_is_seated(catalog, Some(base), activator) {
        Some(reason) => log_not_seated(reference, base, &reason),
        None if FurnitureUse::of_activator(activator) == FurnitureUse::Seats => {
            tracing::debug!("activate {reference}: the engine has no default action for it");
        }
        None => {}
    }
}

#[cfg(test)]
pub(in crate::rendering) mod tests;
