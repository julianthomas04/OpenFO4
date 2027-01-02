use std::collections::HashMap;
use std::fmt::Write;

use super::*;
use crate::anim::Cycle;
use crate::anim::actor::ActorAnimator;
use crate::anim::actor::furniture_entry::{EntryRefusal, entry_of};
use crate::anim::actor::tests::furniture_entry::{
    looping_graph_exiting_on, machine_with_a_neither_flag_wildcard,
};
use crate::anim::actor::tests::{looping_exit_test_animator, seat_test_animator};
use crate::anim::behavior::tests::{TestBehaviors, skeleton};
use crate::assets::db::furniture::MarkerOffset;
use crate::assets::db::test_support::{
    FORCE_FIRST_PERSON_KEYWORD_KEY, WITH_FORCE_FIRST_PERSON_KEYWORD, database_with,
};
use crate::assets::furniture_catalog::{NotBuilt, load_furniture_catalog};
use crate::audio::test_support::SharedBuffer;
use crate::bethesda_space::compass_heading_degrees;
use crate::rendering::activation::{Activation, FurnitureUse, resolve};
use crate::rendering::animated_objects::tests::{placed, rig};
use crate::rendering::animated_objects::{AnimatedObjects, DoorState, Settled};
use crate::rendering::camera::CameraController;
use crate::rendering::script_link::PLAYER_REF;
use crate::sim::mouse_look::tests::original_settings;
use crate::sim::player_anim::PlayerAnimation;
use crate::sim::test_world::{SPAWN_AT, flat_world, spawned_at};
use crate::sim::{
    EyeHeights, FIXED_DT, PlayerMovement, SimCommand, SimWorld, WorldClock, refr_entity_id,
};
const DATA_WAKE_UP_POD: &str = "04A011:Fallout4.esm";
const DATA_WAKE_UP_POD_BASE: &str = "02522D:Fallout4.esm";
const MADE_UP_POD_POSITION: [f32; 3] = [310.0, -140.0, 25.0];
const MADE_UP_POD_MARKER_OFFSET_Y: f32 = -41.5;
const MADE_UP_HALF_TURN_HEADING_DEGREES: f32 = 180.0;
const MADE_UP_POD_SEAT: [f32; 3] = [310.0, -181.5, 25.0];
const DATA_SECOND_POD: &str = "0FCAEE:Fallout4.esm";
const MADE_UP_NEAR_HALF_TURN_ROTATION_Z: f32 = 3.1;
const DATA_PREWAR_POD_BASE: &str = "14CC8F:Fallout4.esm";
const FIXTURE_POD_KEYWORD: &str = "keyword-of-the-pod";
const GRAPH_EXIT_REQUEST_EVENT: &str = "standStart";
const TICK_SECONDS: f32 = 0.1;
const TICKS_TO_SETTLE: u32 = 100;

fn pod_marker(heading_degrees: f32) -> FurnitureMarker {
    FurnitureMarker {
        offset: MarkerOffset {
            x: 0.0,
            y: MADE_UP_POD_MARKER_OFFSET_Y,
            z: 0.0,
        },
        heading_degrees,
        keyword: None,
    }
}

fn wake_up_pod_placement() -> PlacedPose {
    PlacedPose {
        position: MADE_UP_POD_POSITION,
        rotation: [0.0; 3],
    }
}

fn seated_in(reference: &str) -> PlayerFurniture {
    PlayerFurniture {
        reference: reference.to_owned(),
        phase: FurniturePhase::Seated,
    }
}

fn assert_close(got: [f32; 3], expected: [f32; 3]) {
    for (got, expected) in got.into_iter().zip(expected) {
        assert!((got - expected).abs() < 1e-3, "{got} against {expected}");
    }
}

fn log_of(level: &str, run: impl FnOnce()) -> Vec<String> {
    let log = SharedBuffer::default();
    let guard = log.capture(level);
    run();
    drop(guard);
    log.drain().lines().map(str::to_owned).collect()
}

fn warnings_of(run: impl FnOnce()) -> Vec<String> {
    log_of("warn", run)
        .into_iter()
        .filter(|line| line.contains("WARN"))
        .collect()
}

const FORCE: &str = FORCE_FIRST_PERSON_KEYWORD_KEY;
const ONE_MARKER_JSON: &str = r#"[{"Offset":{"X":0,"Y":0,"Z":0},"RotationZ":0}]"#;
const TWO_MARKERS_JSON: &str = r#"[{"Offset":{"X":0,"Y":0,"Z":0},"RotationZ":0},{"Offset":{"X":0,"Y":10,"Z":0},"RotationZ":90}]"#;

/// The catalog `statements` fill, from a database that holds the force keyword as the installed
/// one does.
fn catalog_from(statements: &str) -> FurnitureCatalog {
    load_furniture_catalog(&database_with(&format!(
        "{statements} {WITH_FORCE_FIRST_PERSON_KEYWORD}"
    )))
    .unwrap()
}

/// A catalog of the one furniture `base`, with `markers` (JSON) and the keywords `keyword_keys`.
fn catalog_with_base(base: &str, markers: &str, keyword_keys: &[&str]) -> FurnitureCatalog {
    let mut keyword_rows = String::new();
    for key in keyword_keys {
        write!(
            keyword_rows,
            "INSERT INTO form_keywords (form_key, keyword_form_key) VALUES ('{base}', '{key}');"
        )
        .unwrap();
    }
    catalog_from(&format!(
        "INSERT INTO furniture (form_key, editor_id, markers) VALUES ('{base}', 'MadeUp', '{markers}');
         {keyword_rows}"
    ))
}

#[test]
fn only_a_catalog_base_with_the_force_keyword_and_one_marker_is_built_seating() {
    let built = catalog_with_base(MADE_UP_BASE, ONE_MARKER_JSON, &[FORCE]);
    let without_keyword = catalog_with_base(MADE_UP_BASE, ONE_MARKER_JSON, &[]);
    let with_two_markers = catalog_with_base(MADE_UP_BASE, TWO_MARKERS_JSON, &[FORCE]);

    assert!(seats_the_player(Some(&built), Some(MADE_UP_BASE)));
    assert!(
        !seats_the_player(Some(&built), Some(MADE_UP_OTHER_BASE)),
        "a base the catalog lacks"
    );
    assert!(
        !seats_the_player(Some(&without_keyword), Some(MADE_UP_BASE)),
        "no force keyword"
    );
    assert!(
        !seats_the_player(Some(&with_two_markers), Some(MADE_UP_BASE)),
        "two markers"
    );
    assert!(!seats_the_player(None, Some(MADE_UP_BASE)), "no catalog");
    assert!(!seats_the_player(Some(&built), None), "no base");
}

#[test]
fn the_player_activating_a_catalog_built_base_resolves_to_furniture_and_any_other_activator_does_not()
 {
    let catalog = catalog_with_base(MADE_UP_BASE, ONE_MARKER_JSON, &[FORCE]);
    let resolved = |activator: Option<&str>| {
        resolve(
            MADE_UP_REFERENCE,
            FurnitureUse::of_activator(activator),
            |_| false,
            |_| false,
            |_| seats_the_player(Some(&catalog), Some(MADE_UP_BASE)),
            |_| false,
        )
    };

    assert_eq!(resolved(Some(PLAYER_REF)), Some(Activation::Furniture));
    assert_eq!(resolved(Some(MADE_UP_NON_PLAYER)), None);
    assert_eq!(resolved(None), None);
}

