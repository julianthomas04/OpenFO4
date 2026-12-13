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
        let skeleton_path = ClipLibrary::open(&self.assets, FIRST_PERSON_ASSETS_DIR)
            .expect("first-person clip index")
            .skeleton_path()
            .to_owned();
        RigAssets::parse(
            &skeleton_path,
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
