//! First-person self-animation checked end to end against a converted installation: the behavior
//! graphs, the race's subgraph data and the clip packs together. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_self_animation -- --ignored --nocapture`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use super::behavior::format::BehaviorFile;
use super::behavior::{
    AnimOutput, BehaviorInstance, CompiledBehavior, GraphReport, Issue, Value, compile,
};
use super::character_assets::FIRST_PERSON_ASSETS_DIR;
use super::clip_library::ClipLibrary;
use super::skeleton::Skeleton;
use super::subgraphs::{
    AnimPathResolver, BehaviorFiles, ClipCatalog, Perspective, Situation, Subgraph,
    SubgraphSelector,
};
use crate::assets::db::DbClient;
use crate::assets::db::test_support::installed_database;
use crate::assets::{AssetRootEnv, resolve_asset_root};

const PLAYER_RACE: &str = "HumanRace";
const TEN_MM: &str = "004822:Fallout4.esm";
const BASEBALL_BAT: &str = "08E736:Fallout4.esm";
const PIPE_GUN: &str = "024F55:Fallout4.esm";
const ATTACH_JOINT: &str = "WEAPON";
const ATTACH_JOINT_IN_CLIPS: &str = "Weapon";
const UNIT_ANIMATIONS: &str = r"Actors\Character\_1stPerson\Animations";
const UNIT: &str = r"Actors\Character\_1stPerson";
const UNIT_DIR: &str = "meshes/Actors/Character/_1stPerson";
const CHARACTER_FILE: &str = r"Characters\FirstPerson.hkx";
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

    /// The unit's converted behavior, character and project files, as the game loads them.
    fn behavior_files(&self) -> BehaviorFiles {
        BehaviorFiles::open(&self.assets, UNIT).expect("first-person behavior files")
    }

    fn selector(&self) -> SubgraphSelector {
        let race = self
            .db
            .get_race_form_key(PLAYER_RACE)
            .expect("race lookup")
            .unwrap_or_else(|| panic!("race {PLAYER_RACE} is not in the database"));
        SubgraphSelector::load(&self.db, &race).expect("subgraphs of the player race")
    }

    /// The keywords the game selects the weapon's subgraph on.
    fn weapon_keywords(&self, weapon: &str) -> Vec<String> {
        self.db
            .get_weapon_keywords()
            .expect("weapon keywords")
            .remove(weapon)
            .unwrap_or_else(|| panic!("weapon {weapon} has no keywords in the database"))
    }

    /// The keywords of the weapon's own record, without its default mods.
    fn record_keywords(&self, weapon: &str) -> Vec<String> {
        self.db
            .get_items()
            .expect("items")
            .into_iter()
            .find(|item| item.form_key == weapon)
            .and_then(|item| item.keywords)
            .unwrap_or_else(|| panic!("weapon {weapon} stores no keywords"))
    }
}

fn compile_root(
    install: &Install,
    behaviors: &mut BehaviorFiles,
) -> (Arc<CompiledBehavior>, GraphReport) {
    let character = behaviors
        .character(CHARACTER_FILE)
        .expect("first-person character");
    let root_name = character
        .behavior
        .clone()
        .expect("the character names its root behavior");
    let root = behaviors
        .load_behavior(&root_name)
        .expect("first-person root behavior");
    let project = behaviors.project().clone();
    let compiled = compile(
        &root,
        Some(&character),
        Some(&project),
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
    let mut behaviors = install.behavior_files();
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

    let mut behaviors = install.behavior_files();
    let (root, report) = compile_root(&install, &mut behaviors);
    let mut loaded: Vec<_> = behaviors.loaded().collect();
    loaded.sort_unstable();
    eprintln!(
        "parsed {parsed} behavior files; the root compiled ({} joints) from {} behaviors: {loaded:?}; \
         project default event mode {:?}",
        root.joint_count(),
        loaded.len(),
        behaviors.project().default_event_mode
    );
    print_report("root graph report", &report);
    let unusable: Vec<_> = behaviors.unusable().collect();
    assert!(
        unusable.is_empty(),
        "referenced behaviors that did not load: {unusable:?}"
    );
    assert!(
        behaviors.project().default_event_mode.is_some(),
        "the project file names its default event mode"
    );
}

#[test]
#[ignore = "needs the converted subgraph data in the install"]
fn the_player_race_has_first_person_subgraphs_for_unarmed_pipboy_and_the_pistol() {
    let install = Install::open();
    let selector = install.selector();
    let keywords = install.weapon_keywords(TEN_MM);
    eprintln!("the 10mm has {} keywords", keywords.len());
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
    let keywords = install.weapon_keywords(TEN_MM);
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
            eprintln!("  catalog failure: {} ({})", failure.clip, failure.error);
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

/// A weapon and what the data selects for it in the first-person player's hands.
struct CarriedWeapon {
    name: &'static str,
    form_key: &'static str,
    subgraph: u32,
    behavior_file: &'static str,
    /// The last folder of the subgraph's animation paths before `Common`.
    anim_folder: &'static str,
    /// The idle clip as the graph authors it, and the converted clip it resolves to.
    authored_idle: &'static str,
    idle: &'static str,
}

const CARRIED_WEAPONS: [CarriedWeapon; 3] = [
    CarriedWeapon {
        name: "10mm pistol",
        form_key: TEN_MM,
        subgraph: 2306,
        behavior_file: "Pistol_GunWrappingBehavior.hkx",
        anim_folder: "Pistol",
        authored_idle: r"Animations\44Pistol\WPNIdleReady.hkt",
        idle: "Pistol/WPNIdleReady",
    },
    CarriedWeapon {
        name: "baseball bat",
        form_key: BASEBALL_BAT,
        subgraph: 2288,
        behavior_file: "2HM_MeleeWrappingBehavior.hkx",
        anim_folder: "2HM",
        authored_idle: r"Animations\1HM\Idle.hkt",
        idle: "2HM/Idle",
    },
    CarriedWeapon {
        name: "pipe gun",
        form_key: PIPE_GUN,
        subgraph: 2312,
        behavior_file: "Pistol_GunWrappingBehavior.hkx",
        anim_folder: "PipeRiflePistolSA",
        authored_idle: r"Animations\44Pistol\WPNIdleReady.hkt",
        idle: "PipeRiflePistol/WPNIdleReady",
    },
];

fn selected_for<'a>(
    selector: &'a SubgraphSelector,
    keywords: &'a [String],
    what: &str,
) -> &'a Subgraph {
    first_person(selector, Situation::Weapon { keywords }, what)
}

