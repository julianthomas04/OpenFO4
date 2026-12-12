//! `openfo4 --bake-physics-cache`: the installer's run of the physics cache bake. It speaks the
//! stdout protocol of `src/installer/pipeline/physics_cache_protocol.cs`, reports errors on stderr
//! and never opens a window.

use std::ffi::OsString;
use std::fmt;
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Instant, UNIX_EPOCH};

use anyhow::Context;
use xxhash_rust::xxh3::xxh3_128;

use crate::assets::db::DbClient;
use crate::assets::db::collision_layers::PlayerCollisionLayers;
use crate::assets::layout::{ASSETS_DIR, collision_manifest_path};
use crate::assets::{AssetServer, install_dir_from_environment};
use crate::platform::logging;
use crate::rendering::game_settings::GameSettings;
use crate::rendering::world_streamer::{PrebakeProgress, prebake_install};
use crate::sim::bake::{BlobStats, physics_cache_dir, purge_stale_files};

pub const ARGUMENT: &str = "--bake-physics-cache";

const TOTAL_PREFIX: &str = "physics-cache: total ";
const PROGRESS_PREFIX: &str = "physics-cache: progress ";
const UP_TO_DATE_LINE: &str = "physics-cache: up to date";
const DONE_PREFIX: &str = "physics-cache: done ";
const BUILT_KEY: &str = "built";
const REUSED_KEY: &str = "reused";
const BYTES_KEY: &str = "bytes";
const SECONDS_KEY: &str = "secs";

/// Written into the physics cache directory once a bake completed; it names what the bake read.
const STAMP_FILE: &str = "bake.stamp";

pub fn is_requested(args: impl IntoIterator<Item = OsString>) -> bool {
    args.into_iter().any(|arg| arg == ARGUMENT)
}

/// Bakes the physics cache of the install `OPENFO4_INSTALL_DIR` names, else of the one beside
/// the executable.
pub fn run() -> anyhow::Result<()> {
    let install_dir = install_dir_from_environment()?;
    // A file-log failure is already printed to stderr and does not stop the bake.
    let (log_session, _file_log_failure) = logging::init(&install_dir);
    let asset_root = install_dir.join(ASSETS_DIR);
    let result = asset_root
        .to_str()
        .with_context(|| format!("the asset root {} is not UTF-8", asset_root.display()))
        .and_then(|asset_root| bake_install(asset_root, &mut std::io::stdout()));
    if let Err(error) = &result {
        tracing::error!("physics cache bake failed: {error:#}");
    }
    drop(log_session);
    result
}

/// Bakes the physics cache of the install whose assets are at `asset_root`, unless the stamp of
/// an earlier bake shows it already matches this engine and these assets. Writes the protocol
/// lines to `out`.
fn bake_install(asset_root: &str, out: &mut (impl Write + Send)) -> anyhow::Result<()> {
    purge_stale_files(asset_root);
    let db_path = AssetServer::new(asset_root.to_owned()).db_path();
    let stamp_path = physics_cache_dir(asset_root).join(STAMP_FILE);
    let stamp = InstallStamp::of(asset_root, &db_path)?.to_string();
    if read_stamp(&stamp_path)?.as_deref() == Some(stamp.as_str()) {
        return write_line(out, UP_TO_DATE_LINE);
    }
    remove_stamp(&stamp_path)?;
    let settings =
        GameSettings::load(Path::new(asset_root)).context("the game settings could not be read")?;
    let started = Instant::now();
    let out = Mutex::new(out);
    let stats = prebake_install(&db_path, asset_root, &settings, |progress| {
        let mut out = out.lock().unwrap_or_else(PoisonError::into_inner);
        write_line(&mut **out, &progress_line(progress))
    })?;
    let seconds = started.elapsed().as_secs_f64();
    std::fs::write(&stamp_path, stamp)
        .with_context(|| format!("the stamp {} could not be written", stamp_path.display()))?;
    let out = out.into_inner().unwrap_or_else(PoisonError::into_inner);
    write_line(out, &done_line(stats, seconds))
}

fn progress_line(progress: PrebakeProgress) -> String {
    match progress {
        PrebakeProgress::Total(units) => format!("{TOTAL_PREFIX}{units}"),
        PrebakeProgress::Completed(units) => format!("{PROGRESS_PREFIX}{units}"),
    }
}

