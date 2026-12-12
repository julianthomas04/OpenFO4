//! First-person self-animation checked end to end against a converted installation: the behavior
//! graphs, the race's subgraph data and the clip packs together. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_self_animation -- --ignored --nocapture`.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use super::behavior::format::{BehaviorFile, CharacterFile};
use super::behavior::{
    AnimOutput, BehaviorInstance, BehaviorResolver, CompiledBehavior, GraphReport, Issue, Value,
    compile,
};
use super::character_assets::FIRST_PERSON_ASSETS_DIR;
use super::clip_library::ClipLibrary;
use super::skeleton::Skeleton;
use super::subgraphs::{
    AnimPathResolver, ClipCatalog, Perspective, Situation, Subgraph, SubgraphSelector,
};
use crate::assets::db::DbClient;
use crate::assets::db::test_support::installed_database;
use crate::assets::{AssetRootEnv, resolve_asset_root};

const PLAYER_RACE: &str = "HumanRace";
const WEAPON_EDITOR_ID: &str = "10mm";
const UNIT_ANIMATIONS: &str = r"Actors\Character\_1stPerson\Animations";
const UNIT_DIR: &str = "meshes/Actors/Character/_1stPerson";
const CHARACTER_FILE: &str = "Characters/FirstPerson.character.json";
const ROOT_BEHAVIOR_FILE: &str = "Behaviors/RootBehavior.behavior.json";
const BEHAVIOR_SUFFIX: &str = ".behavior.json";

const SPEED_VARIABLE: &str = "FirstPersonSpeedSmoothed";
const MOVING_SYNC_VARIABLE: &str = "iSyncIdleLocomotion";
const MOVE_START_EVENT: &str = "moveStart";
const RUNNING_SPEED: f32 = 200.0;
const PIPBOY_OPEN_EVENT: &str = "g_pipboyOpen";
const PIPBOY_OPENED_EVENT: &str = "pipboyOpened";
const FOOT_LEFT: &str = "FootLeft";
const FOOT_RIGHT: &str = "FootRight";

const TICK_SECONDS: f32 = 1.0 / 60.0;
const WALK_SECONDS: f32 = 5.0;
const PIPBOY_SECONDS: f32 = 3.0;
const MIN_FOOTSTEPS: usize = 4;

/// Loads behavior files from the install by the raw names the graphs and the race data use, and
/// remembers every name that was asked for.
struct FileBehaviors {
    dir: PathBuf,
    loaded: HashMap<String, Arc<BehaviorFile>>,
    requested: Vec<String>,
    missing: Vec<String>,
}

impl FileBehaviors {
    fn new(assets: &str) -> Self {
        Self {
            dir: PathBuf::from(assets).join(UNIT_DIR).join("Behaviors"),
            loaded: HashMap::new(),
            requested: Vec::new(),
            missing: Vec::new(),
        }
    }

    fn read(&self, stem: &str) -> Result<BehaviorFile, String> {
        let path = self.dir.join(format!("{stem}{BEHAVIOR_SUFFIX}"));
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{path:?}: {e}"))?;
        serde_json::from_str(&text).map_err(|e| format!("{path:?}: {e}"))
    }
}

fn behavior_stem(raw_name: &str) -> &str {
    let file = raw_name.rsplit(['\\', '/']).next().unwrap_or(raw_name);
    file.rsplit_once('.').map_or(file, |(stem, _)| stem)
}

impl BehaviorResolver for FileBehaviors {
    fn behavior(&mut self, raw_behavior_name: &str) -> Option<Arc<BehaviorFile>> {
        self.requested.push(raw_behavior_name.to_owned());
        let stem = behavior_stem(raw_behavior_name).to_owned();
        if let Some(file) = self.loaded.get(&stem) {
            return Some(Arc::clone(file));
        }
        match self.read(&stem) {
            Ok(file) => {
                let file = Arc::new(file);
                self.loaded.insert(stem, Arc::clone(&file));
                Some(file)
            }
            Err(error) => {
                eprintln!("behavior {raw_behavior_name:?} not loadable: {error}");
                self.missing.push(raw_behavior_name.to_owned());
                None
            }
        }
    }
}

struct Install {
    assets: String,
    db: DbClient,
}

impl Install {
    fn open() -> Self {
        let assets = resolve_asset_root(
            &AssetRootEnv::from_process(),
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
        )
        .expect("set OPENFO4_INSTALL_DIR to a converted installation");
        Self {
            assets: assets.to_str().expect("UTF-8 install path").to_owned(),
            db: installed_database(),
        }
    }

