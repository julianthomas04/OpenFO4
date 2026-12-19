//! Against the converted install: `OPENFO4_INSTALL_DIR=<install> cargo test --lib
//! animation_sounds::real_install -- --ignored`.

use super::tests::Sounds;
use super::*;
use crate::assets::db::test_support::installed_database;
use crate::assets::layout::audio_dir;
use crate::assets::{AssetRootEnv, resolve_asset_root};
use crate::audio::lazy_resolver::LazySoundResolver;
use std::path::PathBuf;

const TEN_MM: &str = "004822:Fallout4.esm";

fn installed_sounds() -> (Sounds, crate::assets::db::DbClient) {
    let root = resolve_asset_root(
        &AssetRootEnv::from_process(),
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
    )
    .expect("set OPENFO4_INSTALL_DIR to a converted installation");
    let db = installed_database();
    let catalog = db.get_animation_sound_catalog().expect("sound catalog");
    let resolver = LazySoundResolver::new(
        catalog,
        PathBuf::from(audio_dir(root.to_str().expect("UTF-8 install path"))),
        1,
    );
    let sounds = Sounds {
        resolver,
        animation: AnimationSounds::default(),
    };
    (sounds, db)
}

#[test]
#[ignore = "needs the converted sound tables and audio files in the install"]
fn the_sprint_shake_sound_whose_model_has_no_speaker_matrix_plays() {
    let (mut sounds, _) = installed_sounds();
    let name = "WPNSprintShakePistolA";
    assert_ne!(sounds.try_sound(name).expect(name), []);
}

#[test]
#[ignore = "needs the converted sound tables and audio files in the install"]
fn the_ten_mm_names_its_equip_and_unequip_sounds_and_every_weapons_sounds_play() {
    let (mut sounds, db) = installed_sounds();
    let named = db.get_weapon_equip_sounds().expect("weapon equip sounds");
    let ten_mm = &named[TEN_MM];
    assert_eq!(ten_mm.equip.as_deref(), Some("WPNPistol10mmEquipUp"));
    assert_eq!(ten_mm.unequip.as_deref(), Some("WPNEquipDown"));
    let mut failures = Vec::new();
    for name in named
        .values()
        .flat_map(|s| [&s.equip, &s.unequip])
        .flatten()
    {
        if let Err(error) = sounds.try_sound(name) {
            failures.push(format!("{name}: {error}"));
        }
    }
    failures.sort();
    failures.dedup();
    assert_eq!(failures, Vec::<String>::new());
}