#[test]
fn the_wake_up_pod_rows_seat_the_player_on_the_marker_offset() {
    let seat = seat_on_marker(
        DATA_WAKE_UP_POD,
        &wake_up_pod_placement(),
        &[pod_marker(MADE_UP_HALF_TURN_HEADING_DEGREES)],
    )
    .unwrap();

    assert_eq!(seat.reference, DATA_WAKE_UP_POD);
    assert_close(seat.position, MADE_UP_POD_SEAT);
    assert_eq!(seat.heading_degrees, MADE_UP_HALF_TURN_HEADING_DEGREES);
}

#[test]
fn a_base_without_exactly_one_marker_is_refused_with_its_count() {
    let marker = pod_marker(MADE_UP_HALF_TURN_HEADING_DEGREES);
    for markers in [vec![], vec![marker.clone(), marker]] {
        let seat = seat_on_marker(DATA_WAKE_UP_POD, &wake_up_pod_placement(), &markers);
        assert!(
            matches!(seat, Err(SeatRefusal::MarkerCount(count)) if count == markers.len()),
            "{seat:?}"
        );
    }
}

fn pod_catalog() -> FurnitureCatalog {
    catalog_from(&format!(
        "INSERT INTO furniture (form_key, editor_id, markers) VALUES
             ('{DATA_WAKE_UP_POD_BASE}', 'Pod',
              '[{{\"Offset\":{{\"X\":0,\"Y\":{MADE_UP_POD_MARKER_OFFSET_Y},\"Z\":0}},\"RotationZ\":{MADE_UP_HALF_TURN_HEADING_DEGREES}}}]');
         INSERT INTO form_keywords (form_key, keyword_form_key) VALUES
             ('{DATA_WAKE_UP_POD_BASE}', '{FIXTURE_POD_KEYWORD}');"
    ))
}

#[test]
fn a_database_that_cannot_be_opened_turns_seating_off() {
    let root = tempfile::tempdir().unwrap();
    let missing = root.path().join("missing.db");

    assert!(load_seating_catalog(missing.to_str().unwrap()).is_none());
}

#[test]
fn the_seat_comes_from_the_catalog_markers_and_keywords_of_the_base_and_the_placement() {
    let catalog = pod_catalog();

    let seat = seat_from(
        DATA_WAKE_UP_POD,
        Some(&catalog),
        Some(DATA_WAKE_UP_POD_BASE),
        || Ok(wake_up_pod_placement()),
    )
    .unwrap();

    assert_close(seat.position, MADE_UP_POD_SEAT);
    assert_eq!(seat.keywords, [FIXTURE_POD_KEYWORD]);
}

#[test]
fn a_missing_catalog_base_record_or_placement_refuses_the_seat_each_with_its_cause() {
    let catalog = pod_catalog();
    let placed = || Ok(wake_up_pod_placement());

    assert!(matches!(
        seat_from(DATA_WAKE_UP_POD, None, Some(DATA_WAKE_UP_POD_BASE), placed),
        Err(SeatRefusal::CatalogUnavailable)
    ));
    assert!(matches!(
        seat_from(DATA_WAKE_UP_POD, Some(&catalog), None, placed),
        Err(SeatRefusal::BaseUnknown)
    ));
    assert!(matches!(
        seat_from(
            DATA_WAKE_UP_POD,
            Some(&catalog),
            Some(DATA_PREWAR_POD_BASE),
            placed
        ),
        Err(SeatRefusal::UnknownFurniture(UnknownFurniture(base))) if base == DATA_PREWAR_POD_BASE
    ));
    assert!(matches!(
        seat_from(
            DATA_WAKE_UP_POD,
            Some(&catalog),
            Some(DATA_WAKE_UP_POD_BASE),
            || Err(PlacementPoseError::NotLoaded(DATA_WAKE_UP_POD.to_owned()))
        ),
        Err(SeatRefusal::Placement(PlacementPoseError::NotLoaded(key))) if key == DATA_WAKE_UP_POD
    ));
}

fn never_seated() -> Result<FurnitureSeat, SeatRefusal> {
    panic!("an occupied seat was placed")
}

fn in_phase(reference: &str, phase: FurniturePhase) -> PlayerFurniture {
    PlayerFurniture {
        reference: reference.to_owned(),
        phase,
    }
}

#[test]
fn an_activation_by_the_seated_occupant_requests_the_exit_and_another_furniture_is_refused() {
    let occupied = DATA_WAKE_UP_POD.to_ascii_lowercase();

    assert!(matches!(
        player_activation_of(&occupied, Some(&seated_in(DATA_WAKE_UP_POD)), never_seated),
        FurnitureActivation::RequestExit
    ));
    for phase in [FurniturePhase::Entering, FurniturePhase::Leaving] {
        let occupant = in_phase(DATA_WAKE_UP_POD, phase);
        assert!(matches!(
            player_activation_of(&occupied, Some(&occupant), never_seated),
            FurnitureActivation::NotSeated(not_seated) if not_seated == phase
        ));
    }
    assert!(matches!(
        player_activation_of(DATA_SECOND_POD, Some(&seated_in(DATA_WAKE_UP_POD)), never_seated),
        FurnitureActivation::Refused(SeatRefusal::SeatedElsewhere(reference)) if reference == DATA_WAKE_UP_POD
    ));
}

#[test]
fn an_activation_of_unoccupied_furniture_sits_on_its_seat_or_passes_its_refusal_on() {
    let seat = FurnitureSeat {
        reference: DATA_WAKE_UP_POD.to_owned(),
        position: MADE_UP_POD_SEAT,
        rotation_z: 0.0,
        heading_degrees: MADE_UP_HALF_TURN_HEADING_DEGREES,
        keywords: Vec::new(),
    };

    assert!(matches!(
        player_activation_of(DATA_WAKE_UP_POD, None, || Ok(seat.clone())),
        FurnitureActivation::Sit(sat) if sat == seat
    ));
    assert!(matches!(
        player_activation_of(DATA_WAKE_UP_POD, None, || Err(SeatRefusal::BaseUnknown)),
        FurnitureActivation::Refused(SeatRefusal::BaseUnknown)
    ));
}

/// What reached the player's graph, the occupancy and the furniture's graph, in order.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::rendering) enum Reached {
    Sat { position: [f32; 3] },
    PlayerExit(&'static str),
    FurnitureExit(&'static str),
    AsBefore,
}

/// The wake-up pod placed with one open clip, in a simulation; what the activations reached. With
/// `animated_by` the player is animated, so the sim side of a sit and of an exit runs as the shell
/// does it.
pub(in crate::rendering) struct PodWorld {
    pub(in crate::rendering) sim: SimWorld,
    objects: AnimatedObjects,
    placement: PlacedPose,
    seat: Option<FurnitureSeat>,
    camera: CameraController,
    pub(in crate::rendering) reached: Vec<Reached>,
    animated: bool,
    releases_asked: u32,
    occupant_override: Option<PlayerFurniture>,
}

impl PodWorld {
    pub(in crate::rendering) fn new(placement: PlacedPose) -> Self {
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![placed(
            DATA_WAKE_UP_POD,
            &rig(&[("Open", Cycle::Clamp)]),
            true,
        )]);
        Self {
            sim: SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            ),
            objects,
            placement,
            seat: None,
            camera: CameraController::new(1.0, 1.0),
            reached: Vec::new(),
            animated: false,
            releases_asked: 0,
            occupant_override: None,
        }
    }

    pub(in crate::rendering) fn seating_on(mut self, seat: FurnitureSeat) -> Self {
        self.seat = Some(seat);
        self
    }

    /// The world reports `occupant` whatever the sim holds: the sim never enters `Entering`.
    fn occupied_as(mut self, occupant: PlayerFurniture) -> Self {
        self.occupant_override = Some(occupant);
        self
    }

    /// The player is animated by `animator`, as `seated_player` does in `sim/player_anim.rs`.
    fn animated_by(mut self, animator: ActorAnimator) -> Self {
        self.sim = spawned_at(flat_world(), SPAWN_AT);
        self.sim
            .install_player_animation(Box::new(PlayerAnimation::new(
                Box::new(animator),
                HashMap::new(),
                original_settings(),
            )));
        self.animated = true;
        self
    }

    fn run(&mut self, seconds: f32) {
        for _ in 0..(seconds / FIXED_DT).round() as usize {
            self.sim.tick(FIXED_DT);
        }
    }

    pub(in crate::rendering) fn settled_after_the_clip(&mut self) -> Vec<Settled> {
        for _ in 0..TICKS_TO_SETTLE {
            self.objects.tick(TICK_SECONDS);
        }
        self.objects.take_settled()
    }
}

