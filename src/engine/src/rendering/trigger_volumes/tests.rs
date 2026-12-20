//! Detection against hand-built volumes, and volumes built from a database and a sidecar written
//! in the test.

use glam::{Quat, Vec3};
use rapier3d::prelude::{Pose, SharedShape};

use super::*;
use crate::sim::PlayerCapsuleSpec;

const RADIUS: f32 = 2.5;
const HALF_CYLINDER: f32 = 3.8;

fn player_at(center: Vec3) -> PlayerCapsule {
    PlayerCapsule::new(&PlayerCapsuleSpec {
        center,
        half_cylinder: HALF_CYLINDER,
        radius: RADIUS,
    })
}

/// A box of half-extent `half` engine units on every axis, centred at `center`.
fn cube(key: &str, center: Vec3, half: f32) -> TriggerVolume {
    TriggerVolume::new(
        key.to_owned(),
        VolumeSource::Primitive,
        Pose::from_translation(center),
        SharedShape::cuboid(half, half, half),
    )
}

fn entered(key: &str) -> Crossing {
    Crossing {
        key: key.to_owned(),
        entered: true,
    }
}

fn left(key: &str) -> Crossing {
    Crossing {
        key: key.to_owned(),
        entered: false,
    }
}

const FAR: Vec3 = Vec3::new(100.0, 0.0, 0.0);

#[test]
fn walking_in_and_out_gives_one_enter_then_one_leave_and_standing_inside_repeats_nothing() {
    let mut occupancy = TriggerOccupancy::default();
    occupancy.add(&[cube("T", Vec3::ZERO, 10.0)]);

    let outside = occupancy.detect(&player_at(FAR), |_| true);
    let walked_in = occupancy.detect(&player_at(Vec3::ZERO), |_| true);
    let stood = occupancy.detect(&player_at(Vec3::new(1.0, 0.0, 0.0)), |_| true);
    let walked_out = occupancy.detect(&player_at(FAR), |_| true);

    assert_eq!(outside, []);
    assert_eq!(walked_in, [entered("T")]);
    assert_eq!(stood, []);
    assert_eq!(walked_out, [left("T")]);
}

/// The capsule counts once it touches the volume, before its centre is inside.
#[test]
fn the_capsule_enters_when_its_side_touches_the_volume() {
    let mut occupancy = TriggerOccupancy::default();
    occupancy.add(&[cube("T", Vec3::ZERO, 10.0)]);

    let grazing = occupancy.detect(&player_at(Vec3::new(10.0 + RADIUS - 0.1, 0.0, 0.0)), |_| {
        true
    });
    let clear = occupancy.detect(&player_at(Vec3::new(10.0 + RADIUS + 0.1, 0.0, 0.0)), |_| {
        true
    });

    assert_eq!(grazing, [entered("T")]);
    assert_eq!(clear, [left("T")]);
}

/// A player whose soles stand below the box bottom still sets it off while the capsule reaches
/// into it, as with the stage 0 trigger of MQ102; it stays out only once the head is below it.
#[test]
fn soles_below_the_box_bottom_enter_while_the_capsule_reaches_into_the_box() {
    let mut occupancy = TriggerOccupancy::default();
    occupancy.add(&[cube("T", Vec3::ZERO, 10.0)]);
    let capsule_height = 2.0 * (HALF_CYLINDER + RADIUS);
    let centre_with_soles_at = |soles: f32| Vec3::new(0.0, soles + capsule_height / 2.0, 0.0);

    let soles_just_below = occupancy.detect(&player_at(centre_with_soles_at(-11.0)), |_| true);
    let head_just_below = occupancy.detect(
        &player_at(centre_with_soles_at(-10.0 - capsule_height - 0.1)),
        |_| true,
    );

    assert_eq!(soles_just_below, [entered("T")]);
    assert_eq!(head_just_below, [left("T")]);
}

/// A reference with two volumes is one trigger: moving from one into the other is no crossing.
#[test]
fn a_reference_with_two_volumes_is_left_only_when_the_player_is_in_neither() {
    let mut occupancy = TriggerOccupancy::default();
    occupancy.add(&[
        cube("T", Vec3::ZERO, 5.0),
        cube("T", Vec3::new(12.0, 0.0, 0.0), 5.0),
    ]);

    let first = occupancy.detect(&player_at(Vec3::ZERO), |_| true);
    let second = occupancy.detect(&player_at(Vec3::new(12.0, 0.0, 0.0)), |_| true);
    let out = occupancy.detect(&player_at(FAR), |_| true);

    assert_eq!(first, [entered("T")]);
    assert_eq!(second, []);
    assert_eq!(out, [left("T")]);
}

