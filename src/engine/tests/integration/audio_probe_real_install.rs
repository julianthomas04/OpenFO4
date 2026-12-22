//! What the start-up probe of the sound files costs on a converted installation: the time to build
//! the footstep, item and weather sound tables as start-up does, next to the old existence check
//! over the same files, and checks what the probe found.
//!
//! Ignored by default (needs an installation converted with the sound tables and audio). Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --release --test integration audio_probe_real_install -- --ignored --nocapture`.
//! The test prints two passes: the second one finds the files in the operating system's cache.

use crate::common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use openfo4::assets::db::DbClient;
use openfo4::assets::layout::audio_dir;
use openfo4::audio::footsteps::{Footsteps, resolve::reachable_sounds as footstep_sounds};
use openfo4::audio::item_sounds::ItemSounds;
use openfo4::audio::sound_resolve::{SoundFiles, descriptor_file_keys, reachable_sounds};
use openfo4::audio::weather::{WeatherSoundTable, load_weather_audio};
use openfo4::game_flow::spawn_locations::COMMONWEALTH;
use openfo4::rendering::weather::WeatherLibrary;

const SEED: u64 = 1;
const PASSES: usize = 2;

fn database_path() -> String {
    common::database_path().to_str().unwrap().to_string()
}

fn audio_folder() -> PathBuf {
    PathBuf::from(audio_dir(common::asset_root().to_str().unwrap()))
}

fn timed<T>(work: impl FnOnce() -> T) -> (T, Duration) {
    let start = Instant::now();
    let value = work();
    (value, start.elapsed())
}

fn exists_all(audio: &Path, keys: &BTreeSet<String>) -> usize {
    keys.iter()
        .filter(|key| audio.join(key).try_exists().unwrap())
        .count()
}

/// Every file is absent or states one or two channels, a sample rate and a length.
fn assert_probed(label: &str, files: &SoundFiles, keys: &BTreeSet<String>) {
    let mut present = 0;
    for key in keys.iter().filter(|key| !files.is_missing(key)) {
        let info = files
            .info(key)
            .unwrap_or_else(|| panic!("{label} {key} was not probed"));
        assert!(
            (1..=2).contains(&info.channels) && info.sample_rate > 0 && info.frames > 0,
            "{label} {key}: {info:?}"
        );
        present += 1;
    }
    assert!(present > 0, "{label} has no present file");
}
fn weather_table(db: &DbClient) -> WeatherSoundTable {
    let library = WeatherLibrary::load(db, COMMONWEALTH).unwrap();
    WeatherSoundTable::new(
        library
            .weathers()
            .iter()
            .map(|weather| weather.sounds.clone())
            .collect(),
    )
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn the_start_up_probe_of_the_sound_files_is_timed() {
    let db = DbClient::new(&database_path()).unwrap();
    let audio = audio_folder();
    let footstep_catalog = db.get_footstep_catalog().unwrap();
    let item_catalog = db.get_item_sound_catalog().unwrap();
    let table = weather_table(&db);
    let weather_catalog = db
        .get_weather_sound_catalog(table.descriptors().into_iter().map(String::from))
        .unwrap();

    let footstep_keys: BTreeSet<String> = footstep_sounds(&footstep_catalog)
        .unwrap()
        .into_iter()
        .flat_map(|sound| sound.file_keys)
        .collect();
    let item_keys: BTreeSet<String> = item_catalog
        .sounds
        .descriptors
        .values()
        .flat_map(|descriptor| descriptor_file_keys(descriptor).unwrap())
        .collect();
    let weather_keys: BTreeSet<String> = reachable_sounds(&weather_catalog, table.descriptors())
        .unwrap()
        .into_iter()
        .flat_map(|sound| sound.file_keys)
        .collect();
    let union: BTreeSet<String> = [&footstep_keys, &item_keys, &weather_keys]
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    println!(
        "files reached: footsteps {}, items {}, weather {}, sum {}, distinct {}",
        footstep_keys.len(),
        item_keys.len(),
        weather_keys.len(),
        footstep_keys.len() + item_keys.len() + weather_keys.len(),
        union.len()
    );

    for pass in 1..=PASSES {
        let (footsteps, footsteps_time) =
            timed(|| Footsteps::new(db.get_footstep_catalog().unwrap(), &audio, SEED).unwrap());
        let (items, items_time) =
            timed(|| ItemSounds::new(db.get_item_sound_catalog().unwrap(), &audio, SEED).unwrap());
        let (weather, weather_time) =
            timed(|| load_weather_audio(&database_path(), weather_table(&db), &audio).unwrap());
        let (_, exists_time) = timed(|| exists_all(&audio, &union));
        println!(
            "pass {pass}: footsteps {footsteps_time:?}, items {items_time:?}, weather {weather_time:?} \
             (sum {:?}); exists over the distinct files {exists_time:?};",
            footsteps_time + items_time + weather_time
        );
        if pass == PASSES {
            assert_probed("footstep sound", footsteps.sound_files(), &footstep_keys);
            assert_probed("item sound", items.sound_files(), &item_keys);
            assert_probed("weather sound", weather.sound_files(), &weather_keys);
        }
    }
}