impl FurnitureWorld for PodWorld {
    fn occupant(&self) -> Option<PlayerFurniture> {
        self.occupant_override
            .clone()
            .or_else(|| self.sim.player_furniture())
    }

    fn camera(&mut self) -> &mut CameraController {
        &mut self.camera
    }

    fn seat_of(&mut self, reference: &str) -> Result<FurnitureSeat, SeatRefusal> {
        self.seat.clone().map_or_else(
            || {
                seat_on_marker(
                    reference,
                    &self.placement,
                    &[pod_marker(MADE_UP_HALF_TURN_HEADING_DEGREES)],
                )
            },
            Ok,
        )
    }

    fn sit(&mut self, seat: &FurnitureSeat) {
        self.reached.push(Reached::Sat {
            position: seat.position,
        });
        self.sim.apply(SimCommand::SitInFurniture {
            reference: seat.reference.clone(),
        });
        if self.animated {
            self.sim.begin_furniture_animation(&seat.keywords);
        }
    }

    fn start_player_exit(&mut self, event: &'static str) {
        self.reached.push(Reached::PlayerExit(event));
        if self.animated {
            self.sim.send_furniture_event(event);
        }
        self.sim.apply(SimCommand::BeginFurnitureExit);
    }

    fn request_furniture_exit(&mut self, _reference: &str, event: &'static str) {
        self.reached.push(Reached::FurnitureExit(event));
    }

    fn release_stalled_exit(&mut self) {
        self.releases_asked += 1;
        self.sim.release_stalled_furniture_exit();
    }

    fn activate_as_before(&mut self, reference: &str) {
        self.reached.push(Reached::AsBefore);
        self.objects
            .toggle(refr_entity_id(reference), Some(PLAYER_REF.to_owned()))
            .unwrap();
    }
}
/// What each activation of the pod reached, and the occupancy after it.
struct PodActivations {
    after_first: Option<PlayerFurniture>,
    reached_by_first: Vec<Reached>,
    after_occupants: Option<PlayerFurniture>,
    reached_by_occupants: Vec<Reached>,
    after_one_while_leaving: Option<PlayerFurniture>,
    reached_by_one_while_leaving: Vec<Reached>,
    log_of_one_while_leaving: Vec<String>,
}

/// The first activation finds the pod empty and the second is its occupant's. The one while
/// leaving is no sequence to reproduce: it pins what the code guarantees for such an activation.
fn first_activation_then_the_occupants_then_one_while_leaving(
    world: &mut PodWorld,
) -> PodActivations {
    player_activates_furniture(world, DATA_WAKE_UP_POD);
    let after_first = world.sim.player_furniture();
    let reached_by_first = std::mem::take(&mut world.reached);
    player_activates_furniture(world, DATA_WAKE_UP_POD);
    let after_occupants = world.sim.player_furniture();
    let reached_by_occupants = std::mem::take(&mut world.reached);
    let log_of_one_while_leaving = log_of("debug", || {
        player_activates_furniture(world, DATA_WAKE_UP_POD);
    });
    PodActivations {
        after_first,
        reached_by_first,
        after_occupants,
        reached_by_occupants,
        after_one_while_leaving: world.sim.player_furniture(),
        reached_by_one_while_leaving: std::mem::take(&mut world.reached),
        log_of_one_while_leaving,
    }
}

#[test]
fn the_first_activation_of_the_empty_pod_seats_the_player_on_the_marker_and_sends_the_pod_nothing()
{
    let mut world = PodWorld::new(wake_up_pod_placement());

    let activations = first_activation_then_the_occupants_then_one_while_leaving(&mut world);

    assert_eq!(activations.after_first, Some(seated_in(DATA_WAKE_UP_POD)));
    let [Reached::Sat { position }] = activations.reached_by_first[..] else {
        panic!("{:?}", activations.reached_by_first);
    };
    assert_close(position, MADE_UP_POD_SEAT);
}

#[test]
fn the_occupants_activation_sends_stand_start_to_the_player_first_then_to_the_pod_and_starts_the_leave()
 {
    let mut world = PodWorld::new(wake_up_pod_placement());

    let activations = first_activation_then_the_occupants_then_one_while_leaving(&mut world);

    assert_eq!(
        activations.reached_by_occupants,
        [
            Reached::PlayerExit(GRAPH_EXIT_REQUEST_EVENT),
            Reached::FurnitureExit(GRAPH_EXIT_REQUEST_EVENT),
        ]
    );
    assert_eq!(
        activations.after_occupants,
        Some(in_phase(DATA_WAKE_UP_POD, FurniturePhase::Leaving))
    );
    assert_eq!(
        world.settled_after_the_clip(),
        [],
        "no activation clip played"
    );
}

#[test]
fn an_activation_while_the_player_leaves_sends_nothing_to_either_graph() {
    let mut world = PodWorld::new(wake_up_pod_placement());

    let activations = first_activation_then_the_occupants_then_one_while_leaving(&mut world);

    assert_eq!(activations.reached_by_one_while_leaving, []);
    assert_eq!(
        activations.after_one_while_leaving,
        activations.after_occupants
    );
    assert!(
        activations.log_of_one_while_leaving.iter().any(|line| {
            line.contains(&format!(
            "furniture: {DATA_WAKE_UP_POD} activated by its occupant while Leaving: nothing is sent"
        ))
        }),
        "{:?}",
        activations.log_of_one_while_leaving
    );
}

const SYNTHETIC_ROTATION_DEGREES: f32 = 22.5;
const SYNTHETIC_MARKER_HEADING_DEGREES: f32 = 112.5;
const SYNTHETIC_SEAT_COMPASS: f32 = 135.0;
const BEFORE_THE_SIT_YAW: f32 = 1.0;
const BEFORE_THE_SIT_PITCH: f32 = -0.3;

fn synthetic_seat() -> FurnitureSeat {
    FurnitureSeat {
        reference: DATA_WAKE_UP_POD.to_owned(),
        position: MADE_UP_POD_SEAT,
        rotation_z: SYNTHETIC_ROTATION_DEGREES.to_radians(),
        heading_degrees: SYNTHETIC_MARKER_HEADING_DEGREES,
        keywords: Vec::new(),
    }
}

fn pod_world_looking_elsewhere() -> PodWorld {
    let mut world = PodWorld::new(wake_up_pod_placement()).seating_on(synthetic_seat());
    world
        .camera
        .set_look(BEFORE_THE_SIT_YAW, BEFORE_THE_SIT_PITCH);
    world
}

#[test]
fn the_sit_turns_the_view_to_the_reference_rotation_plus_the_marker_heading() {
    let mut world = pod_world_looking_elsewhere();

    player_activates_furniture(&mut world, DATA_WAKE_UP_POD);

    assert_eq!(
        compass_heading_degrees(world.camera.yaw()),
        SYNTHETIC_SEAT_COMPASS
    );
}

#[test]
fn the_sit_leaves_the_view_pitch_as_it_was() {
    let mut world = pod_world_looking_elsewhere();

    player_activates_furniture(&mut world, DATA_WAKE_UP_POD);

    assert_eq!(world.camera.pitch(), BEFORE_THE_SIT_PITCH);
}

