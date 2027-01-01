//! First-person self-animation checked end to end against a converted installation: the behavior
//! graphs, the race's subgraph data and the clip packs together. Run with
//! `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_self_animation -- --ignored --nocapture`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use super::actor::first_person::{GraphSeed, SHARED_UNIT, load_first_person_animation};
use super::actor::{
    ActorAnimator, ActorCommand, ActorEvent, LocomotionSignals, TRANSITION_TIMEOUT_SECONDS,
};
use super::behavior::format::{BehaviorFile, StartStateMode, StateInfoFields, StateMachineFields};
use super::behavior::{
    AnimOutput, BehaviorInstance, CompiledBehavior, GraphReport, Issue, Value, compile,
};
use super::character_assets::FIRST_PERSON_ASSETS_DIR;
use super::clip::Clip;
use super::clip_library::{ClipLibrary, ClipLibraryError};
use super::pose::local_to_model;
use super::skeleton::Skeleton;
use super::subgraphs::{
    AnimPathResolver, BehaviorFiles, ClipCatalog, Perspective, Role, Situation, Subgraph,
    SubgraphSelector,
};
use crate::assets::db::DbClient;
use crate::assets::db::test_support::installed_database;
use crate::assets::pipboy_catalog::load_pipboy_catalog;
use crate::assets::types::skinned_mesh::SkinnedMesh;
use crate::assets::types::weapon_assembly::ModRow;
use crate::assets::{AssetRootEnv, resolve_asset_root};
use crate::rendering::first_person::weapon::plan_parts;
use crate::sim::commands::PlayerInput;
use crate::sim::pipboy::PipBoyAction;
use crate::sim::player_anim::PlayerAnimation;
use crate::sim::test_world::{SPAWN_AT, flat_world, spawned_at};
use crate::sim::{FIXED_DT, SimCommand, SimWorld};

const PLAYER_RACE: &str = "HumanRace";
pub(super) const TEN_MM: &str = "004822:Fallout4.esm";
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

/// The state of the gun graph that holds the weapon ready (`EquipBehavior`'s `CombatState`).
const READY_STATE: &str = "CombatState";
/// The world camera's field of view as the install's `fDefault1stPersonFOV` gives it (vanilla
/// draws the world with that key in first person): horizontal degrees, drawn at 16:9.
const WORLD_HFOV_DEGREES: f32 = 80.0;
/// The share of the weapon's vertices that must lie in the view for the weapon to count as shown.
const MIN_VISIBLE_SHARE: f32 = 0.5;

pub(super) const TICK_SECONDS: f32 = 1.0 / 60.0;
const WALK_SECONDS: f32 = 5.0;
const PIPBOY_SECONDS: f32 = 3.0;
const MIN_FOOTSTEPS: usize = 4;
/// How far from its idle position the weapon joint must be in the first frame of the fast draw,
/// which starts below the view (the 10mm is about 2.5 long).
const MIN_DISTANCE_FROM_IDLE_AT_START: f32 = 1.0;

pub(super) struct Install {
    assets: String,
    db: DbClient,
}