    fn skeleton(&self) -> Skeleton {
        ClipLibrary::open(&self.assets, FIRST_PERSON_ASSETS_DIR)
            .expect("first-person clip index")
            .load_skeleton()
            .expect("first-person skeleton")
    }

    fn catalog(&self) -> ClipCatalog {
        let library = ClipLibrary::open(&self.assets, FIRST_PERSON_ASSETS_DIR)
            .expect("first-person clip index");
        ClipCatalog::new(library, Arc::new(self.skeleton()), UNIT_ANIMATIONS)
    }

    fn read_json<T: serde::de::DeserializeOwned>(&self, relative: &str) -> T {
        let path = PathBuf::from(&self.assets).join(UNIT_DIR).join(relative);
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path:?}: {e}"))
    }

    fn selector(&self) -> SubgraphSelector {
        let race = self
            .db
            .get_race_form_key(PLAYER_RACE)
            .expect("race lookup")
            .unwrap_or_else(|| panic!("race {PLAYER_RACE} is not in the database"));
        SubgraphSelector::load(&self.db, &race).expect("subgraphs of the player race")
    }

    fn weapon_keywords(&self) -> Vec<String> {
        let items = self.db.get_items().expect("items");
        let weapon = items
            .iter()
            .find(|item| {
                item.editor_id.as_deref() == Some(WEAPON_EDITOR_ID) && item.weapon.is_some()
            })
            .unwrap_or_else(|| panic!("weapon {WEAPON_EDITOR_ID} is not in the database"));
        weapon.keywords.clone().expect("the weapon stores keywords")
    }
}

fn compile_root(
    install: &Install,
    behaviors: &mut FileBehaviors,
) -> (Arc<CompiledBehavior>, GraphReport) {
    let root: BehaviorFile = install.read_json(ROOT_BEHAVIOR_FILE);
    let character: CharacterFile = install.read_json(CHARACTER_FILE);
    let compiled = compile(
        &root,
        Some(&character),
        None,
        &install.skeleton(),
        behaviors,
    )
    .unwrap_or_else(|e| panic!("the first-person root does not compile: {e}"));
    let report = compiled.report().clone();
    (Arc::new(compiled), report)
}

/// Entries grouped by issue kind with their count and the first entry as an example.
fn summarize(report: &GraphReport) -> BTreeMap<String, (usize, String)> {
    let mut groups: BTreeMap<String, (usize, String)> = BTreeMap::new();
    for entry in report.entries() {
        let key = match &entry.issue {
            Issue::UnsupportedClass { class }
            | Issue::OpaqueNode { class }
            | Issue::PoseRefinementSkipped { class } => {
                format!("{} [{class}]", variant(&entry.issue))
            }
            Issue::IgnoredFeature { feature } => format!("IgnoredFeature [{feature}]"),
            other => variant(other),
        };
        groups
            .entry(key)
            .or_insert_with(|| (0, entry.to_string()))
            .0 += 1;
    }
    groups
}

fn variant(issue: &Issue) -> String {
    let debug = format!("{issue:?}");
    debug
        .split([' ', '{', '('])
        .next()
        .unwrap_or_default()
        .to_owned()
}

fn print_report(title: &str, report: &GraphReport) {
    eprintln!("{title}: {} entries", report.entries().len());
    for (key, (count, example)) in summarize(report) {
        eprintln!("  {count:>4}  {key}  e.g. {example}");
    }
}

fn unresolved_clips(report: &GraphReport) -> Vec<String> {
    report
        .entries()
        .iter()
        .filter_map(|entry| match &entry.issue {
            Issue::UnresolvedClip { animation } => Some(animation.clone()),
            Issue::ClipSkeletonMismatch { animation, .. } => {
                Some(format!("{animation} (skeleton)"))
            }
            _ => None,
        })
        .collect()
}

/// A first-person root instance with `subgraph` swapped in, and the report of the swap.
struct Player {
    instance: BehaviorInstance,
    swap_report: GraphReport,
    catalog: ClipCatalog,
}