#[test]
fn the_view_keeps_the_seat_heading_through_the_exit_request() {
    let mut world = pod_world_looking_elsewhere();

    player_activates_furniture(&mut world, DATA_WAKE_UP_POD);
    player_activates_furniture(&mut world, DATA_WAKE_UP_POD);

    assert_eq!(
        compass_heading_degrees(world.camera.yaw()),
        SYNTHETIC_SEAT_COMPASS
    );
}

mod real_install {
    use super::*;
    use crate::assets::db::test_support::installed_database;

    #[test]
    #[ignore = "reads the converted install named by OPENFO4_INSTALL_DIR"]
    fn real_install_the_wake_up_pod_rows_seat_the_player_at_the_data_marker_position() {
        let db = installed_database();
        let catalog = load_furniture_catalog(&db).unwrap();
        let placement = db.placed_pose(DATA_WAKE_UP_POD).unwrap().unwrap();
        assert_eq!(placement.rotation, [0.0; 3], "the pod is placed unrotated");
        let definition = catalog.get(DATA_WAKE_UP_POD_BASE).unwrap();
        let [marker] = definition.markers.as_slice() else {
            panic!("{:?}", definition.markers);
        };
        let [x, y, z] = placement.position;
        let expected = [
            x + marker.offset.x,
            y + marker.offset.y,
            z + marker.offset.z,
        ];

        let seat = seat_from(
            DATA_WAKE_UP_POD,
            Some(&catalog),
            Some(DATA_WAKE_UP_POD_BASE),
            || Ok(placement),
        )
        .unwrap();

        assert_close(seat.position, expected);
    }

    #[test]
    #[ignore = "reads the converted install named by OPENFO4_INSTALL_DIR"]
    fn real_install_the_seating_rule_does_not_refuse_the_second_pod() {
        let db = installed_database();
        let catalog = load_furniture_catalog(&db).unwrap();
        let placement = db.placed_pose(DATA_SECOND_POD).unwrap().unwrap();
        let rotation = placement.rotation;
        assert!(
            rotation[0] == 0.0 && rotation[1] == 0.0 && rotation[2] != 0.0,
            "the second pod is rotated about Z only: {rotation:?}"
        );

        let seat = seat_from(
            DATA_SECOND_POD,
            Some(&catalog),
            Some(DATA_WAKE_UP_POD_BASE),
            || Ok(placement),
        );

        assert!(seat.is_ok(), "{seat:?}");
    }
}

const ANIMATION_LAYER_EXIT_EVENT: &str = crate::anim::actor::EXIT_REQUEST_EVENT;

#[test]
fn the_old_and_the_new_path_of_the_exit_event_constant_name_the_same_value_and_both_compile() {
    assert_eq!(EXIT_REQUEST_EVENT, ANIMATION_LAYER_EXIT_EVENT);
}

struct EntryRefusingWorld {
    inner: PodWorld,
    refusal: Option<EntryRefusal>,
}

impl FurnitureWorld for EntryRefusingWorld {
    fn occupant(&self) -> Option<PlayerFurniture> {
        self.inner.occupant()
    }

    fn camera(&mut self) -> &mut CameraController {
        self.inner.camera()
    }

    fn seat_of(&mut self, _reference: &str) -> Result<FurnitureSeat, SeatRefusal> {
        Err(SeatRefusal::Entry(
            self.refusal.take().expect("the seat was asked for once"),
        ))
    }

    fn sit(&mut self, _seat: &FurnitureSeat) {
        panic!("an entry that is refused seated the player");
    }

    fn start_player_exit(&mut self, event: &'static str) {
        self.inner.start_player_exit(event);
    }

    fn request_furniture_exit(&mut self, reference: &str, event: &'static str) {
        self.inner.request_furniture_exit(reference, event);
    }

    fn activate_as_before(&mut self, reference: &str) {
        self.inner.activate_as_before(reference);
    }

    fn release_stalled_exit(&mut self) {
        self.inner.release_stalled_exit();
    }
}

#[test]
fn an_entry_refusal_reaches_the_existing_refusal_warn_by_its_text_and_adds_no_line() {
    let refusal = entry_of(
        &machine_with_a_neither_flag_wildcard(),
        "someExitEvent",
        &skeleton(),
        &mut TestBehaviors::default(),
    )
    .expect_err("the machine was admitted");
    let text = refusal.to_string();
    assert_ne!(text, "", "the refusal has no text");
    let mut world = EntryRefusingWorld {
        inner: PodWorld::new(placed_with_z_rotation(0.0)),
        refusal: Some(refusal),
    };

    let lines = log_of("debug", || {
        player_activates_furniture(&mut world, DATA_WAKE_UP_POD);
    });

    let furniture_lines: Vec<&String> = lines
        .iter()
        .filter(|line| line.contains("furniture:"))
        .collect();
    assert_eq!(furniture_lines.len(), 1, "{lines:?}");
    assert!(
        furniture_lines[0].contains("WARN"),
        "{}",
        furniture_lines[0]
    );
    assert!(
        furniture_lines[0].contains(&format!(
            "furniture: {DATA_WAKE_UP_POD} does not seat the player, "
        )) && furniture_lines[0].contains(&text)
            && furniture_lines[0].ends_with("; activated as before"),
        "{}",
        furniture_lines[0]
    );
}
const MADE_UP_REFERENCE: &str = "0A5001:Test.esm";
const MADE_UP_BASE: &str = "0A5101:Test.esm";
const MADE_UP_POSITION: [f32; 3] = [100.0, 200.0, 50.0];
const MADE_UP_HEADING_DEGREES: f32 = 30.0;
const QUARTER_TURN: f32 = std::f32::consts::FRAC_PI_2;
const HALF_TURN: f32 = std::f32::consts::PI;

fn made_up_marker(x: f32, y: f32, z: f32) -> FurnitureMarker {
    FurnitureMarker {
        offset: MarkerOffset { x, y, z },
        heading_degrees: MADE_UP_HEADING_DEGREES,
        keyword: None,
    }
}

fn placed_with_z_rotation(rotation_z: f32) -> PlacedPose {
    PlacedPose {
        position: MADE_UP_POSITION,
        rotation: [0.0, 0.0, rotation_z],
    }
}

fn seat_position(rotation_z: f32, offset: (f32, f32, f32)) -> [f32; 3] {
    let (x, y, z) = offset;
    seat_on_marker(
        MADE_UP_REFERENCE,
        &placed_with_z_rotation(rotation_z),
        &[made_up_marker(x, y, z)],
    )
    .unwrap()
    .position
}

fn made_up_seat() -> FurnitureSeat {
    FurnitureSeat {
        reference: MADE_UP_REFERENCE.to_owned(),
        position: [120.0, 190.0, 50.0],
        rotation_z: QUARTER_TURN,
        heading_degrees: MADE_UP_HEADING_DEGREES,
        keywords: Vec::new(),
    }
}

#[test]
fn a_reference_rotated_about_z_by_a_quarter_turn_seats_at_the_hand_derived_point() {
    let seat = seat_position(QUARTER_TURN, (10.0, 20.0, 0.0));

    assert_close(seat, [120.0, 190.0, 50.0]);
}

#[test]
fn an_unrotated_reference_seats_where_it_did() {
    let seat = seat_position(0.0, (10.0, 20.0, 0.0));

    assert_close(seat, [110.0, 220.0, 50.0]);
}

#[test]
fn a_half_turn_mirrors_the_horizontal_offset() {
    let seat = seat_position(HALF_TURN, (10.0, 20.0, 0.0));

    assert_close(seat, [90.0, 180.0, 50.0]);
}

