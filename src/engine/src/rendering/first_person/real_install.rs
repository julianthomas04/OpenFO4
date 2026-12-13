//! The first-person body, hands and Pip-Boy read from a converted installation the way startup
//! reads them, without a GPU. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib first_person::real_install -- --ignored --nocapture`.

use std::path::Path;

use super::body::{DEFAULT_OUTFIT, THIRD_PERSON_SKELETON};
use super::player::{PIPBOY_JOINT, PIPBOY_MODEL, PIPBOY_SKIPPED_NODES, full_path, parse_pipboy};
use crate::anim::character_assets::FIRST_PERSON_ASSETS_DIR;
use crate::anim::clip_library::ClipLibrary;
use crate::assets::{AssetRootEnv, resolve_asset_root};
use crate::rendering::skinning::rig::{RigAssets, RigidAttachmentDef};

#[test]
#[ignore = "needs a converted installation: set OPENFO4_INSTALL_DIR"]
fn the_first_person_body_hands_and_pipboy_load_from_the_installation() {
    let assets = resolve_asset_root(
        &AssetRootEnv::from_process(),
        Path::new(env!("CARGO_MANIFEST_DIR")),
    )
    .expect("set OPENFO4_INSTALL_DIR to a converted installation");
    let assets = assets.to_str().expect("UTF-8 install path");
    let skeleton_path = ClipLibrary::open(assets, FIRST_PERSON_ASSETS_DIR)
        .expect("first-person clip index")
        .skeleton_path()
        .to_owned();
    let bodies: Vec<String> = DEFAULT_OUTFIT
        .iter()
        .map(|path| full_path(assets, path))
        .collect();

    let rig = RigAssets::parse(
        &skeleton_path,
        &full_path(assets, THIRD_PERSON_SKELETON),
        &bodies,
    )
    .unwrap_or_else(|error| panic!("first-person body: {error}"));

    let pipboy_path = full_path(assets, PIPBOY_MODEL);
    let def = RigidAttachmentDef {
        path: &pipboy_path,
        joint: PIPBOY_JOINT,
        skipped_nodes: &PIPBOY_SKIPPED_NODES,
        node_materials: &[],
    };
    parse_pipboy(&rig.skeleton, &def).unwrap_or_else(|error| panic!("{error}"));
}
