//! The first-person body, hands and Pip-Boy read from a converted installation the way startup
//! reads them, without a GPU. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib first_person::real_install -- --ignored --nocapture`.

use std::path::Path;

use super::body::THIRD_PERSON_SKELETON;
use super::outfit::body_paths;
use super::player::{PIPBOY_JOINT, PIPBOY_MODEL, PIPBOY_SKIPPED_NODES, full_path, parse_pipboy};
use crate::anim::actor::first_person::PLAYER_RACE;
use crate::anim::character_assets::FIRST_PERSON_ASSETS_DIR;
use crate::anim::clip_library::ClipLibrary;
use crate::assets::db::DbClient;
use crate::assets::db::test_support::{installed_database, installed_database_path};
use crate::assets::first_person_outfit::OutfitResolver;
use crate::assets::{AssetRootEnv, resolve_asset_root};
use crate::rendering::skinning::rig::{RigAssets, RigidAttachmentDef};
use crate::sim::pipboy::character::Sex;

const LEATHER_LEFT_ARM: &str = "Armor_Leather_ArmLeft";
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