#[test]
fn the_vertical_offset_is_unchanged_by_the_turn() {
    let seat = seat_position(QUARTER_TURN, (10.0, 20.0, 7.0));

    assert_close(seat, [120.0, 190.0, 57.0]);
}

#[test]
fn the_seat_keeps_the_reference_rotation_for_the_facing() {
    let seat = seat_on_marker(
        MADE_UP_REFERENCE,
        &placed_with_z_rotation(QUARTER_TURN),
        &[made_up_marker(10.0, 20.0, 0.0)],
    )
    .unwrap();

    assert_eq!(seat.rotation_z, QUARTER_TURN);
}

#[test]
fn a_marker_heading_that_is_no_half_turn_seats_and_the_view_turns_to_rotation_plus_heading() {
    let seat = seat_on_marker(
        MADE_UP_REFERENCE,
        &placed_with_z_rotation(QUARTER_TURN),
        &[made_up_marker(10.0, 20.0, 0.0)],
    )
    .unwrap();
    let mut world = PodWorld::new(placed_with_z_rotation(QUARTER_TURN)).seating_on(seat.clone());
    world
        .camera
        .set_look(BEFORE_THE_SIT_YAW, BEFORE_THE_SIT_PITCH);

    player_activates_furniture(&mut world, MADE_UP_REFERENCE);

    assert_eq!(seat.heading_degrees, MADE_UP_HEADING_DEGREES);
    let turned_to = compass_heading_degrees(world.camera.yaw());
    assert!(
        (turned_to - (90.0 + MADE_UP_HEADING_DEGREES)).abs() < 1e-3,
        "{turned_to}"
    );
}

#[test]
fn a_non_finite_marker_heading_is_refused() {
    for heading in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let marker = FurnitureMarker {
            heading_degrees: heading,
            ..made_up_marker(10.0, 20.0, 0.0)
        };

        let seat = seat_on_marker(MADE_UP_REFERENCE, &placed_with_z_rotation(0.0), &[marker]);

        assert!(
            matches!(seat, Err(SeatRefusal::MarkerHeadingNotFinite(_))),
            "{heading}: {seat:?}"
        );
    }
}

#[test]
fn the_sit_log_names_the_facing_as_provisional() {
    let mut world = PodWorld::new(placed_with_z_rotation(0.0)).seating_on(made_up_seat());

    let lines = log_of("info", || {
        player_activates_furniture(&mut world, MADE_UP_REFERENCE);
    });

    let sit_lines: Vec<&String> = lines
        .iter()
        .filter(|line| line.contains("the player sits in"))
        .collect();
    assert_eq!(sit_lines.len(), 1, "{lines:?}");
    assert!(sit_lines[0].contains("provisional"), "{}", sit_lines[0]);
    assert!(sit_lines[0].contains(MADE_UP_REFERENCE), "{}", sit_lines[0]);
}

#[test]
fn a_made_up_half_turn_marker_heading_seats_unchanged_on_an_unrotated_reference() {
    let marker = FurnitureMarker {
        heading_degrees: MADE_UP_HALF_TURN_HEADING_DEGREES,
        ..made_up_marker(10.0, 20.0, 0.0)
    };

    let seat = seat_on_marker(MADE_UP_REFERENCE, &placed_with_z_rotation(0.0), &[marker]).unwrap();

    assert_close(seat.position, [110.0, 220.0, 50.0]);
    assert_eq!(seat.heading_degrees, MADE_UP_HALF_TURN_HEADING_DEGREES);
}

#[test]
fn a_reference_rotated_about_x_or_y_is_still_refused() {
    for rotation in [[0.1, 0.0, 0.0], [0.0, -0.1, 0.0], [0.1, 0.0, QUARTER_TURN]] {
        let placement = PlacedPose {
            position: MADE_UP_POSITION,
            rotation,
        };

        let seat = seat_on_marker(
            MADE_UP_REFERENCE,
            &placement,
            &[made_up_marker(10.0, 20.0, 0.0)],
        );

        let Err(SeatRefusal::Rotated(refused)) = seat else {
            panic!("{rotation:?}: {seat:?}");
        };
        assert_eq!(refused, rotation);
    }
}

fn near_half_turn_placement() -> PlacedPose {
    PlacedPose {
        position: MADE_UP_POD_POSITION,
        rotation: [0.0, 0.0, MADE_UP_NEAR_HALF_TURN_ROTATION_Z],
    }
}

fn hand_derived_seat_of_the_near_half_turn_placement() -> [f32; 3] {
    let (sin, cos) = MADE_UP_NEAR_HALF_TURN_ROTATION_Z.sin_cos();
    let [x, y, z] = MADE_UP_POD_POSITION;
    [
        x + MADE_UP_POD_MARKER_OFFSET_Y * sin,
        y + MADE_UP_POD_MARKER_OFFSET_Y * cos,
        z,
    ]
}

#[test]
fn a_reference_rotated_about_z_only_by_a_near_half_turn_seats_at_the_hand_derived_point() {
    let seat = seat_on_marker(
        MADE_UP_REFERENCE,
        &near_half_turn_placement(),
        &[pod_marker(MADE_UP_HALF_TURN_HEADING_DEGREES)],
    )
    .expect("a reference rotated about Z only seats");

    assert_close(
        seat.position,
        hand_derived_seat_of_the_near_half_turn_placement(),
    );
    assert_eq!(seat.rotation_z, MADE_UP_NEAR_HALF_TURN_ROTATION_Z);
    assert_eq!(seat.heading_degrees, MADE_UP_HALF_TURN_HEADING_DEGREES);
}

fn catalog_with_one_marker(base: &str) -> FurnitureCatalog {
    catalog_from(&format!(
        "INSERT INTO furniture (form_key, editor_id, markers) VALUES
             ('{base}', 'MadeUp',
              '[{{\"Offset\":{{\"X\":0,\"Y\":{MADE_UP_POD_MARKER_OFFSET_Y},\"Z\":0}},\"RotationZ\":{MADE_UP_HALF_TURN_HEADING_DEGREES}}}]');"
    ))
}

#[test]
fn a_reference_rotated_about_z_only_passes_the_catalog_path_of_the_seat_too() {
    let catalog = catalog_with_one_marker(MADE_UP_BASE);

    let seat = seat_from(
        MADE_UP_REFERENCE,
        Some(&catalog),
        Some(MADE_UP_BASE),
        || Ok(near_half_turn_placement()),
    )
    .expect("the catalog path seats it as the rule does");

    assert_close(
        seat.position,
        hand_derived_seat_of_the_near_half_turn_placement(),
    );
}

fn x_rotated_pod_placement() -> PlacedPose {
    PlacedPose {
        position: MADE_UP_POD_POSITION,
        rotation: [0.1, 0.0, 0.0],
    }
}

#[test]
fn a_refused_seat_leaves_the_view_where_it_was() {
    let mut world = PodWorld::new(x_rotated_pod_placement());
    world
        .camera
        .set_look(BEFORE_THE_SIT_YAW, BEFORE_THE_SIT_PITCH);

    warnings_of(|| player_activates_furniture(&mut world, DATA_WAKE_UP_POD));

    assert_eq!(world.camera.yaw(), BEFORE_THE_SIT_YAW);
    assert_eq!(world.camera.pitch(), BEFORE_THE_SIT_PITCH);
}