#[test]
fn a_volume_that_leaves_the_world_with_the_player_inside_is_reported_and_forgotten() {
    let mut occupancy = TriggerOccupancy::default();
    occupancy.add(&[cube("IN", Vec3::ZERO, 10.0), cube("OUT", FAR, 1.0)]);
    occupancy.detect(&player_at(Vec3::ZERO), |_| true);

    let left_with_cell = occupancy.remove(["IN", "OUT"]);
    let after = occupancy.detect(&player_at(Vec3::ZERO), |_| true);

    assert_eq!(left_with_cell, ["IN"]);
    assert_eq!(after, []);
    assert_eq!(occupancy.volume_count(), 0);
}

#[test]
fn clearing_reports_every_volume_the_player_was_in() {
    let mut occupancy = TriggerOccupancy::default();
    occupancy.add(&[cube("B", Vec3::ZERO, 10.0), cube("A", Vec3::ZERO, 10.0)]);
    occupancy.detect(&player_at(Vec3::ZERO), |_| true);

    assert_eq!(occupancy.clear(), ["A", "B"]);
    assert_eq!(occupancy.volume_count(), 0);
}

#[test]
fn a_reference_that_is_not_live_is_never_entered_and_is_left_when_it_stops_being_live() {
    let mut occupancy = TriggerOccupancy::default();
    occupancy.add(&[cube("T", Vec3::ZERO, 10.0)]);

    let while_disabled = occupancy.detect(&player_at(Vec3::ZERO), |_| false);
    let enabled = occupancy.detect(&player_at(Vec3::ZERO), |_| true);
    let disabled_inside = occupancy.detect(&player_at(Vec3::ZERO), |_| false);

    assert_eq!(while_disabled, []);
    assert_eq!(enabled, [entered("T")]);
    assert_eq!(disabled_inside, [left("T")]);
}

/// A rotated volume is tested as rotated, not by its box: a thin slab turned 90 degrees about
/// the vertical axis no longer reaches along x.
#[test]
fn a_rotated_volume_is_tested_at_its_rotation() {
    let slab = |rotation: Quat| {
        TriggerVolume::new(
            "T".to_owned(),
            VolumeSource::Sidecar,
            Pose::from_parts(Vec3::ZERO, rotation),
            SharedShape::cuboid(20.0, 10.0, 1.0),
        )
    };
    let along_x = Vec3::new(15.0, 0.0, 0.0);
    let mut straight = TriggerOccupancy::default();
    straight.add(&[slab(Quat::IDENTITY)]);
    let mut turned = TriggerOccupancy::default();
    turned.add(&[slab(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2))]);

    assert_eq!(
        straight.detect(&player_at(along_x), |_| true),
        [entered("T")]
    );
    assert_eq!(turned.detect(&player_at(along_x), |_| true), []);
}

mod built {
    //! Volumes as the cell worker builds them.

    use std::path::Path;

    use super::*;
    use crate::assets::db::DbClient;
    use crate::assets::db::collision_layers::fixtures::dropping_layer;
    use crate::assets::db::test_support::database_with;
    use crate::bethesda_space::position_to_engine;

    /// The trigger layer of [`dropping_layer`], which the fixture makes deaf to the player.
    const DEAF_LAYER: i64 = 12;

    fn build(db: &DbClient, root: &Path, layers: PlayerCollisionLayers) -> Vec<TriggerVolume> {
        let placed = db.get_placed_objects("C").unwrap();
        let refs: Vec<&_> = placed.iter().collect();
        TriggerShapes::new(root, layers).volumes(db, &refs)
    }

    use crate::assets::db::collision_layers::{
        CHARACTER_BUMPER_EDITOR_ID, CHARACTER_CONTROLLER_EDITOR_ID, CollisionLayerRow,
        PlayerCollisionLayers, layer_flags,
    };

    /// Character layers plus `L_TRIGGER` (12), which the player sets off, and `L_DEAF` (13), a
    /// trigger layer that ignores the player.
    fn trigger_layers() -> PlayerCollisionLayers {
        let row =
            |key: &str, editor_id: &str, index: i64, flags: i64, list: &[&str]| CollisionLayerRow {
                form_key: key.to_owned(),
                editor_id: Some(editor_id.to_owned()),
                layer_index: Some(index),
                flags: Some(flags),
                collides_with: Some(list.iter().map(|key| (*key).to_owned()).collect()),
            };
        let trigger = layer_flags::TRIGGER_VOLUME;
        PlayerCollisionLayers::from_rows(&[
            row("A", CHARACTER_CONTROLLER_EDITOR_ID, 30, 0, &["B"]),
            row("B", CHARACTER_BUMPER_EDITOR_ID, 56, 0, &["A"]),
            row("T", "L_TRIGGER", 12, trigger, &["A"]),
            row("D", "L_DEAF", 13, trigger, &["T"]),
        ])
        .unwrap()
    }

