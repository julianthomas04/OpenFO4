//! The first-person body, hands and Pip-Boy read from a converted installation the way startup
//! reads them, without a GPU. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib first_person::real_install -- --ignored --nocapture`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use glam::Mat4;

use super::body::THIRD_PERSON_SKELETON;
use super::outfit::{body_paths, worn_armors};
use super::player::{PIPBOY_JOINT, PIPBOY_MODEL, PIPBOY_SKIPPED_NODES, full_path, parse_pipboy};
use super::weapon::{WEAPON_JOINT, equipped_weapon, plan_parts};
use crate::anim::actor::first_person::PLAYER_RACE;
use crate::anim::character_assets::FIRST_PERSON_ASSETS_DIR;
use crate::anim::clip_library::ClipLibrary;
use crate::assets::db::DbClient;
use crate::assets::db::test_support::{installed_database, installed_database_path};
use crate::assets::first_person_outfit::OutfitResolver;
use crate::assets::pipboy_catalog::load_pipboy_catalog;
use crate::assets::types::glb_key::glb_key;
use crate::assets::types::weapon_assembly::ModRow;
use crate::assets::{AssetRootEnv, resolve_asset_root};
use crate::rendering::skinning::rig::{CreatureRig, RigAssets, RigidAttachmentDef};
use crate::sim::dev_equip::DevEquipError;
use crate::sim::pipboy::character::Sex;
use crate::sim::test_world::flat_world;

const LEATHER_LEFT_ARM: &str = "Armor_Leather_ArmLeft";
const LEATHER_RIGHT_ARM: &str = "Armor_Leather_ArmRight";
const PIPBOY_ARMOR_FORM_KEY: &str = "021B3B:Fallout4.esm";

struct Install {
    assets: String,
    db: DbClient,
    race: String,
}

impl Install {
    fn open() -> Self {
        let assets = resolve_asset_root(
            &AssetRootEnv::from_process(),
            Path::new(env!("CARGO_MANIFEST_DIR")),
        )
        .expect("set OPENFO4_INSTALL_DIR to a converted installation");
        let db = installed_database();
        let race = db
            .get_race_form_key(PLAYER_RACE)
            .expect("race lookup")
            .expect("the player race is in the database");
        Self {
            assets: assets.to_str().expect("UTF-8 install path").to_owned(),
            db,
            race,
        }
    }

    /// The mouse look settings of the install's INI cascade.
    fn mouse_look(&self) -> crate::sim::MouseLookSettings {
        crate::rendering::game_settings::GameSettings::load(Path::new(&self.assets))
            .expect("the install's INI settings")
            .mouse_look
    }

    fn paths(&self, sex: Sex, worn: &[String]) -> Vec<String> {
        body_paths(&self.assets, &self.db, &self.race, sex, worn)
            .unwrap_or_else(|error| panic!("{error}"))
    }

    fn armor(&self, editor_id: &str) -> String {
        self.db
            .get_items()
            .expect("items")
            .into_iter()
            .find(|item| item.editor_id.as_deref() == Some(editor_id) && item.armor.is_some())
            .unwrap_or_else(|| panic!("armor {editor_id} is not in the database"))
            .form_key
    }

    /// Reads the bodies as the game does, against the first-person skeleton.
    fn parse_rig(&self, bodies: &[String]) -> RigAssets {
        let skeleton = ClipLibrary::open(&self.assets, FIRST_PERSON_ASSETS_DIR)
            .expect("first-person clip index")
            .load_rig_skeleton()
            .expect("first-person skeleton");
        RigAssets::parse(
            &skeleton,
            &full_path(&self.assets, THIRD_PERSON_SKELETON),
            bodies,
        )
        .unwrap_or_else(|error| panic!("first-person body: {error}"))
    }
}

fn file_names(paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .map(|path| {
            Path::new(path)
                .file_name()
                .and_then(|name| name.to_str())
                .expect("file name")
                .to_ascii_lowercase()
        })
        .collect()
}