#[test]
fn a_refused_seat_logs_one_line_naming_it_and_activates_as_before() {
    let mut world = PodWorld::new(x_rotated_pod_placement());

    let warnings = warnings_of(|| player_activates_furniture(&mut world, DATA_WAKE_UP_POD));
    let seated = world.sim.player_furniture();

    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains(&format!(
            "furniture: {DATA_WAKE_UP_POD} does not seat the player, it is rotated by"
        )) && warnings[0].contains("vertical axis")
            && warnings[0].ends_with("; activated as before"),
        "{warnings:?}"
    );
    assert_eq!(seated, None);
    assert_eq!(world.reached, [Reached::AsBefore]);
    assert_eq!(
        world.settled_after_the_clip(),
        [Settled {
            key: DATA_WAKE_UP_POD.to_owned(),
            state: DoorState::Open,
            cause: Some(PLAYER_REF.to_owned()),
        }]
    );
}

const MADE_UP_OTHER_BASE: &str = "0A5102:Test.esm";
const MADE_UP_NON_PLAYER: &str = "0A5201:Test.esm";

fn catalog_holding(base: &str) -> FurnitureCatalog {
    catalog_with_base(base, ONE_MARKER_JSON, &[FORCE])
}

#[test]
fn why_nobody_is_seated_names_a_non_player_activator_of_a_catalog_base() {
    let catalog = catalog_holding(MADE_UP_BASE);

    let reason = why_nobody_is_seated(Some(&catalog), Some(MADE_UP_BASE), Some(MADE_UP_NON_PLAYER));

    assert!(
        matches!(reason, Some(NotSeated::ActivatorIsNotThePlayer)),
        "{reason:?}"
    );
}

#[test]
fn why_nobody_is_seated_is_none_for_a_base_outside_the_catalog() {
    let catalog = catalog_holding(MADE_UP_BASE);

    let reason = why_nobody_is_seated(
        Some(&catalog),
        Some(MADE_UP_OTHER_BASE),
        Some(MADE_UP_NON_PLAYER),
    );

    assert!(reason.is_none(), "{reason:?}");
}

#[test]
fn why_nobody_is_seated_is_none_for_a_player_activator_so_the_refusal_warn_is_not_doubled() {
    let catalog = catalog_holding(MADE_UP_BASE);

    let reason = why_nobody_is_seated(Some(&catalog), Some(MADE_UP_BASE), Some(PLAYER_REF));

    assert!(reason.is_none(), "{reason:?}");
}

#[test]
fn logging_a_furniture_that_seats_nobody_writes_one_info_line_naming_reference_base_and_reason() {
    let lines = log_of("info", || {
        log_not_seated(
            MADE_UP_REFERENCE,
            MADE_UP_BASE,
            &NotSeated::ActivatorIsNotThePlayer,
        );
    });

    let own: Vec<&String> = lines
        .iter()
        .filter(|line| line.contains("seats nobody"))
        .collect();
    assert_eq!(own.len(), 1, "{lines:?}");
    assert!(own[0].contains("INFO"), "{}", own[0]);
    assert!(
        own[0].contains(&format!(
            "activate {MADE_UP_REFERENCE}: furniture {MADE_UP_BASE} seats nobody:"
        )),
        "{}",
        own[0]
    );
}

#[test]
fn why_nobody_is_seated_names_an_absent_activator_as_not_the_player() {
    let catalog = catalog_holding(MADE_UP_BASE);

    let reason = why_nobody_is_seated(Some(&catalog), Some(MADE_UP_BASE), None);

    assert!(
        matches!(reason, Some(NotSeated::ActivatorIsNotThePlayer)),
        "{reason:?}"
    );
}

#[test]
fn why_nobody_is_seated_names_the_clause_a_catalog_base_the_player_pressed_lacks() {
    let without_keyword = catalog_with_base(MADE_UP_BASE, ONE_MARKER_JSON, &[]);
    let with_two_markers = catalog_with_base(MADE_UP_BASE, TWO_MARKERS_JSON, &[FORCE]);

    let keyword =
        why_nobody_is_seated(Some(&without_keyword), Some(MADE_UP_BASE), Some(PLAYER_REF));
    let markers = why_nobody_is_seated(
        Some(&with_two_markers),
        Some(MADE_UP_BASE),
        Some(PLAYER_REF),
    );

    assert!(
        matches!(keyword, Some(NotSeated::NotBuilt(NotBuilt::NoForceKeyword))),
        "{keyword:?}"
    );
    assert!(
        matches!(markers, Some(NotSeated::NotBuilt(NotBuilt::MarkerCount(2)))),
        "{markers:?}"
    );
}

#[test]
fn why_nobody_is_seated_names_an_unknown_base_for_the_player_and_stays_silent_for_a_script() {
    let catalog = catalog_holding(MADE_UP_BASE);

    for catalog in [Some(&catalog), None] {
        let player = why_nobody_is_seated(catalog, None, Some(PLAYER_REF));
        let script = why_nobody_is_seated(catalog, None, Some(MADE_UP_NON_PLAYER));

        assert!(matches!(player, Some(NotSeated::BaseUnknown)), "{player:?}");
        assert!(script.is_none(), "{script:?}");
    }
}

#[test]
fn why_nobody_is_seated_has_no_reason_for_a_player_press_the_catalog_cannot_judge() {
    let catalog = catalog_holding(MADE_UP_BASE);

    let without_catalog = why_nobody_is_seated(None, Some(MADE_UP_BASE), Some(PLAYER_REF));
    let outside_it =
        why_nobody_is_seated(Some(&catalog), Some(MADE_UP_OTHER_BASE), Some(PLAYER_REF));

    assert!(without_catalog.is_none(), "{without_catalog:?}");
    assert!(outside_it.is_none(), "{outside_it:?}");
}

fn lines_of_a_press_without_default_action(
    catalog: Option<&FurnitureCatalog>,
    base: Option<&str>,
    activator: Option<&str>,
) -> Vec<String> {
    log_of("debug", || {
        log_press_without_default_action(MADE_UP_REFERENCE, catalog, base, activator);
    })
}

#[test]
fn a_press_on_a_reference_with_no_known_base_writes_one_debug_line_naming_it_and_no_info_line_whoever_activates()
 {
    let catalog = catalog_holding(MADE_UP_BASE);

    for catalog in [Some(&catalog), None] {
        for activator in [PLAYER_REF, MADE_UP_NON_PLAYER] {
            let lines = lines_of_a_press_without_default_action(catalog, None, Some(activator));

            assert_eq!(lines.len(), 1, "{activator}: {lines:?}");
            assert!(lines[0].contains("DEBUG"), "{activator}: {}", lines[0]);
            assert!(
                lines[0].contains(MADE_UP_REFERENCE),
                "{activator}: {}",
                lines[0]
            );
            assert!(!lines[0].contains("INFO"), "{activator}: {}", lines[0]);
        }
    }
}

#[test]
fn a_player_press_on_a_catalog_base_that_is_not_built_writes_one_info_line_naming_the_missing_clause()
 {
    let without_keyword = catalog_with_base(MADE_UP_BASE, ONE_MARKER_JSON, &[]);
    let with_two_markers = catalog_with_base(MADE_UP_BASE, TWO_MARKERS_JSON, &[FORCE]);
    let prefix = format!("activate {MADE_UP_REFERENCE}: furniture {MADE_UP_BASE} seats nobody: ");
    let mut reasons = Vec::new();

    for (catalog, clause) in [
        (&without_keyword, "FurnitureForce1stPerson"),
        (&with_two_markers, "2"),
    ] {
        let lines = lines_of_a_press_without_default_action(
            Some(catalog),
            Some(MADE_UP_BASE),
            Some(PLAYER_REF),
        );

        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("INFO"), "{}", lines[0]);
        let (_, reason) = lines[0]
            .split_once(&prefix)
            .unwrap_or_else(|| panic!("no `{prefix}` in {}", lines[0]));
        assert!(reason.contains(clause), "{clause}: {reason}");
        reasons.push(reason.to_owned());
    }
    assert_ne!(reasons[0], reasons[1]);
}