    /// Reference `R` of base `BASE` with a box primitive of stored full size 400 x 200 x 100 game
    /// units, at game position (1000, 2000, 300), turned 90 degrees about z, scale 2.
    const TURNED_BOX: &str = "
        INSERT INTO activators (form_key, model_path) VALUES ('BASE', NULL);
        INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
            position_x, position_y, position_z, rotation_x, rotation_y, rotation_z, scale) VALUES
          ('R', 'C', 'BASE', 'PlacedObjectBinaryOverlay', 1000, 2000, 300, 0, 0, 1.5707964, 2);
        INSERT INTO placed_primitives VALUES ('R', 1, 400, 200, 100, 0, 0, 0, 0, NULL);";

    #[test]
    fn a_box_primitive_stands_at_its_reference_turned_and_scaled() {
        let db = database_with(TURNED_BOX);
        let root = tempfile::tempdir().unwrap();

        let volumes = build(&db, root.path(), trigger_layers());

        assert_eq!(volumes.len(), 1);
        assert_eq!(volumes[0].source, VolumeSource::Primitive);
        // Half-extents 200 x 100 x 50 game units, doubled by the scale: 400 along the reference's
        // x, which the turn lays along game y, and 200 along its y, laid along game x.
        let center = position_to_engine(1000.0, 2000.0, 300.0);
        let (mins, maxs) = volumes[0].bounds();
        let expected_half = position_to_engine(200.0, 400.0, 100.0).abs();
        assert!(
            (mins - (center - expected_half)).abs().max_element() < 0.01,
            "{mins}"
        );
        assert!(
            (maxs - (center + expected_half)).abs().max_element() < 0.01,
            "{maxs}"
        );
    }

    #[test]
    fn the_primitive_of_a_collision_marker_is_no_volume_whatever_its_scripts() {
        let marker = TURNED_BOX.replace("'BASE'", "'000021:Fallout4.esm'");
        let db = database_with(&marker);
        let root = tempfile::tempdir().unwrap();

        let volumes = build(&db, root.path(), trigger_layers());

        assert!(volumes.is_empty());
    }

    #[test]
    fn primitives_give_no_volume_when_their_layer_ignores_the_player() {
        let db = database_with(TURNED_BOX);
        let root = tempfile::tempdir().unwrap();

        let volumes = build(&db, root.path(), dropping_layer(DEAF_LAYER));

        assert!(volumes.is_empty());
    }

    #[test]
    fn a_database_without_primitives_still_gives_the_model_volumes() {
        let db = database_with(&format!("DROP TABLE placed_primitives;{MODEL_REF}"));
        let root = tempfile::tempdir().unwrap();
        write_sidecar(root.path());

        let volumes = build(&db, root.path(), trigger_layers());

        assert_eq!(sources(&volumes), [VolumeSource::Sidecar]);
    }

    /// Reference `W` of base `WIRE`, whose model's sidecar is written by [`write_sidecar`].
    const MODEL_REF: &str = "
        INSERT INTO activators (form_key, model_path) VALUES ('WIRE', 'Traps\\Wire.nif');
        INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
            position_x, position_y, position_z, rotation_x, rotation_y, rotation_z, scale) VALUES
          ('W', 'C', 'WIRE', 'PlacedObjectBinaryOverlay', 0, 0, 0, 0, 0, 0, 1);";

    /// A solid peg on layer 1, a wire on the player's trigger layer and a box on the deaf one.
    fn write_sidecar(root: &Path) {
        let dir = root.join("meshes").join("Traps");
        std::fs::create_dir_all(&dir).unwrap();
        let shape = |layer: i64, center: [f32; 3]| serde_json::json!({ "type": "box", "half_extents": [1.0, 1.0, 1.0], "center": center, "layer": layer });
        let sidecar = serde_json::json!({ "shapes": [
            shape(1, [0.0, 0.0, 0.0]),
            shape(12, [10.0, 0.0, 0.0]),
            shape(13, [-10.0, 0.0, 0.0]),
        ]});
        std::fs::write(dir.join("Wire.col.json"), sidecar.to_string()).unwrap();
    }

    fn sources(volumes: &[TriggerVolume]) -> Vec<VolumeSource> {
        volumes.iter().map(|volume| volume.source).collect()
    }

    #[test]
    fn only_the_model_shape_on_a_trigger_layer_the_player_sets_off_is_a_volume() {
        let db = database_with(MODEL_REF);
        let root = tempfile::tempdir().unwrap();
        write_sidecar(root.path());

        let volumes = build(&db, root.path(), trigger_layers());

        assert_eq!(sources(&volumes), [VolumeSource::Sidecar]);
        let (mins, maxs) = volumes[0].bounds();
        assert!(
            (mins - Vec3::new(9.0, -1.0, -1.0)).abs().max_element() < 0.01,
            "{mins}"
        );
        assert!(
            (maxs - Vec3::new(11.0, 1.0, 1.0)).abs().max_element() < 0.01,
            "{maxs}"
        );
    }
}