fn player_with(install: &Install, subgraph: &Subgraph) -> Player {
    let mut behaviors = FileBehaviors::new(&install.assets);
    let (root, _) = compile_root(install, &mut behaviors);
    let mut catalog = install.catalog();
    let mut instance = BehaviorInstance::new(root, &mut AnimPathResolver::new(&mut catalog, &[]));
    let swap_report = instance
        .swap_graph(
            &subgraph.behavior_graph,
            &mut behaviors,
            &mut AnimPathResolver::new(&mut catalog, &subgraph.anim_paths),
        )
        .unwrap_or_else(|e| panic!("swap to {}: {e}", subgraph.behavior_graph));
    Player {
        instance,
        swap_report,
        catalog,
    }
}

impl Player {
    fn tick(&mut self, writes: &[(&str, Value)], events: &[&str]) -> AnimOutput {
        let names = self.instance.names();
        let writes: Vec<_> = writes
            .iter()
            .map(|(name, value)| {
                let id = names
                    .variable_id(name)
                    .unwrap_or_else(|| panic!("variable {name} is not declared"));
                (id, *value)
            })
            .collect();
        let events: Vec<_> = events
            .iter()
            .map(|name| {
                names
                    .event_id(name)
                    .unwrap_or_else(|| panic!("event {name} is not declared"))
            })
            .collect();
        self.instance
            .tick(TICK_SECONDS, &writes, &events)
            .expect("variable writes of the right kind")
    }
}

fn first_person<'a>(
    selector: &'a SubgraphSelector,
    situation: Situation<'_>,
    what: &str,
) -> &'a Subgraph {
    selector
        .select(Perspective::First, situation, &[])
        .unwrap_or_else(|| panic!("no first-person subgraph for {what}"))
}

/// Behavior of the selected subgraph per situation: unarmed, the 10mm pistol, the Pip-Boy.
fn selected_subgraphs<'a>(
    selector: &'a SubgraphSelector,
    weapon_keywords: &'a [String],
) -> Vec<(&'static str, &'a Subgraph)> {
    vec![
        (
            "unarmed",
            first_person(selector, Situation::Unarmed, "unarmed"),
        ),
        (
            "10mm",
            first_person(
                selector,
                Situation::Weapon {
                    keywords: weapon_keywords,
                },
                "the 10mm pistol",
            ),
        ),
        (
            "pipboy",
            first_person(selector, Situation::Pipboy, "the Pip-Boy"),
        ),
    ]
}

fn foot_marks(output: &AnimOutput) -> Vec<&str> {
    output
        .annotations
        .iter()
        .map(|annotation| annotation.text.as_str())
        .filter(|text| *text == FOOT_LEFT || *text == FOOT_RIGHT)
        .collect()
}

/// Ticks the player for [`WALK_SECONDS`] at `speed`, announcing the start of movement the way the
/// actor layer does (the sync variable and `moveStart`), and returns each footstep with its time.
fn walk(player: &mut Player, speed: f32) -> Vec<(f32, String)> {
    let moving = speed > 0.0;
    let mut marks = Vec::new();
    let frames = (WALK_SECONDS / TICK_SECONDS).round() as usize;
    for frame in 0..frames {
        let writes = [
            (SPEED_VARIABLE, Value::Real(speed)),
            (MOVING_SYNC_VARIABLE, Value::Int(i32::from(moving))),
        ];
        let events: &[&str] = if moving && frame == 0 {
            &[MOVE_START_EVENT]
        } else {
            &[]
        };
        let output = player.tick(&writes, events);
        let time = (frame + 1) as f32 * TICK_SECONDS;
        marks.extend(
            foot_marks(&output)
                .into_iter()
                .map(|text| (time, text.to_owned())),
        );
    }
    marks
}

#[test]
#[ignore = "needs the converted first-person behaviors in the install"]
fn the_first_person_behaviors_parse_and_the_root_compiles_with_everything_it_references() {
    let install = Install::open();
    let dir = PathBuf::from(&install.assets)
        .join(UNIT_DIR)
        .join("Behaviors");
    let mut parsed = 0;
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if !path.to_string_lossy().ends_with(BEHAVIOR_SUFFIX) {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        serde_json::from_str::<BehaviorFile>(&text)
            .unwrap_or_else(|e| panic!("{path:?} does not parse: {e}"));
        parsed += 1;
    }
    assert!(parsed > 0, "no behavior files in {dir:?}");

    let mut behaviors = FileBehaviors::new(&install.assets);
    let (root, report) = compile_root(&install, &mut behaviors);
    let mut referenced: Vec<_> = behaviors.loaded.keys().cloned().collect();
    referenced.sort();
    eprintln!(
        "parsed {parsed} behavior files; the root compiled ({} joints) with {} referenced graphs: {referenced:?}",
        root.joint_count(),
        referenced.len()
    );
    print_report("root graph report", &report);
    assert!(
        behaviors.missing.is_empty(),
        "referenced behaviors that did not load: {:?}",
        behaviors.missing
    );
}