#[test]
fn a_player_press_no_furniture_rule_explains_writes_one_minimal_debug_line_naming_the_reference() {
    let catalog = catalog_holding(MADE_UP_BASE);
    let cases = [
        (
            "a base the catalog lacks",
            Some(&catalog),
            Some(MADE_UP_OTHER_BASE),
        ),
        ("no catalog", None, Some(MADE_UP_BASE)),
        (
            "a built base that resolved to nothing all the same",
            Some(&catalog),
            Some(MADE_UP_BASE),
        ),
    ];

    for (what, catalog, base) in cases {
        let lines = lines_of_a_press_without_default_action(catalog, base, Some(PLAYER_REF));

        assert_eq!(lines.len(), 1, "{what}: {lines:?}");
        assert!(lines[0].contains("DEBUG"), "{what}: {}", lines[0]);
        assert!(lines[0].contains(MADE_UP_REFERENCE), "{what}: {}", lines[0]);
        assert!(!lines[0].contains("seats nobody"), "{what}: {}", lines[0]);
    }
}

#[test]
fn a_script_activation_keeps_its_seats_nobody_line_for_a_catalog_base_and_writes_nothing_elsewhere()
{
    let catalog = catalog_holding(MADE_UP_BASE);

    let of_a_catalog_base = lines_of_a_press_without_default_action(
        Some(&catalog),
        Some(MADE_UP_BASE),
        Some(MADE_UP_NON_PLAYER),
    );
    let outside_the_catalog = lines_of_a_press_without_default_action(
        Some(&catalog),
        Some(MADE_UP_OTHER_BASE),
        Some(MADE_UP_NON_PLAYER),
    );

    assert_eq!(of_a_catalog_base.len(), 1, "{of_a_catalog_base:?}");
    assert!(
        of_a_catalog_base[0].contains("INFO"),
        "{}",
        of_a_catalog_base[0]
    );
    assert!(
        of_a_catalog_base[0].ends_with(&format!(
            "activate {MADE_UP_REFERENCE}: furniture {MADE_UP_BASE} seats nobody: the activator is not the player"
        )),
        "{}",
        of_a_catalog_base[0]
    );
    assert_eq!(outside_the_catalog, Vec::<String>::new());
}

const SECONDS_FOR_THE_EXIT: f32 = 5.0;

fn pod_world_with_an_animated_player() -> PodWorld {
    PodWorld::new(wake_up_pod_placement()).animated_by(seat_test_animator())
}

#[test]
fn a_press_made_while_the_entry_waits_is_kept_and_the_player_leaves() {
    let mut world = pod_world_with_an_animated_player();
    player_activates_furniture(&mut world, DATA_WAKE_UP_POD);

    player_activates_furniture(&mut world, DATA_WAKE_UP_POD);
    world.run(SECONDS_FOR_THE_EXIT);

    assert_eq!(world.sim.player_furniture(), None);
}

#[test]
fn a_script_activate_made_while_the_entry_waits_takes_the_same_path_and_the_player_leaves() {
    let mut world = pod_world_with_an_animated_player();
    player_activates_furniture(&mut world, DATA_WAKE_UP_POD);
    let reached = resolve(
        DATA_WAKE_UP_POD,
        FurnitureUse::of_activator(Some(PLAYER_REF)),
        |_| false,
        |_| false,
        |_| true,
        |_| false,
    );
    assert!(matches!(reached, Some(Activation::Furniture)));

    player_activates_furniture(&mut world, DATA_WAKE_UP_POD);
    world.run(SECONDS_FOR_THE_EXIT);

    assert_eq!(world.sim.player_furniture(), None);
}

#[test]
fn without_a_second_activation_the_seated_player_stays_seated() {
    let mut world = pod_world_with_an_animated_player();
    player_activates_furniture(&mut world, DATA_WAKE_UP_POD);

    world.run(SECONDS_FOR_THE_EXIT);

    assert_eq!(
        world.sim.player_furniture(),
        Some(seated_in(DATA_WAKE_UP_POD))
    );
}

#[test]
fn an_activation_while_leaving_asks_the_world_to_release_a_stalled_exit() {
    let mut world = PodWorld::new(wake_up_pod_placement());
    world.sim.apply(SimCommand::SitInFurniture {
        reference: DATA_WAKE_UP_POD.to_owned(),
    });
    world.sim.apply(SimCommand::BeginFurnitureExit);

    player_activates_furniture(&mut world, DATA_WAKE_UP_POD);

    assert_eq!(world.releases_asked, 1);
}

#[test]
fn an_activation_while_entering_sends_nothing_and_asks_for_no_release() {
    let entering = in_phase(DATA_WAKE_UP_POD, FurniturePhase::Entering);
    let mut world = PodWorld::new(wake_up_pod_placement()).occupied_as(entering.clone());

    player_activates_furniture(&mut world, DATA_WAKE_UP_POD);

    assert_eq!(world.releases_asked, 0);
    assert_eq!(world.reached, []);
    assert_eq!(world.occupant(), Some(entering));
}
#[test]
fn the_first_exit_activation_asks_for_no_release_and_leaves_a_never_ending_exit_unfreed() {
    let mut world =
        PodWorld::new(wake_up_pod_placement()).animated_by(looping_exit_test_animator());
    player_activates_furniture(&mut world, DATA_WAKE_UP_POD);
    player_activates_furniture(&mut world, DATA_WAKE_UP_POD);

    world.run(SECONDS_FOR_THE_EXIT);

    assert_eq!(world.releases_asked, 0);
    assert_eq!(
        world.sim.player_furniture(),
        Some(in_phase(DATA_WAKE_UP_POD, FurniturePhase::Leaving))
    );
}

fn the_event_the_leave_sends() -> &'static str {
    let mut world = PodWorld::new(placed_with_z_rotation(0.0)).seating_on(made_up_seat());
    player_activates_furniture(&mut world, MADE_UP_REFERENCE);
    world.reached.clear();
    player_activates_furniture(&mut world, MADE_UP_REFERENCE);
    world
        .reached
        .iter()
        .find_map(|reached| match reached {
            Reached::PlayerExit(event) => Some(*event),
            _ => None,
        })
        .expect("the second activation by the occupant sends the player's exit")
}

#[test]
fn the_exit_event_the_rule_checks_is_the_event_the_leave_sends() {
    let sent = the_event_the_leave_sends();
    let graph = looping_graph_exiting_on(sent);

    let entry = entry_of(&graph, sent, &skeleton(), &mut TestBehaviors::default());

    assert!(entry.is_ok(), "{:?}", entry.err());
}

#[test]
fn a_graph_that_declares_another_exit_than_the_leave_sends_is_refused() {
    let sent = the_event_the_leave_sends();
    let graph = looping_graph_exiting_on("someOtherExitEvent");

    let entry = entry_of(&graph, sent, &skeleton(), &mut TestBehaviors::default());

    assert!(
        matches!(entry.err(), Some(EntryRefusal::EntryNeverEnds { .. })),
        "the rule admitted a graph that does not take the event the leave sends"
    );
}

#[test]
fn the_exit_event_the_leave_sends_is_the_name_the_rule_ran_with_by_either_path() {
    let sent = the_event_the_leave_sends();
    let graph = looping_graph_exiting_on(ANIMATION_LAYER_EXIT_EVENT);

    let entry = entry_of(
        &graph,
        ANIMATION_LAYER_EXIT_EVENT,
        &skeleton(),
        &mut TestBehaviors::default(),
    );

    assert_ne!(sent, "");
    assert_ne!(ANIMATION_LAYER_EXIT_EVENT, "");
    assert_eq!(sent, ANIMATION_LAYER_EXIT_EVENT);
    assert!(entry.is_ok(), "{:?}", entry.err());
    assert_eq!(EXIT_REQUEST_EVENT, ANIMATION_LAYER_EXIT_EVENT);
}