impl Install {
    pub(super) fn open() -> Self {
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

    pub(super) fn assets(&self) -> &str {
        &self.assets
    }

    pub(super) fn db(&self) -> &DbClient {
        &self.db
    }

    /// The mouse look settings of the install's INI cascade.
    pub(super) fn mouse_look(&self) -> crate::sim::MouseLookSettings {
        crate::rendering::game_settings::GameSettings::load(std::path::Path::new(&self.assets))
            .expect("the install's INI settings")
            .mouse_look
    }

    pub(super) fn skeleton(&self) -> Skeleton {
        ClipLibrary::open(&self.assets, FIRST_PERSON_ASSETS_DIR)
            .expect("first-person clip index")
            .load_rig_skeleton()
            .expect("first-person skeleton")
    }

    pub(super) fn catalog(&self) -> ClipCatalog {
        let library = ClipLibrary::open(&self.assets, FIRST_PERSON_ASSETS_DIR)
            .expect("first-person clip index");
        ClipCatalog::new(library, Arc::new(self.skeleton()), UNIT_ANIMATIONS)
    }

    /// The converted clip that the graph's `authored` animation resolves to in the subgraph the
    /// game selects for `weapon`.
    pub(super) fn weapon_clip(&self, weapon: &str, authored: &str) -> Arc<Clip> {
        let selector = self.selector();
        let keywords = self.weapon_keywords(weapon);
        let subgraph = selected_for(&selector, &keywords, weapon);
        let catalog = self.catalog();
        let name = catalog
            .names()
            .resolve(authored, &subgraph.anim_paths)
            .unwrap_or_else(|| panic!("{weapon}: {authored} resolves to no clip"));
        self.clip(name)
            .unwrap_or_else(|error| panic!("{weapon}: {name}: {error}"))
    }

    /// The converted first-person clip called `name` in the clip index.
    pub(super) fn clip(&self, name: &str) -> Result<Arc<Clip>, ClipLibraryError> {
        let mut library = ClipLibrary::open(&self.assets, FIRST_PERSON_ASSETS_DIR)
            .expect("first-person clip index");
        library.clip(name).map(Arc::clone)
    }

    /// The unit's converted behavior, character and project files and the shared unit's behaviors,
    /// as the game loads them.
    fn behavior_files(&self) -> BehaviorFiles {
        let mut files =
            BehaviorFiles::open(&self.assets, UNIT).expect("first-person behavior files");
        files
            .include_shared_behaviors(SHARED_UNIT)
            .expect("the shared unit's behavior files");
        files
    }

    pub(super) fn selector(&self) -> SubgraphSelector {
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

pub(super) fn unresolved_clips(report: &GraphReport) -> Vec<String> {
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
pub(super) struct Player {
    pub(super) instance: BehaviorInstance,
    pub(super) swap_report: GraphReport,
    catalog: ClipCatalog,
}

pub(super) fn player_with(install: &Install, subgraph: &Subgraph) -> Player {
    let mut behaviors = install.behavior_files();
    let (root, _) = compile_root(install, &mut behaviors);
    let mut catalog = install.catalog();
    let mut instance =
        BehaviorInstance::new(root, 1, &mut AnimPathResolver::new(&mut catalog, &[]));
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
    pub(super) fn tick(&mut self, writes: &[(&str, Value)], events: &[&str]) -> AnimOutput {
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

pub(super) fn unknown_bones(report: &GraphReport) -> Vec<String> {
    report
        .entries()
        .iter()
        .filter_map(|entry| match &entry.issue {
            Issue::UnknownBone { bone } => Some(bone.clone()),
            _ => None,
        })
        .collect()
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and subgraph data in the install"]
fn every_bone_the_graphs_reference_is_in_the_first_person_skeleton() {
    let install = Install::open();
    let selector = install.selector();
    let keywords = install.weapon_keywords(TEN_MM);
    let mut behaviors = install.behavior_files();
    let (_, root_report) = compile_root(&install, &mut behaviors);
    let mut unknown = vec![("root".to_owned(), unknown_bones(&root_report))];
    for (what, subgraph) in selected_subgraphs(&selector, &keywords) {
        let player = player_with(&install, subgraph);
        unknown.push((what.to_owned(), unknown_bones(&player.swap_report)));
    }
    unknown.retain(|(_, bones)| !bones.is_empty());
    assert!(
        unknown.is_empty(),
        "bones not in the skeleton: {unknown:#?}"
    );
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

const STARTUP_SECONDS: f32 = 6.0;

/// What a player animation fed with the real graphs and the real keywords did.
pub(super) struct Dressed {
    pub(super) sim: SimWorld,
    pub(super) events: Vec<ActorEvent>,
}

/// A spawned player whose animation runs on the real graphs and keywords; `equip` runs on the
/// sim, either before the player is placed (as the dev option does) or after it.
pub(super) fn animated_player(install: &Install) -> SimWorld {
    let mut sim = flat_world();
    sim.set_pipboy_catalog(
        Arc::new(load_pipboy_catalog(&install.db).expect("Pip-Boy catalog")),
        crate::sim::pipboy::MarkerDiscoveryStart::All,
    );
    let animation = load_first_person_animation(&install.assets, &install.db, GraphSeed::Fixed)
        .expect("first-person animation");
    sim.install_player_animation(Box::new(PlayerAnimation::new(
        animation.animator,
        install.db.get_weapon_keywords().expect("weapon keywords"),
        install.mouse_look(),
    )));
    sim
}

/// The longest a test waits for an animation event; reaching it means the event never comes.
const MAX_WAIT_SECONDS: f32 = 30.0;

/// Ticks `sim` one step at a time until `wanted` is among `events` (checked before the first
/// tick), failing naming it once `MAX_WAIT_SECONDS` have passed.
fn tick_until_event(sim: &mut SimWorld, events: &mut Vec<ActorEvent>, wanted: &ActorEvent) {
    for _ in 0..(MAX_WAIT_SECONDS / FIXED_DT) as usize {
        if events.contains(wanted) {
            return;
        }
        sim.tick(FIXED_DT);
        events.extend(sim.drain_player_anim_events());
    }
    assert!(
        events.contains(wanted),
        "gave up waiting {MAX_WAIT_SECONDS} s for {wanted:?}"
    );
}

fn run(mut sim: SimWorld, seconds: f32, events: &mut Vec<ActorEvent>) -> SimWorld {
    for _ in 0..(seconds / FIXED_DT).round() as usize {
        sim.tick(FIXED_DT);
        events.extend(sim.drain_player_anim_events());
    }
    sim
}

/// The dev option's path: the weapon is equipped before the player is placed.
pub(super) fn player_with_dev_equip(install: &Install, weapon: &str) -> Dressed {
    let mut sim = animated_player(install);
    sim.dev_equip(&[weapon.to_owned()])
        .unwrap_or_else(|error| panic!("{error}"));
    let mut events = Vec::new();
    let sim = run(spawned_at(sim, SPAWN_AT), STARTUP_SECONDS, &mut events);
    Dressed { sim, events }
}

/// The Pip-Boy's path: the weapon is picked up and equipped on the inventory page while the
/// player stands in the world, then the Pip-Boy is closed.
fn player_with_pipboy_equip(install: &Install, weapon: &str) -> Dressed {
    player_with_pipboy_equip_holding(install, weapon, PlayerInput::default())
}

/// [`player_with_pipboy_equip`] with the player holding `input` from before the Pip-Boy opens.
pub(super) fn player_with_pipboy_equip_holding(
    install: &Install,
    weapon: &str,
    input: PlayerInput,
) -> Dressed {
    let mut sim = spawned_at(animated_player(install), SPAWN_AT);
    sim.apply(SimCommand::SetPlayerInput(input));
    sim.restore_units(weapon, 1)
        .unwrap_or_else(|error| panic!("{error}"));
    let id = sim
        .pipboy_snapshot()
        .model
        .inventory
        .items
        .iter()
        .find(|item| item.form_key.as_deref() == Some(weapon))
        .expect("the weapon is in the inventory")
        .id;
    let mut events = Vec::new();
    sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
    let mut sim = run(sim, 1.5, &mut events);
    sim.apply(SimCommand::PipBoy(PipBoyAction::Equip(id)));
    sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
    let sim = run(sim, STARTUP_SECONDS, &mut events);
    Dressed { sim, events }
}

pub(super) fn state_names(sim: &SimWorld) -> Vec<String> {
    sim.player_active_states()
        .expect("animated player")
        .iter()
        .map(ToString::to_string)
        .collect()
}

pub(super) fn assert_gun_ready(what: &str, dressed: &Dressed) {
    let states = state_names(&dressed.sim);
    eprintln!("{what}: events {:?}, states {states:?}", dressed.events);
    assert!(
        dressed.events.contains(&ActorEvent::WeaponShown),
        "{what}: the animation never drew the weapon: {:?}",
        dressed.events
    );
    assert!(
        states.iter().any(|state| state == READY_STATE),
        "{what}: not in the weapon's ready state {READY_STATE}: {states:?}"
    );
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn a_weapon_swapped_in_through_the_pipboy_plays_its_equip_annotation_once() {
    let install = Install::open();
    let mut sim = animated_player(&install);
    sim.dev_equip(&[TEN_MM.to_owned()])
        .unwrap_or_else(|error| panic!("{error}"));
    let mut sim = run(spawned_at(sim, SPAWN_AT), STARTUP_SECONDS, &mut Vec::new());
    sim.restore_units(HUNTING_RIFLE, 1)
        .unwrap_or_else(|error| panic!("{error}"));
    let id = sim
        .pipboy_snapshot()
        .model
        .inventory
        .items
        .iter()
        .find(|item| item.form_key.as_deref() == Some(HUNTING_RIFLE))
        .expect("the rifle is in the inventory")
        .id;
    sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
    let mut sim = run(sim, 1.5, &mut Vec::new());
    sim.apply(SimCommand::PipBoy(PipBoyAction::Equip(id)));
    sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
    sim.drain_player_sounds();
    let mut sounds = Vec::new();
    for tick in 0..(STARTUP_SECONDS / FIXED_DT).round() as usize {
        sim.tick(FIXED_DT);
        sounds.extend(
            sim.drain_player_sounds()
                .into_iter()
                .map(|name| (tick, name)),
        );
    }
    eprintln!("sounds after the swap: {sounds:?}");
    let equips = sounds
        .iter()
        .filter(|(_, name)| name == "WPNRifleHuntingAEquipUp")
        .count();
    assert_eq!(equips, 1, "{sounds:?}");
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn equipping_in_the_pipboy_reaches_the_animator_and_ends_in_the_guns_ready_state() {
    let install = Install::open();
    assert_gun_ready("pip-boy equip", &player_with_pipboy_equip(&install, TEN_MM));
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn the_startup_dev_equip_reaches_the_animator_and_ends_in_the_guns_ready_state() {
    let install = Install::open();
    assert_gun_ready("dev equip", &player_with_dev_equip(&install, TEN_MM));
}

#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn after_a_startup_dev_equip_the_player_holds_the_gun_ready_with_the_weapon_joint_in_view() {
    let install = Install::open();
    let skeleton = install.skeleton();
    let dressed = player_with_dev_equip(&install, TEN_MM);
    assert_gun_ready("dev equip", &dressed);

    let mut local = Vec::new();
    let local = dressed
        .sim
        .player_pose(&mut local)
        .expect("a pose")
        .to_vec();
    let mut model = vec![glam::Mat4::IDENTITY; skeleton.len()];
    local_to_model(&skeleton, &local, &mut model).expect("pose of the skeleton");
    let joint = |name: &str| {
        model[usize::from(
            skeleton
                .index_of(name)
                .unwrap_or_else(|| panic!("no joint {name}")),
        )]
        .w_axis
        .truncate()
    };
    let camera = joint("Camera");
    let weapon_joint = skeleton.index_of("WEAPON").expect("the WEAPON joint");
    let share = visible_share(&install, TEN_MM, &model[usize::from(weapon_joint)], camera);
    eprintln!("share of the 10mm's vertices in the {WORLD_HFOV_DEGREES} degree view: {share}");
    assert!(
        share > MIN_VISIBLE_SHARE,
        "only {share} of the 10mm is in the view of the player holding it ready"
    );
}

/// The share of the vertices of weapon `form_key`, carried on `joint_model` (the WEAPON joint in
/// model space), inside the view from `camera` looking along the model's -Z at 16:9.
fn visible_share(
    install: &Install,
    form_key: &str,
    joint_model: &glam::Mat4,
    camera: glam::Vec3,
) -> f32 {
    let skeleton = install.skeleton();
    let joint = skeleton.index_of("WEAPON").expect("the WEAPON joint");
    let weapon = install
        .db
        .get_weapon_model(form_key)
        .expect("weapon models")
        .expect("a weapon");
    let mods: HashMap<String, ModRow> = install
        .db
        .get_mod_models(&weapon.default_mods)
        .expect("mod models")
        .unwrap_or_default()
        .into_iter()
        .map(|row| (row.form_key, row.row))
        .collect();
    let parts =
        plan_parts(std::path::Path::new(&install.assets), &weapon, &mods).expect("weapon parts");
    let half_width = (WORLD_HFOV_DEGREES.to_radians() / 2.0).tan();
    let half_height = half_width * 9.0 / 16.0;
    let (mut total, mut inside) = (0_u32, 0_u32);
    for part in &parts {
        let path = format!(
            "{}/{}",
            install.assets,
            crate::assets::types::glb_key::glb_key(&part.model_path)
        );
        let mesh = SkinnedMesh::load_rigid_attached(
            &path,
            &skeleton,
            joint,
            part.part_to_weapon,
            &[],
            &part.node_placements(),
        )
        .unwrap_or_else(|error| panic!("{path}: {error}"));
        for vertex in mesh.parts.iter().flat_map(|part| &part.vertices) {
            let offset = joint_model.transform_point3(glam::Vec3::from(vertex.position)) - camera;
            total += 1;
            let ahead = -offset.z;
            if ahead > 0.0
                && offset.x.abs() < half_width * ahead
                && offset.y.abs() < half_height * ahead
            {
                inside += 1;
            }
        }
    }
    inside as f32 / total as f32
}

/// Longest the real arm takes to raise or lower the Pip-Boy; the transition timeout (5 s) would
/// show as far longer.
const ARM_MOVES_WITHIN_SECONDS: f32 = 2.5;
/// The unarmed graph's idle state, the arm back at the player's side.
const UNARMED_IDLE_STATE: &str = "MTIdle";
/// A state of the Pip-Boy graph while the arm is up.
const PIPBOY_UP_STATE: &str = "PipboyRoot";

/// An animated player standing for half a second, then opening the Pip-Boy and stepping on.
fn player_opening(install: &Install, steps_after_open: usize) -> SimWorld {
    let mut events = Vec::new();
    let mut sim = run(
        spawned_at(animated_player(install), SPAWN_AT),
        0.5,
        &mut events,
    );
    sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
    for _ in 0..steps_after_open {
        sim.tick(FIXED_DT);
    }
    sim
}

/// Vanilla ignores a Pip-Boy press while the arm raises (capture
/// `game-harness_selfanim-pipboy-timing-capture.md`, T2 segments 04-07: a second Tab 0.25 s and
/// 0.5 s into the raise leaves the arm up), so the real graph must end up raised whenever the
/// close came.
#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn a_close_at_any_moment_of_the_raise_is_ignored_and_the_arm_ends_up() {
    let install = Install::open();
    let mut raising_closes = 0;
    for steps_before_close in (1..=150).step_by(3) {
        let mut sim = player_opening(&install, steps_before_close);
        if !sim.pipboy_presence().is_moving() {
            break;
        }
        raising_closes += 1;
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        let mut events = Vec::new();
        let sim = run(sim, ARM_MOVES_WITHIN_SECONDS + 1.0, &mut events);
        let states = state_names(&sim);
        assert_eq!(
            sim.pipboy_presence(),
            crate::sim::pipboy::PipBoyPresence::Up,
            "closed {steps_before_close} steps into the raise: states {states:?}"
        );
        assert!(
            states.iter().any(|state| state == PIPBOY_UP_STATE),
            "closed {steps_before_close} steps into the raise: the arm is not up, states {states:?}"
        );
    }
    assert!(
        raising_closes > 5,
        "only {raising_closes} closes met a raise"
    );
}

/// A close once the arm is up lowers it, and a press while it lowers is ignored (T3 segments
/// 08-11: a Tab 0.15 s and 0.3 s into the lower is lost), so the arm ends down and a press after
/// that raises it again.
#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn an_open_at_any_moment_of_the_lowering_is_ignored_and_a_later_one_raises_the_arm() {
    let install = Install::open();
    for steps_before_reopen in (0..=60).step_by(7) {
        let mut events = Vec::new();
        let mut sim = run(
            player_opening(&install, 0),
            ARM_MOVES_WITHIN_SECONDS,
            &mut events,
        );
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        for _ in 0..steps_before_reopen {
            sim.tick(FIXED_DT);
        }
        let lowering = sim.pipboy_presence().is_moving();
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        let mut sim = run(sim, ARM_MOVES_WITHIN_SECONDS + 1.0, &mut events);
        let states = state_names(&sim);
        if lowering {
            assert!(
                sim.pipboy_presence().is_down(),
                "reopened {steps_before_reopen} steps into the lowering: presence {:?}, states {states:?}",
                sim.pipboy_presence()
            );
            assert_eq!(
                states.last().map(String::as_str),
                Some(UNARMED_IDLE_STATE),
                "reopened {steps_before_reopen} steps into the lowering: states {states:?}"
            );
            sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        }
        let sim = run(sim, ARM_MOVES_WITHIN_SECONDS + 1.0, &mut events);
        assert_eq!(
            sim.pipboy_presence(),
            crate::sim::pipboy::PipBoyPresence::Up,
            "reopened {steps_before_reopen} steps into the lowering: the press after it did not raise the arm, states {:?}",
            state_names(&sim)
        );
    }
}

/// A held walk key acts once the real Pip-Boy graph raises `ReevaluateGraphState` in `pipboyDown`
/// (0.367 s into the clip in the data, `self-animation_pipboy-research-4.md`, section 2), while the
/// lowering clip still plays, not once it has played out 0.3 s later.
#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn a_walk_key_held_across_the_close_acts_when_the_pipboy_graph_raises_its_event() {
    const EVENT_AFTER_SECONDS: f32 = 0.367;
    let install = Install::open();
    let mut sim = player_opening(&install, 0);
    sim.apply(SimCommand::SetPlayerInput(PlayerInput {
        move_dir: glam::Vec2::Y,
        ..PlayerInput::default()
    }));
    let mut events = Vec::new();
    let mut sim = run(sim, ARM_MOVES_WITHIN_SECONDS, &mut events);
    assert_eq!(
        sim.pipboy_presence(),
        crate::sim::pipboy::PipBoyPresence::Up
    );
    let raised_at = sim.player_debug().pos;

    sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
    let mut seconds = 0.0;
    while sim.player_debug().pos == raised_at {
        sim.tick(FIXED_DT);
        seconds += FIXED_DT;
        assert!(seconds < 2.0, "the held key never walks again");
    }
    assert!(
        (EVENT_AFTER_SECONDS..=EVENT_AFTER_SECONDS + 3.0 * FIXED_DT).contains(&seconds),
        "walked {seconds} s after the close, the graph raises its event after {EVENT_AFTER_SECONDS} s"
    );
    assert_eq!(
        sim.pipboy_presence(),
        crate::sim::pipboy::PipBoyPresence::Lowering,
        "the lowering clip still plays"
    );
}

/// The state of the gun graph that plays the fast draw (`EquipBehavior`'s `WPNEquipFast`).
const FAST_DRAW_STATE: &str = "WPNEquipFast";
/// The gun graph's draw handover variable, which the Pip-Boy graph does not declare.
const DRAW_SYNC_VARIABLE: &str = "iSyncWeaponDrawState";

/// Where the weapon joint is in model space, in the units of the first-person skeleton.
fn weapon_position(sim: &SimWorld, skeleton: &Skeleton) -> glam::Vec3 {
    let weapon = usize::from(skeleton.index_of(ATTACH_JOINT).expect("the WEAPON bone"));
    let mut local = Vec::new();
    let mut model = vec![glam::Mat4::IDENTITY; skeleton.len()];
    let pose = sim.player_pose(&mut local).expect("a pose");
    local_to_model(skeleton, pose, &mut model).expect("pose of the skeleton");
    model[weapon].w_axis.truncate()
}

/// Vanilla's gun graph picks its first state from `iSyncWeaponDrawState`, whose initial value 0
/// is `WPNEquipFast`; the Pip-Boy graph has no such variable, so the gun graph that replaces it
/// starts in the fast draw and the 10mm is redrawn from below over 0.4 s (capture
/// `self-animation_pipboy-comparison-4c29365.md`, S23). No frame shows the idle pose first.
#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn the_drawn_pistol_comes_back_from_the_pipboy_by_the_fast_draw_with_no_frame_at_the_idle_pose() {
    let install = Install::open();
    let skeleton = install.skeleton();
    let mut sim = player_with_dev_equip(&install, TEN_MM).sim;
    let idle_at = weapon_position(&sim, &skeleton);
    assert_eq!(
        sim.player_graph_variable(DRAW_SYNC_VARIABLE),
        Some(1.0),
        "the dev draw wrote the normal draw state"
    );

    sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
    let mut sim = run(sim, PIPBOY_SECONDS, &mut Vec::new());
    sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
    let mut events = Vec::new();
    tick_until_event(&mut sim, &mut events, &ActorEvent::WeaponShown);

    let mut frames = vec![(
        state_names(&sim),
        weapon_position(&sim, &skeleton).distance(idle_at),
    )];
    loop {
        sim.tick(FIXED_DT);
        events.extend(sim.drain_player_anim_events());
        let states = state_names(&sim);
        if states.iter().any(|state| state == READY_STATE) {
            break;
        }
        assert!(frames.len() < 120, "the draw never ended: {states:?}");
        frames.push((states, weapon_position(&sim, &skeleton).distance(idle_at)));
    }

    assert_eq!(
        sim.player_graph_variable(DRAW_SYNC_VARIABLE),
        Some(0.0),
        "the gun graph started from the variable's initial value"
    );
    assert!(events.contains(&ActorEvent::WeaponShown));
    for (frame, (states, _)) in frames.iter().enumerate() {
        assert!(
            states.iter().any(|state| state == FAST_DRAW_STATE),
            "frame {frame} after the swap is not in the fast draw: {states:?}"
        );
    }
    assert!(
        frames[0].1 > MIN_DISTANCE_FROM_IDLE_AT_START,
        "the first frame after the swap is at the idle pose: {:.2} away",
        frames[0].1
    );
}

/// The real `WPNEquipFast` has no `unEquip` transition: a holster asked for while the fast draw
/// plays must wait for its end and then play, not be dropped and time out 5 s later.
#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn a_holster_asked_for_during_the_fast_draw_after_the_pipboy_plays_once_the_draw_ends() {
    const HOLSTER_PLAYS_WITHIN_SECONDS: f32 = 2.0;
    let install = Install::open();
    for seconds_after_swap in [0.1, 0.4] {
        let mut sim = player_with_dev_equip(&install, TEN_MM).sim;
        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        let mut sim = run(sim, PIPBOY_SECONDS, &mut Vec::new());
        sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
        let mut events = Vec::new();
        tick_until_event(&mut sim, &mut events, &ActorEvent::WeaponShown);
        let mut sim = run(sim, seconds_after_swap, &mut events);
        assert!(
            state_names(&sim)
                .iter()
                .any(|state| state == FAST_DRAW_STATE),
            "{seconds_after_swap} s after the swap the fast draw is over: {:?}",
            state_names(&sim)
        );

        sim.apply(SimCommand::SetWeaponDrawn(false));
        let mut events = Vec::new();
        let mut holstered_after = None;
        for step in 0..(HOLSTER_PLAYS_WITHIN_SECONDS / FIXED_DT) as usize {
            sim.tick(FIXED_DT);
            events.extend(sim.drain_player_anim_events());
            if holstered_after.is_none() && events.contains(&ActorEvent::WeaponHidden) {
                holstered_after = Some(step);
            }
        }
        assert!(
            holstered_after.is_some(),
            "{seconds_after_swap} s after the swap the holster did not play within {HOLSTER_PLAYS_WITHIN_SECONDS} s: {events:?}"
        );
    }
}

/// The idle fidget machine of the gun graph: `startStateMode random`, one state per fidget clip.
const FIDGET_MACHINE: &str = "Behavior30";
/// The fidget states that move the weapon far enough to be seen on the 10mm (clips B and C), with
/// the probabilities `Behavior30` gives its states.
const VISIBLE_FIDGETS: [&str; 2] = ["WPNIdleReadyB", "WPNIdleReadyC"];
const FIDGET_PROBABILITIES: [(&str, f32); 4] = [
    ("WPNIdleReadyA", 1.0),
    ("WPNIdleReadyB", 0.2),
    ("WPNIdleReadyC", 0.2),
    ("WPNIdleReadyD", 0.0),
];
const FIDGET_SECONDS: f32 = 30_000.0;
const FIDGET_TICK_SECONDS: f32 = 0.1;

#[test]
#[ignore = "needs the converted first-person behaviors in the install"]
fn the_gun_graphs_idle_fidget_machine_starts_at_random_by_the_probabilities_of_its_states() {
    let install = Install::open();
    let path = PathBuf::from(&install.assets)
        .join(UNIT_DIR)
        .join("Behaviors")
        .join(format!("GunBehavior{BEHAVIOR_SUFFIX}"));
    let file: BehaviorFile =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).expect("GunBehavior parses");
    let fields = |id: i32| {
        let node = file.nodes.iter().find(|node| node.id == id).unwrap();
        node.fields.clone().expect("a decoded class")
    };
    let machine_node = file
        .nodes
        .iter()
        .find(|node| node.name.as_deref() == Some(FIDGET_MACHINE))
        .unwrap_or_else(|| panic!("no node {FIDGET_MACHINE}"));
    let machine: StateMachineFields = serde_json::from_value(fields(machine_node.id)).unwrap();
    assert_eq!(machine.start_state_mode, StartStateMode::Random);
    let states: Vec<(String, f32)> = machine
        .states
        .iter()
        .map(|&id| {
            let name = file
                .nodes
                .iter()
                .find(|node| node.id == id)
                .unwrap()
                .name
                .clone();
            let info: StateInfoFields = serde_json::from_value(fields(id)).unwrap();
            (name.unwrap(), info.probability)
        })
        .collect();
    let expected: Vec<(String, f32)> = FIDGET_PROBABILITIES
        .iter()
        .map(|&(name, probability)| (name.to_owned(), probability))
        .collect();
    assert_eq!(states, expected);
}

/// Visible fidgets (B or C) against all fidget starts of the 10mm's idle over a long simulated
/// idle: `0.4 / 1.4` of the starts, as the probabilities weigh them.
#[test]
#[ignore = "needs the converted first-person behaviors and clips in the install"]
fn the_ten_mm_idle_starts_a_visible_fidget_in_two_sevenths_of_its_cycles() {
    let install = Install::open();
    let selector = install.selector();
    let keywords = install.weapon_keywords(TEN_MM);
    let subgraph = selected_for(&selector, &keywords, "the 10mm pistol");
    let mut player = player_with(&install, subgraph);

    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut previous = String::new();
    let ticks = (FIDGET_SECONDS / FIDGET_TICK_SECONDS) as usize;
    for _ in 0..ticks {
        let output = player
            .instance
            .tick(FIDGET_TICK_SECONDS, &[], &[])
            .expect("a tick without writes");
        let leaf = output
            .active_state_path
            .last()
            .map_or_default(ToString::to_string);
        if leaf != previous && FIDGET_PROBABILITIES.iter().any(|&(name, _)| name == leaf) {
            *counts.entry(leaf.clone()).or_default() += 1;
        }
        previous = leaf;
    }

    let starts: usize = counts.values().sum();
    let visible: usize = VISIBLE_FIDGETS
        .iter()
        .map(|name| counts.get(*name).copied().unwrap_or(0))
        .sum();
    let share = visible as f64 / starts as f64;
    let expected = 0.4 / 1.4;
    // Five standard deviations of a share of `starts` independent draws.
    let bound = 5.0 * (expected * (1.0 - expected) / starts as f64).sqrt();
    eprintln!(
        "{starts} fidget starts in {FIDGET_SECONDS} s ({:.1} s each), {visible} visible: share {share:.4}, \
         expected {expected:.4} +- {bound:.4}; {counts:?}",
        FIDGET_SECONDS / starts as f32
    );
    assert!(starts >= 500, "too few fidget starts to judge: {counts:?}");
    assert!(
        (share - expected).abs() < bound,
        "share {share} of {starts} starts, expected {expected} +- {bound}: {counts:?}"
    );
    assert_eq!(counts.get("WPNIdleReadyD"), None, "D has probability 0");
}

/// The fast fidget that every idle cycle plays before the counter in `WPNIdleReady06` starts.
const FAST_FIDGET: &str = "WPNIdleReadyAFast00";
/// The time from a fast fidget's start to the next `Behavior30` start on the 10mm, one per
/// threshold of `BSEventEveryNEventsModifier02` (2, 3 or 4 ticks): the fast fidget's 0.949 s
/// plus 2, 3 or 4 idle loops of 5.833 s less 0.5 s, as measured in vanilla.
const FAST_FIDGET_TO_NEXT_FIDGET_SECONDS: [f32; 3] = [12.12, 17.95, 23.78];
const SPACING_SECONDS: f32 = 3_000.0;
/// A fidget starts on the first tick after its trigger, so each of the two triggers between the
/// starts adds up to one tick to the spacing.
const SPACING_TOLERANCE_SECONDS: f32 = 2.0 * FIXED_DT;

/// The gun graph's idle counters draw their thresholds anew each cycle, so the time from a fast
/// fidget to the next fidget takes every value the thresholds allow and no other.
#[test]
#[ignore = "needs the converted first-person behaviors and clips in the install"]
fn the_ten_mm_idle_spaces_its_fidgets_by_every_threshold_the_counter_draws() {
    let install = Install::open();
    let selector = install.selector();
    let keywords = install.weapon_keywords(TEN_MM);
    let subgraph = selected_for(&selector, &keywords, "the 10mm pistol");
    let mut player = player_with(&install, subgraph);

    let mut fast_started = None;
    let mut spacings: Vec<f64> = Vec::new();
    let mut previous = String::new();
    let ticks = (SPACING_SECONDS / FIXED_DT) as usize;
    for step in 0..ticks {
        let output = player
            .instance
            .tick(FIXED_DT, &[], &[])
            .expect("a tick without writes");
        let leaf = output
            .active_state_path
            .last()
            .map_or_default(ToString::to_string);
        let now = step as f64 * f64::from(FIXED_DT);
        if leaf != previous {
            if leaf == FAST_FIDGET {
                fast_started = Some(now);
            } else if FIDGET_PROBABILITIES.iter().any(|&(name, _)| name == leaf)
                && let Some(started) = fast_started.take()
            {
                spacings.push(now - started);
            }
        }
        previous = leaf;
    }

    let mut hits = [0_usize; 3];
    let mut ranges = [(f64::MAX, f64::MIN); 3];
    for &spacing in &spacings {
        let index = FAST_FIDGET_TO_NEXT_FIDGET_SECONDS
            .iter()
            .position(|&allowed| {
                (spacing - f64::from(allowed)).abs() <= f64::from(SPACING_TOLERANCE_SECONDS)
            })
            .unwrap_or_else(|| panic!("spacing {spacing} s is none of the allowed ones"));
        hits[index] += 1;
        ranges[index] = (ranges[index].0.min(spacing), ranges[index].1.max(spacing));
    }
    eprintln!(
        "fast fidget to next fidget, {} spacings: {hits:?}, ranges {ranges:?}",
        spacings.len()
    );
    assert!(
        hits.iter().all(|&count| count > 0),
        "every threshold is drawn: {hits:?}"
    );
}

/// The melee graph has no fast draw that raises the gun graph's two `weaponDraw` events: its draw
/// after the Pip-Boy reaches the ready state within a few ticks. A holster asked for right after
/// the lower plays then, as after a normal draw, not after the 5 s transition timeout.
#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn a_holster_asked_for_right_after_the_pipboy_with_a_melee_weapon_plays_without_the_timeout() {
    const HOLSTER_HIDES_WITHIN_SECONDS: f32 = 2.0;
    let install = Install::open();
    let mut sim = player_with_dev_equip(&install, BASEBALL_BAT).sim;
    sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
    let mut sim = run(sim, PIPBOY_SECONDS, &mut Vec::new());
    sim.apply(SimCommand::PipBoy(PipBoyAction::Close));
    let mut events = Vec::new();
    tick_until_event(&mut sim, &mut events, &ActorEvent::PipboyLowered);
    let mut sim = run(sim, 0.1, &mut events);

    sim.apply(SimCommand::SetWeaponDrawn(false));
    let mut events = Vec::new();
    let hidden = (0..(HOLSTER_HIDES_WITHIN_SECONDS / FIXED_DT) as usize).any(|_| {
        sim.tick(FIXED_DT);
        events.extend(sim.drain_player_anim_events());
        events.contains(&ActorEvent::WeaponHidden)
    });
    assert!(
        hidden,
        "the bat was not holstered within {HOLSTER_HIDES_WITHIN_SECONDS} s of the ask: {events:?}"
    );
}

fn standing_still() -> LocomotionSignals {
    LocomotionSignals {
        grounded: true,
        ..LocomotionSignals::default()
    }
}

/// Seconds an animator runs until `wanted` is among its events, ticking with `commands` first;
/// `None` if it is not within `limit` seconds, which it then has run.
fn seconds_until(
    animator: &mut ActorAnimator,
    commands: &[ActorCommand],
    wanted: &ActorEvent,
    limit: f32,
) -> Option<f32> {
    let mut events = Vec::new();
    for tick in 0..(limit / TICK_SECONDS).round() as usize {
        let commands = if tick == 0 { commands } else { &[] };
        animator
            .tick(TICK_SECONDS, &standing_still(), commands, &mut events)
            .expect("animator tick");
        if events.contains(wanted) {
            return Some((tick + 1) as f32 * TICK_SECONDS);
        }
    }
    None
}

fn idle(animator: &mut ActorAnimator, seconds: f32) {
    for _ in 0..(seconds / TICK_SECONDS).round() as usize {
        animator
            .tick(TICK_SECONDS, &standing_still(), &[], &mut Vec::new())
            .expect("animator tick");
    }
}

/// Every first-person weapon subgraph the player can be given, once per graph and clip folders:
/// those the selector picks for their own target keywords and no actor keywords.
fn player_weapon_subgraphs(selector: &SubgraphSelector) -> Vec<&Subgraph> {
    let mut seen = HashSet::new();
    selector
        .subgraphs()
        .iter()
        .filter(|subgraph| {
            subgraph.role == Role::Weapon
                && subgraph.perspective == Perspective::First
                && subgraph.actor_keywords.is_empty()
                && selector.select(
                    Perspective::First,
                    Situation::Weapon {
                        keywords: &subgraph.target_keywords,
                    },
                    &[],
                ) == Some(*subgraph)
        })
        .filter(|subgraph| seen.insert((&subgraph.behavior_graph, &subgraph.anim_paths)))
        .collect()
}

/// A draw ends once the weapon graph is in the state it leaves on `unEquip`. For every weapon
/// subgraph the player can be given, the animator's normal draw must end so before the transition
/// timeout, and its draw after the Pip-Boy so that a holster asked for 0.1 s after the lower hides
/// the weapon within 3 s: a draw that only the 5 s timeout ends hid the baseball bat 5.05 s after
/// the ask, and the slowest holster here, the Fat Man's, takes 1.9 s.
#[test]
#[ignore = "needs the converted first-person behaviors, clips and database in the install"]
fn every_weapon_graph_ends_its_draws_in_its_ready_state_before_the_transition_timeout() {
    const HOLSTER_HIDES_WITHIN_SECONDS: f32 = 3.0;
    const SECONDS_AFTER_LOWER: f32 = 0.1;
    let install = Install::open();
    let selector = install.selector();
    let subgraphs = player_weapon_subgraphs(&selector);
    assert!(
        !subgraphs.is_empty(),
        "the player race has no weapon subgraphs"
    );
    let mut failures = Vec::new();
    for subgraph in &subgraphs {
        let what = format!("{} {:?}", subgraph.behavior_graph, subgraph.anim_paths);
        let mut animator =
            load_first_person_animation(&install.assets, &install.db, GraphSeed::Fixed)
                .expect("first-person animation")
                .animator;
        let equip = ActorCommand::Equip {
            keywords: subgraph.target_keywords.clone(),
        };
        let drawn = seconds_until(
            &mut animator,
            &[equip],
            &ActorEvent::EquipComplete,
            TRANSITION_TIMEOUT_SECONDS + 1.0,
        );
        let raised = seconds_until(
            &mut animator,
            &[ActorCommand::PipboyOpen],
            &ActorEvent::PipboyRaised,
            TRANSITION_TIMEOUT_SECONDS,
        );
        let lowered = seconds_until(
            &mut animator,
            &[ActorCommand::PipboyClose],
            &ActorEvent::PipboyLowered,
            TRANSITION_TIMEOUT_SECONDS,
        );
        idle(&mut animator, SECONDS_AFTER_LOWER);
        let holstered = seconds_until(
            &mut animator,
            &[ActorCommand::Sheathe],
            &ActorEvent::WeaponHidden,
            HOLSTER_HIDES_WITHIN_SECONDS,
        );
        eprintln!(
            "{what}: drawn after {drawn:?} s, Pip-Boy raised {raised:?} s, lowered {lowered:?} s, holstered {holstered:?} s after the ask"
        );
        if drawn.is_none_or(|seconds| seconds >= TRANSITION_TIMEOUT_SECONDS)
            || raised.is_none()
            || lowered.is_none()
            || holstered.is_none()
        {
            failures.push(what);
        }
    }
    assert!(
        failures.is_empty(),
        "weapon graphs whose draws end only by the timeout: {failures:#?}"
    );
}

const HUNTING_RIFLE: &str = "04F46A:Fallout4.esm";
/// How long after the weapon is asked for a seed must play no visible fidget to be offered for a
/// replay: twice the 30 s of a test action, so that a replay whose action starts up to 30 s after
/// the draw is covered too.
const SEED_WATCH_SECONDS: f32 = 60.0;
/// The weapons a replay equips with `OPENFO4_DEV_EQUIP`, or `None` for the unarmed player.
const SEED_TABLE_WEAPONS: [(&str, Option<&str>); 3] = [
    ("10mm pistol", Some(TEN_MM)),
    ("hunting rifle", Some(HUNTING_RIFLE)),
    ("unarmed", None),
];
/// Seeds that play no visible fidget within [`SEED_WATCH_SECONDS`] on every weapon of
/// [`SEED_TABLE_WEAPONS`], as `seed_table_for_replays_of_each_weapon` prints them.
const QUIET_SEEDS: [u64; 8] = [0, 2, 3, 4, 5, 8, 9, 11];
/// When the default seed first plays a visible fidget after the draw of the 10mm and of the
/// hunting rifle, in seconds; the unarmed idle has none. These are graph times from the moment
/// the weapon is asked for, not replay times: `OPENFO4_DEV_EQUIP` equips and draws the weapon at
/// boot, so the graph has already run about 5.9 to 7.1 s (load dependent) when the replay
/// timeline starts, and the same fidget comes about 15 to 16 s into the replay, varying by run.
const DEFAULT_SEED_FIRST_FIDGET: [(Option<&str>, f32); 2] =
    [(Some(TEN_MM), 22.15), (Some(HUNTING_RIFLE), 21.47)];

/// The time of the first visible fidget (B or C) within `seconds` of a player standing still,
/// with `weapon` asked for at the first tick, under `seed`; `None` when the idle plays none in
/// that time.
fn first_visible_fidget(
    install: &Install,
    weapon: Option<&str>,
    seed: GraphSeed,
    seconds: f32,
) -> Option<f32> {
    let mut animator = load_first_person_animation(&install.assets, &install.db, seed)
        .expect("first-person animation")
        .animator;
    let equip: Vec<ActorCommand> = weapon
        .map(|weapon| ActorCommand::Equip {
            keywords: install.weapon_keywords(weapon),
        })
        .into_iter()
        .collect();
    (0..(seconds / TICK_SECONDS).round() as usize).find_map(|tick| {
        let commands = if tick == 0 { &equip[..] } else { &[] };
        animator
            .tick(TICK_SECONDS, &standing_still(), commands, &mut Vec::new())
            .expect("animator tick");
        let leaf = animator.active_state_path().last()?;
        VISIBLE_FIDGETS
            .contains(&&**leaf)
            .then(|| (tick + 1) as f32 * TICK_SECONDS)
    })
}

/// Prints, per weapon, when the default seed first fidgets and the first seeds from 0 on that
/// play no visible fidget within [`SEED_WATCH_SECONDS`]; the table of `shot-input-replay_usage.md`
/// is this output.
#[test]
#[ignore = "needs the converted first-person behaviors and clips in the install"]
fn seed_table_for_replays_of_each_weapon() {
    const SEEDS_WANTED: usize = 12;
    let install = Install::open();
    for (name, weapon) in SEED_TABLE_WEAPONS {
        let default = first_visible_fidget(&install, weapon, GraphSeed::Fixed, SEED_WATCH_SECONDS);
        let quiet: Vec<u64> = (0..)
            .filter(|&seed| {
                first_visible_fidget(
                    &install,
                    weapon,
                    GraphSeed::Requested(seed),
                    SEED_WATCH_SECONDS,
                )
                .is_none()
            })
            .take(SEEDS_WANTED)
            .collect();
        eprintln!("{name}: default seed first fidget {default:?} s; quiet seeds {quiet:?}");
    }
}

#[test]
#[ignore = "needs the converted first-person behaviors and clips in the install"]
fn the_documented_seeds_play_no_visible_fidget_and_the_default_seed_plays_its_first_when_documented()
 {
    let install = Install::open();
    for (name, weapon) in SEED_TABLE_WEAPONS {
        for seed in QUIET_SEEDS {
            assert_eq!(
                first_visible_fidget(
                    &install,
                    weapon,
                    GraphSeed::Requested(seed),
                    SEED_WATCH_SECONDS
                ),
                None,
                "{name}, seed {seed}"
            );
        }
    }
    for (weapon, documented) in DEFAULT_SEED_FIRST_FIDGET {
        let first = first_visible_fidget(&install, weapon, GraphSeed::Fixed, SEED_WATCH_SECONDS)
            .unwrap_or_else(|| panic!("{weapon:?}: no fidget under the default seed"));
        assert!(
            (first - documented).abs() < TICK_SECONDS,
            "{weapon:?}: first fidget at {first} s, documented {documented} s"
        );
    }
}