fn done_line(stats: BlobStats, seconds: f64) -> String {
    format!(
        "{DONE_PREFIX}{BUILT_KEY}={} {REUSED_KEY}={} {BYTES_KEY}={} {SECONDS_KEY}={seconds:.1}",
        stats.built, stats.reused, stats.bytes_written
    )
}

/// The installer reads the lines as they come, so each is flushed.
fn write_line(out: &mut impl Write, line: &str) -> anyhow::Result<()> {
    writeln!(out, "{line}")
        .and_then(|()| out.flush())
        .context("the progress output could not be written")
}

/// `None` when no bake completed since the cache was last changed.
fn read_stamp(path: &Path) -> anyhow::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(stamp) => Ok(Some(stamp)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => {
            Err(error).with_context(|| format!("the stamp {} could not be read", path.display()))
        }
    }
}

/// Removed before a bake starts, so a bake that stops half way never counts as complete.
fn remove_stamp(path: &Path) -> anyhow::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => {
            Err(error).with_context(|| format!("the stamp {} could not be removed", path.display()))
        }
    }
}

/// Everything the blob keys of a bake depend on: the engine that computed them, the database and
/// collision manifest it read, and the player layer table the static shapes are filtered by.
struct InstallStamp {
    engine: u128,
    database: FileVersion,
    collision_manifest: FileVersion,
    player_layers: u64,
}

impl InstallStamp {
    fn of(asset_root: &str, db_path: &str) -> anyhow::Result<Self> {
        let engine_path = std::env::current_exe().context("the engine executable is unknown")?;
        let engine = std::fs::read(&engine_path).with_context(|| {
            format!(
                "the engine executable {} could not be read",
                engine_path.display()
            )
        })?;
        let db = DbClient::new(db_path).context("the database could not be opened")?;
        // The streamer falls back alike (and logs why), so this is the table the keys use.
        let player_layers = db
            .get_player_collision_layers()
            .unwrap_or_else(|_| PlayerCollisionLayers::all_solid());
        Ok(Self {
            engine: xxh3_128(&engine),
            database: FileVersion::of(Path::new(db_path))?,
            collision_manifest: FileVersion::of(Path::new(&collision_manifest_path(asset_root)))?,
            player_layers: player_layers.fingerprint(),
        })
    }
}

impl fmt::Display for InstallStamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "engine {:032x}", self.engine)?;
        writeln!(f, "database {}", self.database)?;
        writeln!(f, "collision_manifest {}", self.collision_manifest)?;
        writeln!(f, "player_layers {:016x}", self.player_layers)
    }
}

/// A file's size and modification time: the installer rewrites both files whole.
struct FileVersion {
    len: u64,
    modified_nanos: u128,
}

impl FileVersion {
    fn of(path: &Path) -> anyhow::Result<Self> {
        let metadata = std::fs::metadata(path)
            .with_context(|| format!("{} could not be read", path.display()))?;
        let modified = metadata
            .modified()
            .with_context(|| format!("{} has no modification time", path.display()))?;
        Ok(Self {
            len: metadata.len(),
            modified_nanos: modified
                .duration_since(UNIX_EPOCH)
                .with_context(|| format!("{} was modified before 1970", path.display()))?
                .as_nanos(),
        })
    }
}

