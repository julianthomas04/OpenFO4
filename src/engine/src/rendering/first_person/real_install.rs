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
            let def = RigidAttachmentDef {
                path: &path,
                joint: WEAPON_JOINT,
                root_transform: part.part_to_weapon,
                skipped_nodes: &[],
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
    sim.set_pipboy_catalog(Arc::new(
        load_pipboy_catalog(&install.db).expect("Pip-Boy catalog"),
    ));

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
    use crate::anim::actor::first_person::load_first_person_animation;
    use crate::anim::pose::local_to_model;
    use crate::rendering::first_person::body::{
        BodyView, ViewAnchor, followed_camera, view_transform,
    };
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

    pub struct Raised {
        eye: Vec3,
        forward: Vec3,
        up: Vec3,
        joint_to_world: Mat4,
        surface: ScreenSurface,
    }

    impl Raised {
        pub fn pose(install: &Install) -> Self {
            let mut sim = flat_world();
            sim.set_pipboy_catalog(Arc::new(
                load_pipboy_catalog(&install.db).expect("Pip-Boy catalog"),
            ));
            let animation = load_first_person_animation(&install.assets, &install.db)
                .expect("first-person animation");
            sim.install_player_animation(Box::new(PlayerAnimation::new(
                animation.animator,
                install.db.get_weapon_keywords().expect("weapon keywords"),
            )));
            let mut sim = spawned_at(sim, SPAWN_AT);
            let skeleton = ClipLibrary::open(&install.assets, FIRST_PERSON_ASSETS_DIR)
                .expect("first-person clip index")
                .load_rig_skeleton()
                .expect("first-person skeleton");
            let camera = skeleton.index_of("Camera").expect("Camera joint");
            let view = BodyView {
                eye: sim.player_eye().expect("a placed player"),
                yaw: 0.0,
                pitch: 0.0,
            };

            let (mut local, mut model) = (Vec::new(), vec![Mat4::IDENTITY; skeleton.len()]);
            let mut anchor = ViewAnchor::default();
            let steps = |seconds: f32| (seconds / FIXED_DT).round() as usize;
            let mut resolved = None;
            for step in 0..steps(IDLE_SECONDS + OPEN_SECONDS) {
                if step == steps(IDLE_SECONDS) {
                    sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
                }
                sim.tick(FIXED_DT);
                let pose = sim.player_pose(&mut local).expect("a pose");
                local_to_model(&skeleton, pose, &mut model).expect("pose of the skeleton");
                let animated = model[usize::from(camera)];
                let leads_view = !sim.pipboy_presence().is_down();
                resolved = Some((leads_view, anchor.resolve(animated, leads_view), animated));
            }
            let (leads_view, anchor, animated) = resolved.expect("ticks");
            assert!(
                leads_view,
                "the Pip-Boy is not raised after {OPEN_SECONDS} s"
            );
            let transform = view_transform(&view, anchor);
            let pose = followed_camera(transform, animated, anchor);
            let path = full_path(&install.assets, PIPBOY_MODEL);
            let def = RigidAttachmentDef {
                path: &path,
                joint: PIPBOY_JOINT,
                root_transform: Mat4::IDENTITY,
                skipped_nodes: &PIPBOY_SKIPPED_NODES,
                node_materials: &[],
            };
            let (parsed, surface) = parse_pipboy(&skeleton, &def).expect("the Pip-Boy model");
            Self {
                eye: pose.eye,
                forward: pose.forward,
                up: pose.up,
                joint_to_world: transform * model[usize::from(parsed.joint)],
                surface,
            }
        }

        /// The window pixels of the visible glass seen with a vertical field of view of
        /// `fovy_degrees`, as (min, max).
        pub fn glass_bounds(&self, fovy_degrees: f32) -> (Pos2, Pos2) {
            let view_proj = Mat4::perspective_infinite_reverse_rh(
                fovy_degrees.to_radians(),
                WINDOW.x / WINDOW.y,
                0.5,
            ) * Mat4::look_at_rh(self.eye, self.eye + self.forward, self.up);
            let projected = self.surface.project(self.joint_to_world, view_proj, WINDOW);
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

/// What the running engine build showed of the raised Pip-Boy on STAT > STATUS at 1920 x 1080:
/// the visible glass was 260 x 208 pixels around (907, 529).
const OPENFO4_GLASS_SIZE: egui::Vec2 = egui::Vec2::new(260.0, 208.0);
const OPENFO4_GLASS_CENTRE: egui::Pos2 = egui::Pos2::new(907.0, 529.0);
/// The vertical field of view of the world camera at `fDefaultWorldFOV=70`.
const WORLD_CAMERA_VFOV_DEGREES: f32 = 43.0;
/// Pixels the check may differ from that measurement: the scan's step, the measurement's own
/// reading of the glass edge and the idle sway at the instant of the picture.
const SIZE_TOLERANCE_PX: f32 = 10.0;
const CENTRE_TOLERANCE_PX: f32 = 12.0;

#[test]
#[ignore = "needs a converted installation: set OPENFO4_INSTALL_DIR"]
fn the_raised_pipboys_glass_matches_what_the_running_build_drew_at_the_world_camera() {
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
/// first-person clip (+-100 px); its vertical field of view is `PIPBOY_MENU_VERTICAL_FOV_DEGREES`.
const VANILLA_MENU_FOCAL_PX: f32 = 4500.0;
const VANILLA_MENU_FOCAL_TOLERANCE_PX: f32 = 100.0;

#[test]
#[ignore = "needs a converted installation: set OPENFO4_INSTALL_DIR"]
fn the_raised_pipboys_glass_at_the_menu_camera_matches_the_vanilla_fit() {
    let install = Install::open();
    let raised = raised_pipboy::Raised::pose(&install);
    let focal_px =
        |fovy_degrees: f32| raised_pipboy::WINDOW.y / 2.0 / (fovy_degrees.to_radians() / 2.0).tan();
    let fovy = crate::rendering::pipboy_frame::PIPBOY_MENU_VERTICAL_FOV_DEGREES;
    assert!(
        (focal_px(fovy) - VANILLA_MENU_FOCAL_PX).abs() <= VANILLA_MENU_FOCAL_TOLERANCE_PX,
        "{} px",
        focal_px(fovy)
    );

    let (min, max) = raised.glass_bounds(fovy);
    let (size, centre) = (max - min, min + (max - min) / 2.0);
    eprintln!("raised Pip-Boy glass at the menu camera: size {size:?} centre {centre:?}");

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