/// The seat as `ActivatedFurniture::seat_of` gives it (`script_link/state_hooks.rs:274-283`): the seat
/// of the reference, then the sim's pre-move check on its keywords, whose refusal rides on `?`.
struct SimCheckedWorld {
    inner: PodWorld,
}

impl FurnitureWorld for SimCheckedWorld {
    fn occupant(&self) -> Option<PlayerFurniture> {
        self.inner.occupant()
    }

    fn camera(&mut self) -> &mut CameraController {
        self.inner.camera()
    }

    fn seat_of(&mut self, reference: &str) -> Result<FurnitureSeat, SeatRefusal> {
        let seat = self.inner.seat_of(reference)?;
        self.inner.sim.furniture_entry(&seat.keywords)?;
        Ok(seat)
    }

    fn sit(&mut self, seat: &FurnitureSeat) {
        self.inner.sit(seat);
    }

    fn start_player_exit(&mut self, event: &'static str) {
        self.inner.start_player_exit(event);
    }

    fn request_furniture_exit(&mut self, reference: &str, event: &'static str) {
        self.inner.request_furniture_exit(reference, event);
    }

    fn activate_as_before(&mut self, reference: &str) {
        self.inner.activate_as_before(reference);
    }

    fn release_stalled_exit(&mut self) {
        self.inner.release_stalled_exit();
    }
}

#[test]
fn a_player_without_animation_is_not_seated_and_the_activation_goes_on_as_before_with_the_refusals_text()
 {
    let mut world = SimCheckedWorld {
        inner: PodWorld::new(placed_with_z_rotation(0.0)).seating_on(made_up_seat()),
    };

    let lines = log_of("debug", || {
        player_activates_furniture(&mut world, DATA_WAKE_UP_POD);
    });

    let furniture_lines: Vec<&String> = lines
        .iter()
        .filter(|line| line.contains("furniture:"))
        .collect();
    assert_eq!(furniture_lines.len(), 1, "{lines:?}");
    assert!(
        furniture_lines[0].contains("WARN")
            && furniture_lines[0].ends_with(&format!(
                "furniture: {DATA_WAKE_UP_POD} does not seat the player, the player is not animated; activated as before"
            )),
        "{}",
        furniture_lines[0]
    );
    assert_eq!(world.inner.reached, [Reached::AsBefore]);
    assert_eq!(world.occupant(), None);
}

/// The exit clip's path stays straight while the view turns. The seat is
/// entered through the real activation, the view is sent to the sim every frame as the render loop
/// sends it, and the view is turned by the mouse path (`MouseCapture::steer`, gated as
/// `handle_mouse_motion` gates it).
mod the_view_turned_during_the_exit_clip {
    use super::*;
    use crate::anim::actor::tests::{
        FURNITURE_EXIT_SECONDS, seat_with_a_moving_exit_test_animator,
    };
    use crate::papyrus::ControlSet;
    use crate::rendering::mouse_capture::MouseCapture;
    use crate::rendering::script_controls::looking_allowed;
    use crate::sim::PlayerInput;
    use glam::Vec2;

    const SEATED_SECONDS: f32 = 0.5;
    /// Mouse counts that turn the view by about a radian at the world's sensitivity of 1.
    const SWEEP_MOUSE_COUNTS: f64 = 1.0;
    const SAME_HEADING: f32 = 1.0e-3;

    struct ExitRun {
        seat_yaw: f32,
        yaw_before_the_sweep: f32,
        yaw_after_the_sweep: f32,
        /// The horizontal steps (x, z) of every tick from the exit request on.
        steps: Vec<Vec2>,
    }

    impl ExitRun {
        fn moving_steps(&self) -> Vec<Vec2> {
            self.steps
                .iter()
                .copied()
                .filter(|step| step.length() > 1.0e-5)
                .collect()
        }

        fn heading_of(step: Vec2) -> f32 {
            step.y.atan2(step.x)
        }

        fn first_heading(&self) -> f32 {
            Self::heading_of(self.moving_steps()[0])
        }

        fn turn_of_the_view(&self) -> f32 {
            self.yaw_after_the_sweep - self.yaw_before_the_sweep
        }

        /// The largest heading deviation from the first moving step.
        fn bend(&self) -> f32 {
            let first = self.first_heading();
            self.moving_steps()
                .into_iter()
                .map(|step| {
                    let difference = Self::heading_of(step) - first;
                    std::f32::consts::PI
                        - (std::f32::consts::PI - difference).rem_euclid(std::f32::consts::TAU)
                })
                .fold(0.0_f32, |largest, deviation| largest.max(deviation.abs()))
        }
    }

    fn frame(world: &mut PodWorld) -> glam::Vec3 {
        world
            .sim
            .apply(SimCommand::SetPlayerInput(PlayerInput::looking(
                world.camera.yaw(),
                world.camera.pitch(),
            )));
        world.sim.tick(FIXED_DT);
        world.sim.player_debug().pos
    }

    /// Seats the player by the activation, sits `SEATED_SECONDS`, asks for the exit by the second
    /// activation and plays the exit clip out; with `sweep`, the mouse turns the view halfway.
    fn exit(sweep: bool) -> ExitRun {
        let mut world =
            pod_world_looking_elsewhere().animated_by(seat_with_a_moving_exit_test_animator());
        player_activates_furniture(&mut world, DATA_WAKE_UP_POD);
        let seat_yaw = world.camera.yaw();
        for _ in 0..(SEATED_SECONDS / FIXED_DT).round() as usize {
            frame(&mut world);
        }
        player_activates_furniture(&mut world, DATA_WAKE_UP_POD);

        let capture = MouseCapture::new(false);
        let ticks = (2.0 * FURNITURE_EXIT_SECONDS / FIXED_DT).round() as usize;
        let sweep_at = (0.5 * FURNITURE_EXIT_SECONDS / FIXED_DT).round() as usize;
        let (mut yaw_before_the_sweep, mut yaw_after_the_sweep) = (seat_yaw, seat_yaw);
        let mut previous = world.sim.player_debug().pos;
        let mut steps = Vec::new();
        for tick in 0..ticks {
            if sweep && tick == sweep_at {
                yaw_before_the_sweep = world.camera.yaw();
                if looking_allowed(ControlSet::NONE) {
                    capture.steer(&mut world.camera, SWEEP_MOUSE_COUNTS, 0.0);
                }
                yaw_after_the_sweep = world.camera.yaw();
            }
            let at = frame(&mut world);
            steps.push(Vec2::new(at.x - previous.x, at.z - previous.z));
            previous = at;
        }
        ExitRun {
            seat_yaw,
            yaw_before_the_sweep,
            yaw_after_the_sweep,
            steps,
        }
    }

    #[test]
    fn without_a_turn_of_the_view_the_exit_clip_moves_the_body_in_a_straight_line() {
        let run = exit(false);

        assert_ne!(
            run.seat_yaw, BEFORE_THE_SIT_YAW,
            "the activation turned the view"
        );
        assert!(
            run.moving_steps().len() > 10,
            "the exit clip moved the body"
        );
        assert!(run.bend() < SAME_HEADING, "bend {}", run.bend());
    }

    #[test]
    fn the_exit_clips_path_stays_straight_while_the_view_turns() {
        let run = exit(true);

        assert!(
            run.turn_of_the_view().abs() > 0.5,
            "the sweep turned the view by {}",
            run.turn_of_the_view()
        );
        assert!(
            run.bend() < SAME_HEADING,
            "the path bent by {} rad while the view turned by {}",
            run.bend(),
            run.turn_of_the_view()
        );
    }
}
