//! The game INIs the installer copied into a real installation carry every setting the engine
//! needs, so the engine starts. Ignored by default (needs an installation). Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --test integration ini_real_install -- --ignored`.

use crate::common;

use openfo4::rendering::game_settings::GameSettings;

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn the_installed_game_inis_carry_every_setting_the_engine_reads() {
    if let Err(error) = GameSettings::load(&common::asset_root()) {
        panic!("{error}");
    }
}