/// The diffuse and normal texture the first material of a converted model names, lower-case with
/// forward slashes (the material name grammar's first two segments).
fn glb_textures(path: &str) -> (String, String) {
    let bytes = std::fs::read(path).unwrap_or_else(|error| panic!("{path}: {error}"));
    let json_length = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let document: serde_json::Value = serde_json::from_slice(&bytes[20..20 + json_length]).unwrap();
    let name = document["materials"][0]["name"]
        .as_str()
        .expect("material name");
    let mut segments = name.split('|');
    let mut texture = || {
        segments
            .next()
            .expect("texture segment")
            .to_ascii_lowercase()
    };
    (texture(), texture())
}

fn texture_set(texture_set: &str) -> (String, String) {
    let conn = rusqlite::Connection::open_with_flags(
        installed_database_path(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let (diffuse, normal): (String, String) = conn
        .query_row(
            "SELECT diffuse, normal FROM texture_sets WHERE form_key = ?",
            [texture_set],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap_or_else(|error| panic!("texture set {texture_set}: {error}"));
    let normal_form = |path: String| path.replace('\\', "/").to_ascii_lowercase();
    (normal_form(diffuse), normal_form(normal))
}

#[test]
#[ignore = "needs a converted installation: set OPENFO4_INSTALL_DIR"]
fn the_default_outfit_is_the_race_skin_hands_and_body_with_the_skin_textures_the_meshes_already_name()
 {
    let install = Install::open();

    let paths = install.paths(Sex::Male, &[]);
    assert_eq!(
        file_names(&paths),
        ["1stpersonmalehands.glb", "1stpersonmalebody.glb"]
    );
    install.parse_rig(&paths);

    let outfit = OutfitResolver::new(&install.db)
        .resolve(&install.race, Sex::Male, &[] as &[&str])
        .unwrap();
    for (mesh, path) in outfit.meshes.iter().zip(&paths) {
        let set = mesh
            .skin_texture
            .as_deref()
            .expect("the skin names a texture set");
        assert_eq!(
            texture_set(set),
            glb_textures(path),
            "the skin texture set {set} and the textures of {path} differ"
        );
    }

    let pipboy_path = full_path(&install.assets, PIPBOY_MODEL);
    let def = RigidAttachmentDef {
        path: &pipboy_path,
        joint: PIPBOY_JOINT,
        root_transform: Mat4::IDENTITY,
        skipped_nodes: &PIPBOY_SKIPPED_NODES,
        moved_nodes: &[],
        node_materials: &[],
    };
    parse_pipboy(&install.parse_rig(&paths).skeleton, &def)
        .unwrap_or_else(|error| panic!("{error}"));
}

#[test]
#[ignore = "needs a converted installation: set OPENFO4_INSTALL_DIR"]
fn the_female_body_wears_the_female_meshes() {
    let install = Install::open();

    let paths = install.paths(Sex::Female, &[]);

    assert_eq!(
        file_names(&paths),
        ["1stpersonfemalehands.glb", "1stpersonfemalebody.glb"]
    );
    install.parse_rig(&paths);
}

#[test]
#[ignore = "needs a converted installation: set OPENFO4_INSTALL_DIR"]
fn a_leather_arm_adds_its_light_sleeve_chosen_by_the_default_addon_index_and_loads_as_a_skinned_part()
 {
    let install = Install::open();
    let arm = install.armor(LEATHER_LEFT_ARM);
    assert_eq!(install.db.get_default_addon_index(&arm).unwrap(), Some(1));

    let paths = install.paths(Sex::Male, &[arm]);

    assert_eq!(
        file_names(&paths),
        [
            "1stpersonmalehands.glb",
            "1stpersonmalebody.glb",
            "m_arm_lite_l_1stperson.glb"
        ],
        "index 1 is the light sleeve; record order would have chosen the mid one"
    );
    install.parse_rig(&paths);
}

#[test]
#[ignore = "needs a converted installation: set OPENFO4_INSTALL_DIR"]
fn the_pipboys_armor_adds_no_body_part() {
    let install = Install::open();

    let with_pipboy = install.paths(Sex::Male, &[PIPBOY_ARMOR_FORM_KEY.to_owned()]);

    assert_eq!(with_pipboy, install.paths(Sex::Male, &[]));
}

const TEN_MM: &str = "004822:Fallout4.esm";
const BASEBALL_BAT: &str = "08E736:Fallout4.esm";
const PIPE_GUN: &str = "024F55:Fallout4.esm";

impl Install {
    fn weapon_parts(&self, form_key: &str) -> Result<Vec<super::weapon::WeaponPart>, String> {
        let weapon = self
            .db
            .get_weapon_model(form_key)
            .map_err(|error| format!("{error:#}"))?
            .ok_or("not a weapon")?;
        let mods: HashMap<String, ModRow> = self
            .db
            .get_mod_models(&weapon.default_mods)
            .map_err(|error| format!("{error:#}"))?
            .unwrap_or_default()
            .into_iter()
            .map(|row| (row.form_key, row.row))
            .collect();
        plan_parts(Path::new(&self.assets), &weapon, &mods).map_err(|error| error.to_string())
    }

    /// Reads each part as the game does for the weapon joint of the first-person skeleton.
    fn parse_parts(&self, parts: &[super::weapon::WeaponPart]) -> Result<(), String> {
        let skeleton = self.parse_rig(&self.paths(Sex::Male, &[])).skeleton;
        for part in parts {
            let path = full_path(&self.assets, &glb_key(&part.model_path));
            let moved_nodes = part.node_placements();
            let def = RigidAttachmentDef {
                path: &path,
                joint: WEAPON_JOINT,
                root_transform: part.part_to_weapon,
                skipped_nodes: &[],
                moved_nodes: &moved_nodes,
                node_materials: &[],
            };
            CreatureRig::parse_rigid_attachment(&skeleton, &def)
                .map_err(|error| format!("{}: {error}", part.model_path))?;
        }
        Ok(())
    }
}

fn lower_paths(parts: &[super::weapon::WeaponPart]) -> Vec<String> {
    parts
        .iter()
        .map(|part| part.model_path.to_ascii_lowercase())
        .collect()
}

#[test]
#[ignore = "needs a converted installation: set OPENFO4_INSTALL_DIR"]
fn the_carried_weapons_resolve_to_first_person_parts_that_load_on_the_weapon_joint() {
    let install = Install::open();
    let skeleton = install.parse_rig(&install.paths(Sex::Male, &[])).skeleton;
    assert!(
        skeleton.index_of(WEAPON_JOINT).is_some(),
        "the first-person skeleton has no {WEAPON_JOINT} joint"
    );

    for (name, form_key, expected) in [
        ("10mm", TEN_MM, r"weapons\10mmpistol\10mmpistol_1.nif"),
        (
            "baseball bat",
            BASEBALL_BAT,
            r"weapons\baseballbat\baseballbat_1.nif",
        ),
        (
            "pipe gun",
            PIPE_GUN,
            r"weapons\handmade\recievers\piperiflesa",
        ),
    ] {
        let parts = install
            .weapon_parts(form_key)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        eprintln!("{name}: {:?}", lower_paths(&parts));
        assert!(
            lower_paths(&parts)
                .iter()
                .any(|path| path.starts_with(expected)),
            "{name}: no part starts with {expected}: {:?}",
            lower_paths(&parts)
        );
        install
            .parse_parts(&parts)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
    }
}

const HUNTING_RIFLE: &str = "04F46A:Fallout4.esm";
const LASER_GUN: &str = "09983B:Fallout4.esm";

const COMBAT_SHOTGUN: &str = "14831C:Fallout4.esm";
const MISSILE_LAUNCHER: &str = "03F6F8:Fallout4.esm";

/// `(model path, node name, weapon-space position)` of every node the assembly moved.
fn moved_node_positions(parts: &[super::weapon::WeaponPart]) -> Vec<(String, String, glam::Vec3)> {
    parts
        .iter()
        .flat_map(|part| {
            part.moved_nodes.iter().map(|node| {
                (
                    part.model_path.clone(),
                    node.name.clone(),
                    node.node_to_weapon.transform_point3(glam::Vec3::ZERO),
                )
            })
        })
        .collect()
}

fn front_sight_position(parts: &[super::weapon::WeaponPart]) -> glam::Vec3 {
    moved_node_positions(parts)
        .into_iter()
        .find_map(|(_, name, position)| (name == "CFrontSight").then_some(position))
        .unwrap_or_else(|| panic!("no moved front sight in {:?}", lower_paths(parts)))
}

#[test]
#[ignore = "needs a converted installation: set OPENFO4_INSTALL_DIR"]
fn the_front_sights_sit_at_the_front_sight_point_of_the_barrel_the_default_mods_give() {
    let install = Install::open();
    let weapons = [
        ("hunting rifle", HUNTING_RIFLE),
        ("laser gun", LASER_GUN),
        ("combat shotgun", COMBAT_SHOTGUN),
        ("missile launcher", MISSILE_LAUNCHER),
    ]
    .map(|(name, form_key)| (name, install.weapon_parts(form_key).unwrap()));
    for (name, parts) in &weapons {
        for (model, node, position) in moved_node_positions(parts) {
            eprintln!("{name}: {model} {node} at {position}");
        }
        install
            .parse_parts(parts)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
    }

    let rifle = front_sight_position(&weapons[0].1);
    let laser = front_sight_position(&weapons[1].1);

    let near = |actual: glam::Vec3, expected: glam::Vec3| actual.distance(expected) < 0.01;
    assert!(near(rifle, glam::Vec3::new(0.0, 0.468, -2.895)), "{rifle}");
    assert!(
        near(laser, glam::Vec3::new(0.001, 0.543, -2.627)),
        "{laser}"
    );
}

#[test]
#[ignore = "needs a converted installation: set OPENFO4_INSTALL_DIR"]
fn how_many_weapons_of_the_install_have_first_person_parts_that_load() {
    let install = Install::open();
    let weapons: Vec<String> = install
        .db
        .get_items()
        .expect("items")
        .into_iter()
        .filter(|item| item.weapon.is_some())
        .map(|item| item.form_key)
        .collect();
    let mut failures = Vec::new();
    for form_key in &weapons {
        let outcome = install
            .weapon_parts(form_key)
            .and_then(|parts| install.parse_parts(&parts));
        if let Err(error) = outcome {
            failures.push(format!("{form_key}: {error}"));
        }
    }
    eprintln!(
        "{} of {} weapons do not load:\n{}",
        failures.len(),
        weapons.len(),
        failures.join("\n")
    );
}

#[test]
#[ignore = "needs a converted installation: set OPENFO4_INSTALL_DIR"]
fn dev_equip_puts_the_10mm_in_the_hand_and_the_leather_arm_on_the_body_through_the_real_catalog() {
    let install = Install::open();
    let arm = install.armor(LEATHER_LEFT_ARM);
    let mut sim = flat_world();
    sim.set_pipboy_catalog(
        Arc::new(load_pipboy_catalog(&install.db).expect("Pip-Boy catalog")),
        crate::sim::pipboy::MarkerDiscoveryStart::All,
    );

    sim.dev_equip(&[TEN_MM.to_owned(), arm.clone()])
        .unwrap_or_else(|error| panic!("{error}"));

    let model = sim.pipboy_snapshot().model;
    assert_eq!(equipped_weapon(model).as_deref(), Some(TEN_MM));
    assert_eq!(worn_armors(model), [arm]);
    let right_arm = install.armor(LEATHER_RIGHT_ARM);
    assert_eq!(
        install.paths(Sex::Male, &[right_arm]).len(),
        3,
        "the leather right arm adds a sleeve to the hands and body"
    );
    assert!(matches!(
        sim.dev_equip(&["000000:Fallout4.esm".to_owned()]),
        Err(DevEquipError::UnknownItem { .. })
    ));
}

/// The raised Pip-Boy as the renderer places it, read through the real graphs: where the view is
/// and the Pip-Boy's screen surface in world space. No GPU is involved.
mod raised_pipboy {
    use egui::{Pos2, Rect, Vec2};
    use glam::{Mat4, Vec3};

    use super::*;
    use crate::anim::actor::first_person::{GraphSeed, load_first_person_animation};
    use crate::anim::first_person_eye::{CAMERA_BONE, CAMERA_CONTROL_BONE};
    use crate::anim::pose::local_to_model;
    use crate::rendering::first_person::body::{BodyView, CameraPose, followed_view};
    use crate::rendering::pipboy::screen_mapping::{ProjectedScreen, ScreenSurface};
    use crate::sim::pipboy::PipBoyAction;
    use crate::sim::player_anim::PlayerAnimation;
    use crate::sim::test_world::{SPAWN_AT, spawned_at};
    use crate::sim::{FIXED_DT, SimCommand};

    /// The window the vanilla screenshots were taken in.
    pub const WINDOW: Vec2 = Vec2::new(1920.0, 1080.0);
    /// Seconds the player stands before the Pip-Boy opens, and seconds it is open for; the arm is
    /// up at 0.88 s.
    const IDLE_SECONDS: f32 = 3.0;
    const OPEN_SECONDS: f32 = 3.0;
    /// The part of the screen's texture coordinates the model's frame leaves in sight.
    const VISIBLE_UV: Rect = Rect::from_min_max(Pos2::new(0.06, 0.06), Pos2::new(0.94, 0.93));
    /// Window pixels between the samples that find the glass's bounds.
    const SCAN_STEP: usize = 4;

    /// The player standing on a flat world with the first-person animation, stepped one fixed
    /// tick at a time.
    pub struct Arm {
        sim: crate::sim::SimWorld,
        pub skeleton: crate::anim::skeleton::Skeleton,
        camera: crate::anim::skeleton::JointIndex,
        camera_control: crate::anim::skeleton::JointIndex,
        /// The model-space `Camera` joint at rest.
        pub rest_camera: Mat4,
        local: Vec<crate::anim::skeleton::Trs>,
        pub model: Vec<Mat4>,
    }

    /// The arm after one tick.
    #[derive(Clone, Copy, Debug)]
    pub struct Step {
        pub presence: crate::sim::pipboy::PipBoyPresence,
        /// The model-space `Camera` joint.
        pub camera: Mat4,
        /// The `Camera Control` joint's local y translation.
        pub camera_control: f32,
    }

    impl Arm {
        pub fn new(install: &Install) -> Self {
            let mut sim = flat_world();
            sim.set_pipboy_catalog(
                Arc::new(load_pipboy_catalog(&install.db).expect("Pip-Boy catalog")),
                crate::sim::pipboy::MarkerDiscoveryStart::All,
            );
            let animation =
                load_first_person_animation(&install.assets, &install.db, GraphSeed::Fixed)
                    .expect("first-person animation");
            sim.install_player_animation(Box::new(PlayerAnimation::new(
                animation.animator,
                install.db.get_weapon_keywords().expect("weapon keywords"),
                install.mouse_look(),
            )));
            let sim = spawned_at(sim, SPAWN_AT);
            let skeleton = ClipLibrary::open(&install.assets, FIRST_PERSON_ASSETS_DIR)
                .expect("first-person clip index")
                .load_rig_skeleton()
                .expect("first-person skeleton");
            let camera = skeleton.index_of(CAMERA_BONE).expect("Camera joint");
            let rest_camera = crate::anim::character_assets::rest_model_pose(&skeleton)
                .expect("rest pose of the skeleton")[usize::from(camera)];
            Self {
                sim,
                camera,
                rest_camera,
                camera_control: skeleton
                    .index_of(CAMERA_CONTROL_BONE)
                    .expect("Camera Control joint"),
                local: Vec::new(),
                model: vec![Mat4::IDENTITY; skeleton.len()],
                skeleton,
            }
        }

        pub fn eye(&self) -> Vec3 {
            self.sim.player_eye().expect("a placed player")
        }

        /// Ticks once after `action`, if any.
        pub fn step(&mut self, action: Option<PipBoyAction>) -> Step {
            if let Some(action) = action {
                self.sim.apply(SimCommand::PipBoy(action));
            }
            self.sim.tick(FIXED_DT);
            let pose = self.sim.player_pose(&mut self.local).expect("a pose");
            let camera_control = pose[usize::from(self.camera_control)].translation.y;
            local_to_model(&self.skeleton, pose, &mut self.model).expect("pose of the skeleton");
            Step {
                presence: self.sim.pipboy_presence(),
                camera: self.model[usize::from(self.camera)],
                camera_control,
            }
        }
    }

    /// Fixed ticks in `seconds`.
    pub fn steps(seconds: f32) -> usize {
        (seconds / FIXED_DT).round() as usize
    }

    pub struct Raised {
        pose: CameraPose,
        joint_to_view: Mat4,
        surface: ScreenSurface,
        pub camera_control: f32,
    }

    impl Raised {
        pub fn pose(install: &Install) -> Self {
            let mut arm = Arm::new(install);
            let view = BodyView {
                eye: arm.eye(),
                yaw: 0.0,
                pitch: 0.0,
                eye_drop: 0.0,
            };
            let mut last = None;
            for step in 0..steps(IDLE_SECONDS + OPEN_SECONDS) {
                let open = (step == steps(IDLE_SECONDS)).then_some(PipBoyAction::Open);
                last = Some(arm.step(open));
            }
            let step = last.expect("ticks");
            assert!(
                !step.presence.is_down(),
                "the Pip-Boy is not raised after {OPEN_SECONDS} s"
            );
            let (transform, followed) =
                followed_view(&view, arm.rest_camera, step.camera, step.camera_control);
            let path = full_path(&install.assets, PIPBOY_MODEL);
            let def = RigidAttachmentDef {
                path: &path,
                joint: PIPBOY_JOINT,
                root_transform: Mat4::IDENTITY,
                skipped_nodes: &PIPBOY_SKIPPED_NODES,
                moved_nodes: &[],
                node_materials: &[],
            };
            let (parsed, surface) = parse_pipboy(&arm.skeleton, &def).expect("the Pip-Boy model");
            Self {
                pose: followed.pose,
                joint_to_view: transform * arm.model[usize::from(parsed.joint)],
                surface,
                camera_control: step.camera_control,
            }
        }

        /// The window pixels of the visible glass seen with a vertical field of view of
        /// `fovy_degrees`, as (min, max).
        pub fn glass_bounds(&self, fovy_degrees: f32) -> (Pos2, Pos2) {
            let view_proj = Mat4::perspective_infinite_reverse_rh(
                fovy_degrees.to_radians(),
                WINDOW.x / WINDOW.y,
                0.5,
            ) * self.pose.eye_relative_view();
            let projected = self.surface.project(self.joint_to_view, view_proj, WINDOW);
            bounds_of_visible_glass(&projected)
        }
    }

    fn bounds_of_visible_glass(projected: &ProjectedScreen) -> (Pos2, Pos2) {
        let mut min = Pos2::new(f32::MAX, f32::MAX);
        let mut max = Pos2::new(f32::MIN, f32::MIN);
        for y in (0..WINDOW.y as usize).step_by(SCAN_STEP) {
            for x in (0..WINDOW.x as usize).step_by(SCAN_STEP) {
                let pixel = Pos2::new(x as f32, y as f32);
                if projected
                    .uv_at(pixel)
                    .is_some_and(|uv| VISIBLE_UV.contains(uv.to_pos2()))
                {
                    min = min.min(pixel);
                    max = max.max(pixel);
                }
            }
        }
        (min, max)
    }
}

/// What an earlier engine build drew of the raised Pip-Boy on STAT > STATUS at 1920 x 1080 with
/// the world camera at `WORLD_CAMERA_VFOV_DEGREES`: the visible glass was 260 x 208 pixels around
/// (907, 529). No current build draws the world at that angle.
const OPENFO4_GLASS_SIZE: egui::Vec2 = egui::Vec2::new(260.0, 208.0);
const OPENFO4_GLASS_CENTRE: egui::Pos2 = egui::Pos2::new(907.0, 529.0);
/// The vertical field of view the world camera had in the build that drew the glass above
/// (70 degrees horizontal); it is a pin of that frame, not the angle the world is drawn with now.
const WORLD_CAMERA_VFOV_DEGREES: f32 = 43.0;
/// Pixels the check may differ from that measurement: the scan's step, the measurement's own
/// reading of the glass edge and the idle sway at the instant of the picture.
const SIZE_TOLERANCE_PX: f32 = 10.0;
const CENTRE_TOLERANCE_PX: f32 = 12.0;

#[test]
#[ignore = "needs a converted installation: set OPENFO4_INSTALL_DIR"]
fn the_raised_pipboys_glass_matches_the_earlier_build_frame_at_its_43_degree_world_camera() {
    let install = Install::open();
    let raised = raised_pipboy::Raised::pose(&install);

    let (min, max) = raised.glass_bounds(WORLD_CAMERA_VFOV_DEGREES);

    let (size, centre) = (max - min, min + (max - min) / 2.0);
    eprintln!("raised Pip-Boy glass: size {size:?} centre {centre:?}");
    assert!(
        (size - OPENFO4_GLASS_SIZE).abs().max_elem() <= SIZE_TOLERANCE_PX,
        "{size:?} vs {OPENFO4_GLASS_SIZE:?}"
    );
    assert!(
        (centre - OPENFO4_GLASS_CENTRE).abs().max_elem() <= CENTRE_TOLERANCE_PX,
        "{centre:?} vs {OPENFO4_GLASS_CENTRE:?}"
    );
}

/// The vanilla menu camera's focal length at 1920 x 1080, fitted against this mesh and the
/// first-person clip (+-100 px).
const VANILLA_MENU_FOCAL_PX: f32 = 4500.0;
const VANILLA_MENU_FOCAL_TOLERANCE_PX: f32 = 100.0;

/// The first-person meshes' field of view the raised clip's `Camera Control` key gives, as the
/// viewmodel is drawn with it.
fn raised_viewmodel_vertical_fov(raised: &raised_pipboy::Raised) -> f32 {
    use crate::rendering::first_person::body::{CameraPose, FollowedView};
    let followed = FollowedView {
        pose: CameraPose {
            eye: glam::Vec3::ZERO,
            forward: glam::Vec3::NEG_Z,
            up: glam::Vec3::Y,
        },
        camera_control: raised.camera_control,
    };
    crate::rendering::pipboy_frame::viewmodel_vertical_fov_degrees(0.0, Some(&followed))
}

#[test]
#[ignore = "needs a converted installation: set OPENFO4_INSTALL_DIR"]
fn the_raised_pipboys_glass_at_the_viewmodel_camera_matches_the_vanilla_fit() {
    let install = Install::open();
    let raised = raised_pipboy::Raised::pose(&install);
    let focal_px =
        |fovy_degrees: f32| raised_pipboy::WINDOW.y / 2.0 / (fovy_degrees.to_radians() / 2.0).tan();
    let fovy = raised_viewmodel_vertical_fov(&raised);
    assert!(
        (focal_px(fovy) - VANILLA_MENU_FOCAL_PX).abs() <= VANILLA_MENU_FOCAL_TOLERANCE_PX,
        "{} px at {fovy} degrees",
        focal_px(fovy)
    );

    let (min, max) = raised.glass_bounds(fovy);
    let (size, centre) = (max - min, min + (max - min) / 2.0);
    eprintln!("raised Pip-Boy glass at the viewmodel camera: size {size:?} centre {centre:?}");

    // The glass scales with the focal length about the window's centre, so the world camera's
    // measurement predicts it at any other field of view.
    let window_centre = raised_pipboy::WINDOW / 2.0;
    let scale = focal_px(fovy) / focal_px(WORLD_CAMERA_VFOV_DEGREES);
    let expected_size = OPENFO4_GLASS_SIZE * scale;
    let expected_centre = window_centre + (OPENFO4_GLASS_CENTRE.to_vec2() - window_centre) * scale;
    let slack = scale * SIZE_TOLERANCE_PX;
    assert!(
        (size - expected_size).abs().max_elem() <= slack,
        "{size:?} vs {expected_size:?}"
    );
    assert!(
        (centre.to_vec2() - expected_centre).abs().max_elem() <= scale * CENTRE_TOLERANCE_PX,
        "{centre:?} vs {expected_centre:?}"
    );
}

/// Degrees the `Camera` joint may still be pitched, and `Camera Control` units the channel may
/// still hold, when the view stops following it: the clip's own last keys.
const LOWERED_PITCH_TOLERANCE_DEGREES: f32 = 0.5;
const LOWERED_CAMERA_CONTROL_TOLERANCE: f32 = 0.05;
/// Most the followed `Camera` joint pitches in one 60 Hz tick: `pipboyUp` turns fastest, 2.8
/// degrees in one 30 Hz key.
const MOST_PITCH_PER_TICK_DEGREES: f32 = 2.0;

/// The pitch of the model-space `camera` joint turned from `rest`, in degrees, positive up.
fn camera_pitch_degrees(camera: Mat4, rest: Mat4) -> f32 {
    let (_, rotation, _) = camera.to_scale_rotation_translation();
    let (_, rest_rotation, _) = rest.to_scale_rotation_translation();
    let forward = (rotation * rest_rotation.inverse()) * glam::Vec3::NEG_Z;
    forward.y.asin().to_degrees()
}

/// Vanilla's view follows `pipboyDown`'s camera bone back to level, overshoot included (capture
/// `game-harness_selfanim-pipboy-timing-capture.md`, segments 01-03): the view must come back to
/// where the arm leaves it, and the channel to the plain first-person field of view, before the
/// Pip-Boy counts as down and the view stops following, or the view jumps.
#[test]
#[ignore = "needs a converted installation: set OPENFO4_INSTALL_DIR"]
fn the_view_follows_the_arm_up_and_back_down_without_a_jump() {
    use crate::sim::pipboy::{PipBoyAction, PipBoyPresence};
    let install = Install::open();
    let mut arm = raised_pipboy::Arm::new(&install);
    let rest = arm.step(None).camera;
    let mut followed = Vec::new();
    let mut last_following = None;
    for step in 0..raised_pipboy::steps(6.0) {
        let action = if step == raised_pipboy::steps(1.0) {
            Some(PipBoyAction::Open)
        } else if step == raised_pipboy::steps(4.0) {
            Some(PipBoyAction::Close)
        } else {
            None
        };
        let step = arm.step(action);
        if step.presence.is_down() {
            continue;
        }
        let pitch = camera_pitch_degrees(step.camera, rest);
        followed.push(pitch);
        if step.presence == PipBoyPresence::Lowering {
            last_following = Some((pitch, step.camera_control));
        }
    }
    let (pitch, camera_control) = last_following.expect("the Pip-Boy was lowered");
    eprintln!(
        "last followed lowering step: pitch {pitch} degrees, Camera Control {camera_control}"
    );
    assert!(pitch.abs() <= LOWERED_PITCH_TOLERANCE_DEGREES, "{pitch}");
    assert!(
        camera_control.abs() <= LOWERED_CAMERA_CONTROL_TOLERANCE,
        "{camera_control}"
    );
    let steepest = followed
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max);
    assert!(
        steepest <= MOST_PITCH_PER_TICK_DEGREES,
        "{steepest} degrees in one tick"
    );
}