impl fmt::Display for FileVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.len, self.modified_nanos)
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::assets::INSTALL_DIR_VAR;
    use crate::assets::layout::data_dir;
    use crate::installer_source;
    use crate::rendering::world_streamer::test_install::{PLAYER_LAYERS, TestInstall};

    const INSTALLER_PROTOCOL: &str =
        include_str!("../../installer/pipeline/physics_cache_protocol.cs");

    /// An interior holding one rock.
    fn install() -> TestInstall {
        TestInstall::new(
            &format!(
                "{PLAYER_LAYERS}
                INSERT INTO cells (form_key, is_interior) VALUES ('000012:T.esm', 1);
                INSERT INTO statics (form_key, model_path) VALUES ('000100:T.esm', 'rock.nif');
                INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
                        position_x, position_y, position_z, rotation_x, rotation_y, rotation_z,
                        scale) VALUES
                    ('000400:T.esm', '000012:T.esm', '000100:T.esm', 'PlacedObject', 0, 0, 0, 0, 0, 0, 1.0);"
            ),
            &[("rock.nif", false)],
        )
    }

    fn baked(install: &TestInstall) -> anyhow::Result<String> {
        let mut out = Vec::new();
        bake_install(install.asset_root(), &mut out)?;
        Ok(String::from_utf8(out).unwrap())
    }

    fn stamp_path(install: &TestInstall) -> std::path::PathBuf {
        physics_cache_dir(install.asset_root()).join(STAMP_FILE)
    }

    fn touch(path: &Path, modified: SystemTime) {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
    }

    #[test]
    fn the_protocol_is_the_installers() {
        for (name, value) in [
            ("Argument", ARGUMENT),
            ("InstallDirVariable", INSTALL_DIR_VAR),
            ("TotalPrefix", TOTAL_PREFIX),
            ("ProgressPrefix", PROGRESS_PREFIX),
            ("UpToDateLine", UP_TO_DATE_LINE),
            ("DonePrefix", DONE_PREFIX),
            ("BuiltKey", BUILT_KEY),
            ("ReusedKey", REUSED_KEY),
            ("BytesKey", BYTES_KEY),
            ("SecondsKey", SECONDS_KEY),
        ] {
            assert_eq!(
                installer_source::constant(INSTALLER_PROTOCOL, name),
                value,
                "{name}"
            );
        }
    }

    #[test]
    fn the_bake_is_requested_by_its_argument_anywhere_on_the_command_line() {
        let args = |args: &[&str]| args.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(is_requested(args(&["openfo4.exe", "--headless", ARGUMENT])));
        assert!(!is_requested(args(&["openfo4.exe", "--headless"])));
    }

    #[test]
    fn a_first_bake_reports_its_units_and_what_it_built() {
        let install = install();
        let output = baked(&install).unwrap();
        let lines: Vec<&str> = output.lines().collect();
        assert_eq!(
            lines[..3],
            [
                "physics-cache: total 2",
                "physics-cache: progress 1",
                "physics-cache: progress 2"
            ]
        );
        let done = lines[3]
            .strip_prefix("physics-cache: done built=1 reused=0 bytes=")
            .unwrap();
        let (bytes, seconds) = done.split_once(" secs=").unwrap();
        assert!(bytes.parse::<u64>().unwrap() > 0);
        assert!(seconds.parse::<f64>().unwrap() >= 0.0);
        assert_eq!(lines.len(), 4);
    }

    #[test]
    fn a_bake_over_an_unchanged_install_is_up_to_date() {
        let install = install();
        baked(&install).unwrap();
        assert_eq!(baked(&install).unwrap(), "physics-cache: up to date\n");
    }

    #[test]
    fn a_changed_database_bakes_again_reusing_the_blobs() {
        let install = install();
        baked(&install).unwrap();
        touch(
            Path::new(&install.db_path()),
            SystemTime::now() + Duration::from_secs(60),
        );
        let output = baked(&install).unwrap();
        assert!(
            output.contains("physics-cache: done built=0 reused=1 bytes=0 "),
            "{output}"
        );
    }

    #[test]
    fn a_failed_bake_leaves_no_stamp() {
        let install = install();
        baked(&install).unwrap();
        touch(
            Path::new(&install.db_path()),
            SystemTime::now() + Duration::from_secs(60),
        );
        std::fs::remove_file(Path::new(&data_dir(install.asset_root())).join("Fallout4Prefs.ini"))
            .unwrap();
        assert!(baked(&install).is_err());
        assert!(!stamp_path(&install).exists());
    }

    #[test]
    fn a_bake_sweeps_the_stale_temp_files_of_a_crashed_writer() {
        let install = install();
        let cache_dir = physics_cache_dir(install.asset_root());
        std::fs::create_dir_all(&cache_dir).unwrap();
        let stale = cache_dir.join("0123.colbin.99.0.tmp");
        std::fs::write(&stale, b"half a blob").unwrap();
        touch(&stale, SystemTime::now() - Duration::from_secs(3600));
        baked(&install).unwrap();
        assert!(!stale.exists());
    }
}