#[test]
#[ignore = "needs the converted subgraph data, skeleton and clips in the install"]
fn the_game_selects_the_subgraph_the_attach_joint_and_the_idle_clip_of_each_carried_weapon() {
    let install = Install::open();
    let selector = install.selector();
    let catalog = install.catalog();
    let skeleton = install.skeleton();

    let joint = skeleton
        .index_of(ATTACH_JOINT)
        .unwrap_or_else(|| panic!("the first-person skeleton has no joint {ATTACH_JOINT}"));
    assert_eq!(
        skeleton.index_of(ATTACH_JOINT_IN_CLIPS),
        Some(joint),
        "the clips' {ATTACH_JOINT_IN_CLIPS} node drives the {ATTACH_JOINT} joint"
    );

    for weapon in &CARRIED_WEAPONS {
        let keywords = install.weapon_keywords(weapon.form_key);
        let subgraph = selected_for(&selector, &keywords, weapon.name);
        eprintln!(
            "{}: #{} {} {:?}",
            weapon.name, subgraph.ordinal, subgraph.behavior_graph, subgraph.anim_paths
        );
        assert_eq!(
            subgraph.ordinal, weapon.subgraph,
            "{}: subgraph",
            weapon.name
        );
        assert!(
            subgraph.behavior_graph.ends_with(weapon.behavior_file),
            "{}: graph {}",
            weapon.name,
            subgraph.behavior_graph
        );
        assert!(
            subgraph.anim_paths.iter().any(|path| path
                .to_lowercase()
                .ends_with(&weapon.anim_folder.to_lowercase())),
            "{}: no animation path ends in {}: {:?}",
            weapon.name,
            weapon.anim_folder,
            subgraph.anim_paths
        );
        assert_eq!(
            catalog
                .names()
                .resolve(weapon.authored_idle, &subgraph.anim_paths),
            Some(weapon.idle),
            "{}: idle clip",
            weapon.name
        );

        let player = player_with(&install, subgraph);
        let idle_file = weapon.authored_idle.rsplit('\\').next().unwrap();
        let unresolved = unresolved_clips(&player.swap_report);
        assert!(
            !unresolved.iter().any(|clip| clip.contains(idle_file)),
            "{}: the swapped graph cannot bind {idle_file}: {unresolved:?}",
            weapon.name
        );
    }
}

#[test]
#[ignore = "needs the converted subgraph data in the install"]
fn the_pipe_gun_needs_its_default_mods_keywords_to_get_the_pistol_grip_subgraph() {
    let install = Install::open();
    let selector = install.selector();
    let pipe_gun = CARRIED_WEAPONS
        .iter()
        .find(|weapon| weapon.form_key == PIPE_GUN)
        .unwrap();

    let record_only = install.record_keywords(PIPE_GUN);
    let without_mods = selected_for(&selector, &record_only, "the pipe gun's record keywords");

    assert_ne!(
        without_mods.ordinal, pipe_gun.subgraph,
        "the record's keywords alone must not reach the pistol-grip subgraph"
    );
}
