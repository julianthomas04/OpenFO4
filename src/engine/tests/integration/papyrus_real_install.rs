//! Every compiled Papyrus script the installer put into a real installation parses.
//!
//! Ignored by default (needs an installation whose `assets/scripts` folder holds the `.pex`
//! files). Run with `OPENFO4_INSTALL_DIR=<install> cargo test --test integration
//! papyrus_real_install -- --ignored --nocapture`; the test prints the statistics of the scripts it
//! read.

use crate::common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use openfo4::assets::layout::SCRIPTS_DIR;
use openfo4::papyrus::{Opcode, PexFile, PropertyError, parse_properties};

#[derive(Default)]
struct Statistics {
    files: usize,
    failures: Vec<String>,
    versions: BTreeMap<(u8, u8, u16), usize>,
    objects: usize,
    functions: usize,
    native_functions: usize,
    instructions: usize,
    opcodes: BTreeMap<u8, usize>,
}

impl Statistics {
    fn record(&mut self, file: &PexFile) {
        let header = &file.header;
        *self
            .versions
            .entry((header.major, header.minor, header.game_id))
            .or_default() += 1;
        self.objects += file.objects.len();
        for function in file.functions() {
            self.functions += 1;
            self.native_functions += usize::from(function.is_native);
            self.instructions += function.instructions.len();
            for instruction in &function.instructions {
                *self.opcodes.entry(instruction.opcode.byte()).or_default() += 1;
            }
        }
    }

    fn print(&self) {
        println!("files: {}", self.files);
        println!("parse failures: {}", self.failures.len());
        for failure in &self.failures {
            println!("  {failure}");
        }
        for ((major, minor, game_id), count) in &self.versions {
            println!("version {major}.{minor} game id {game_id}: {count} files");
        }
        println!("objects: {}", self.objects);
        println!("functions: {}", self.functions);
        println!("native-flagged functions: {}", self.native_functions);
        println!("instructions: {}", self.instructions);
        println!("opcode histogram:");
        for opcode in Opcode::all() {
            let count = self.opcodes.get(&opcode.byte()).copied().unwrap_or(0);
            println!("  {:>2} {:<20} {count}", opcode.byte(), opcode.mnemonic());
        }
        let unseen: Vec<_> = Opcode::all()
            .filter(|opcode| !self.opcodes.contains_key(&opcode.byte()))
            .map(Opcode::mnemonic)
            .collect();
        println!("opcodes never seen: {unseen:?}");
    }
}

fn pex_files(folder: &Path, found: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(folder).unwrap_or_else(|e| panic!("read {}: {e}", folder.display()));
    for entry in entries {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            pex_files(&path, found);
        } else if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("pex"))
        {
            found.push(path);
        }
    }
}

#[test]
#[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
fn every_installed_script_parses() {
    let folder = common::asset_root().join(SCRIPTS_DIR);
    assert!(folder.is_dir(), "{} is missing", folder.display());
    let mut paths = Vec::new();
    pex_files(&folder, &mut paths);
    paths.sort();

    let mut statistics = Statistics::default();
    for path in &paths {
        statistics.files += 1;
        let bytes = fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        match PexFile::parse(&bytes) {
            Ok(file) => statistics.record(&file),
            Err(error) => statistics
                .failures
                .push(format!("{}: {error}", path.display())),
        }
    }
    statistics.print();

    assert!(
        statistics.files > 0,
        "{} holds no .pex file",
        folder.display()
    );
    assert!(
        statistics.failures.is_empty(),
        "{} of {} scripts failed to parse",
        statistics.failures.len(),
        statistics.files
    );
}

/// The failure of one property list, with the indexes in its path left out, so rows that fail
/// the same way count together.
fn failure_reason(error: &PropertyError) -> String {
    match error {
        PropertyError::Json(_) => "not valid JSON".to_owned(),
        PropertyError::Shape { problem, .. } => problem.clone(),
    }
}

#[test]
#[ignore = "needs a converted installation with the script tables (OPENFO4_INSTALL_DIR)"]
fn every_installed_property_list_parses() {
    let db = rusqlite::Connection::open_with_flags(
        common::database_path(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open the database");
    let mut statement = db
        .prepare("SELECT properties FROM script_attachments")
        .expect("the database has the script tables");
    let mut rows = statement.query([]).unwrap();
    let mut total = 0usize;
    let mut failures: BTreeMap<String, usize> = BTreeMap::new();
    while let Some(row) = rows.next().unwrap() {
        total += 1;
        let json: String = row.get(0).unwrap();
        if let Err(error) = parse_properties(&json) {
            *failures.entry(failure_reason(&error)).or_default() += 1;
        }
    }
    let failed: usize = failures.values().sum();
    println!("property lists: {total}, failed: {failed}");
    for (reason, count) in &failures {
        println!("  {count:>6} {reason}");
    }

    assert!(total > 0, "script_attachments is empty");
    assert_eq!(failed, 0, "{failed} of {total} property lists failed");
}