#[test]
#[ignore = "needs the converted subgraph data in the install"]
fn the_player_race_has_first_person_subgraphs_for_unarmed_pipboy_and_the_pistol() {
    let install = Install::open();
    let selector = install.selector();
    let keywords = install.weapon_keywords();
    eprintln!("{WEAPON_EDITOR_ID} has {} keywords", keywords.len());
    for (what, subgraph) in selected_subgraphs(&selector, &keywords) {
        eprintln!(
            "{what}: #{} {} ({} anim paths)",
            subgraph.ordinal,
            subgraph.behavior_graph,
            subgraph.anim_paths.len()
        );
    }
}

#[test]
#[ignore = "needs the converted first-person clips and subgraph data in the install"]
fn every_clip_of_the_selected_subgraphs_resolves() {
    let install = Install::open();
    let selector = install.selector();
    let keywords = install.weapon_keywords();
    let mut failures = Vec::new();
    for (what, subgraph) in selected_subgraphs(&selector, &keywords) {
        let player = player_with(&install, subgraph);
        let unresolved = unresolved_clips(&player.swap_report);
        eprintln!(
            "{what} ({}): {} unresolved clips, {} catalog failures",
            subgraph.behavior_graph,
            unresolved.len(),
            player.catalog.failures().len()
        );
        print_report(&format!("{what} swap report"), &player.swap_report);
        for clip in &unresolved {
            eprintln!("  unresolved: {clip}");
        }
        for failure in player.catalog.failures() {
            eprintln!("  catalog failure: {} ({})", failure.clip, failure.reason);
        }
        if !unresolved.is_empty() {
            failures.push(format!("{what}: {unresolved:?}"));
        }
    }
    assert!(failures.is_empty(), "unresolved clips: {failures:#?}");
}

#[test]
#[ignore = "needs the converted first-person clips and subgraph data in the install"]
fn the_unarmed_graph_steps_left_and_right_in_turn_only_while_moving() {
    let install = Install::open();
    let selector = install.selector();
    let unarmed = first_person(&selector, Situation::Unarmed, "unarmed");

    let mut moving = player_with(&install, unarmed);
    let marks = walk(&mut moving, RUNNING_SPEED);
    eprintln!("footsteps at speed {RUNNING_SPEED}: {marks:?}");
    assert!(
        marks.len() >= MIN_FOOTSTEPS,
        "{} footsteps in {WALK_SECONDS} s: {marks:?}",
        marks.len()
    );
    let sides: Vec<_> = marks.iter().map(|(_, side)| side.as_str()).collect();
    assert!(
        sides.windows(2).all(|pair| pair[0] != pair[1]),
        "steps do not alternate: {marks:?}"
    );

    let mut standing = player_with(&install, unarmed);
    let marks = walk(&mut standing, 0.0);
    assert!(marks.is_empty(), "footsteps while standing: {marks:?}");
}

#[test]
#[ignore = "needs the converted first-person clips and subgraph data in the install"]
fn opening_the_pipboy_raises_pipboy_opened() {
    let install = Install::open();
    let selector = install.selector();
    let pipboy = first_person(&selector, Situation::Pipboy, "the Pip-Boy");
    let mut player = player_with(&install, pipboy);
    let opened = player
        .instance
        .names()
        .event_id(PIPBOY_OPENED_EVENT)
        .unwrap_or_else(|| panic!("event {PIPBOY_OPENED_EVENT} is not declared"));

    let frames = (PIPBOY_SECONDS / TICK_SECONDS).round() as usize;
    let mut raised_at = None;
    for frame in 0..frames {
        let events: &[&str] = if frame == 0 {
            &[PIPBOY_OPEN_EVENT]
        } else {
            &[]
        };
        let output = player.tick(&[], events);
        if raised_at.is_none() && output.graph_events.contains(&opened) {
            raised_at = Some((frame + 1) as f32 * TICK_SECONDS);
        }
    }
    eprintln!("{PIPBOY_OPENED_EVENT} raised at {raised_at:?} s");
    assert!(
        raised_at.is_some(),
        "{PIPBOY_OPENED_EVENT} not raised within {PIPBOY_SECONDS} s after {PIPBOY_OPEN_EVENT}"
    );
}
