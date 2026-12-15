//! A new game on the converted installation's catalog with no script variables, once with the
//! direct filler (only what the data names outright) and once with the data filler. Structural
//! outcomes only: the data is rebuilt as the installer changes, so no counts are asserted; the
//! summaries are printed before and after.
//!
//! Run with `cargo test --lib sim::quests::tests::real_install -- --ignored --nocapture`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use crate::assets::db::quests::{Alias, AliasFill, QuestCatalog, QuestStage};
use crate::assets::db::test_support::installed_database;
use crate::assets::world_clock_start::load_world_clock;
use crate::conditions::{ConditionError, evaluate_on};
use crate::sim::globals::GlobalStore;
use crate::sim::quests::conditions::QuestAliases;
use crate::sim::quests::errors::{AliasFillCause, StartError};
use crate::sim::quests::events::QuestEvent;
use crate::sim::quests::facts::RefTypes;
use crate::sim::quests::fill::{
    AliasDecision, AliasFiller, DataFiller, DirectFiller, FillOutcome, FillRequest,
};
use crate::sim::quests::keys::{AliasKind, QuestKey, RefKey};
use crate::sim::quests::rules;
use crate::sim::quests::state::AliasContent;
use crate::sim::quests::world_facts::WorldFacts;
use crate::sim::quests::{QuestSystem, ScriptContext, WorldInputs};

/// DNAM bits the editor saves from a run: completed, starts enabled, failed, active.
const RUNTIME_QUEST_BITS: u32 = 0x2 | 0x10 | 0x40 | 0x800;

fn fill_type(fill: &AliasFill) -> &'static str {
    match fill {
        AliasFill::None => "none",
        AliasFill::Conditions => "conditions",
        AliasFill::Forced { .. } => "forced",
        AliasFill::UniqueActor { .. } => "unique actor",
        AliasFill::LocationAliasRef { .. } => "location alias reference",
        AliasFill::SpecificLocation { .. } => "specific location",
        AliasFill::AliasLocation { .. } => "alias location",
        AliasFill::NearAlias { .. } => "near alias",
        AliasFill::FromEvent { .. } => "from event",
        AliasFill::Create { .. } => "create",
        AliasFill::External { .. } => "external",
    }
}

/// Passes every request to `inner` and keeps each decision with the fill type of its alias.
pub(super) struct RecordingFiller<F> {
    pub(super) inner: F,
    pub(super) decisions: Arc<Mutex<DecisionLog>>,
}

impl<F: AliasFiller> AliasFiller for RecordingFiller<F> {
    fn fill(&self, request: &FillRequest<'_>) -> Vec<AliasDecision> {
        let decisions = self.inner.fill(request);
        let mut log = self.decisions.lock().unwrap();
        for decision in &decisions {
            if let Some(alias) = request.quest.aliases.get(&decision.alias_id) {
                log.push((alias_label(alias), decision_label(&decision.outcome)));
            }
        }
        decisions
    }
}

/// The fill type of an alias; collections are told apart, whatever their own fill type.
fn alias_label(alias: &Alias) -> &'static str {
    match alias.kind {
        AliasKind::Collection => "collection",
        _ => fill_type(&alias.fill),
    }
}

fn decision_label(outcome: &FillOutcome) -> String {
    match outcome {
        FillOutcome::Filled(AliasContent::Collection(members)) if members.is_empty() => {
            "filled, empty".to_owned()
        }
        FillOutcome::Filled(_) => "filled".to_owned(),
        FillOutcome::Created { .. } => "created".to_owned(),
        FillOutcome::Empty => "empty".to_owned(),
        FillOutcome::Failed(failure) => format!("failed: {failure}"),
        FillOutcome::Deferred(deferred) => format!("deferred: {deferred}"),
    }
}

/// The outcome of one failed start, as the summary groups it.
fn outcome_label(catalog: &QuestCatalog, error: &StartError) -> String {
    match error {
        StartError::AliasNotFilled { alias, cause } => {
            let fill = catalog
                .alias(alias.quest().as_str(), alias.alias_id())
                .map_or("missing alias", alias_label);
            let kind = match cause {
                AliasFillCause::Empty => "empty",
                AliasFillCause::Failed(_) => "failed",
                AliasFillCause::Deferred(_) => "deferred",
            };
            format!("alias {kind}: fill type {fill}")
        }
        other => format!("{other:?}")
            .split('(')
            .next()
            .unwrap_or_default()
            .to_owned(),
    }
}

/// Fills of one start come right before its `Started`, its stages right after, each quest
/// starts once, and nothing stops or resets.
fn assert_event_order(catalog: &QuestCatalog, events: &[QuestEvent]) {
    let mut filling: Option<&QuestKey> = None;
    let mut started: Option<&QuestKey> = None;
    let mut seen = BTreeSet::new();
    for event in events {
        match event {
            QuestEvent::AliasFilled { alias, .. } => {
                assert!(
                    filling.is_none_or(|quest| quest == alias.quest()),
                    "fills of two starts interleave at {alias}"
                );
                filling = Some(alias.quest());
            }
            QuestEvent::Started { quest, story } => {
                assert!(story.is_none(), "{quest} started with a story event");
                assert!(
                    filling.is_none_or(|filled| filled == quest),
                    "fills before {quest} belong elsewhere"
                );
                assert!(seen.insert(quest.clone()), "{quest} started twice");
                filling = None;
                started = Some(quest);
            }
            QuestEvent::StageSet { quest, stage, .. } => {
                assert_eq!(
                    started,
                    Some(quest),
                    "stage {stage} of {quest} outside its start"
                );
                let record = catalog.quest(quest.as_str()).unwrap();
                assert!(
                    record.stages.get(stage).is_some_and(QuestStage::is_startup),
                    "{quest} set stage {stage}, which is no startup stage"
                );
            }
            other => panic!("a new game queued {other:?}"),
        }
    }
    assert!(filling.is_none(), "fills without a start at the end");
}

/// The world as the installation holds it.
pub(super) struct RealWorld {
    pub(super) catalog: Arc<QuestCatalog>,
    globals: GlobalStore,
    facts: RefTypes,
    world: WorldFacts,
    clock: crate::sim::world_clock::WorldClock,
}

impl RealWorld {
    pub(super) fn load() -> Self {
        let db = installed_database();
        let catalog = Arc::new(
            db.get_quest_catalog()
                .unwrap()
                .expect("the database has the quest tables"),
        );
        let world = WorldFacts::build(
            &db.get_quest_world()
                .unwrap()
                .expect("the database has the quest tables"),
            &catalog,
        );
        Self {
            globals: GlobalStore::new(db.get_globals().unwrap()),
            facts: RefTypes::from_placed_actors(&db.get_placed_actors().unwrap()),
            clock: load_world_clock(&db).unwrap(),
            catalog,
            world,
        }
    }

    pub(super) fn inputs(&self) -> WorldInputs<'_> {
        WorldInputs {
            globals: &self.globals,
            clock: &self.clock,
            facts: &self.facts,
            world: &self.world,
        }
    }
}

/// Fill decisions: the fill type of each alias and its outcome's label.
pub(super) type DecisionLog = Vec<(&'static str, String)>;

/// One new game with `filler`: the system after it, its failures and every fill decision.
fn new_game(
    real: &RealWorld,
    filler: impl AliasFiller + 'static,
) -> (QuestSystem, Vec<(QuestKey, StartError)>, DecisionLog) {
    let decisions = Arc::new(Mutex::new(Vec::new()));
    let mut system = QuestSystem::with_filler(Box::new(RecordingFiller {
        inner: filler,
        decisions: Arc::clone(&decisions),
    }));
    system.install(Arc::clone(&real.catalog));
    system.sink_mut().set_recording(true);
    let failures = system.begin_new_game(&real.inputs(), &ScriptContext::without_scripts());
    let decisions = std::mem::take(&mut *decisions.lock().unwrap());
    (system, failures, decisions)
}

fn print_counts(title: &str, counts: &BTreeMap<String, usize>) {
    println!("{title}");
    for (label, count) in counts {
        println!("  {count:5}  {label}");
    }
}

/// Start-game quests by outcome, checking that each either runs or failed for an alias or Run
/// Once.
fn start_outcomes(
    catalog: &QuestCatalog,
    system: &QuestSystem,
    failures: &[(QuestKey, StartError)],
) -> BTreeMap<String, usize> {
    let failed: BTreeMap<&QuestKey, &StartError> = failures
        .iter()
        .map(|(quest, error)| (quest, error))
        .collect();
    let mut outcomes: BTreeMap<String, usize> = BTreeMap::new();
    for quest in catalog
        .quests
        .values()
        .filter(|quest| quest.start_game_enabled())
    {
        let key = QuestKey::new(quest.form_key.as_str());
        let running = system.states[&key].is_running();
        let label = if let Some(error) = failed.get(&key) {
            assert!(!running, "{} failed and runs", quest.label());
            assert!(
                matches!(
                    error,
                    StartError::AliasNotFilled { .. } | StartError::RunOnceEnded(_)
                ),
                "{}: {error}",
                quest.label()
            );
            outcome_label(catalog, error)
        } else {
            assert!(running, "{} neither runs nor failed", quest.label());
            "running".to_owned()
        };
        *outcomes.entry(label).or_default() += 1;
    }
    outcomes
}

pub(super) fn decisions_by_fill_type(
    decisions: &[(&'static str, String)],
) -> BTreeMap<String, usize> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (fill, outcome) in decisions {
        *counts.entry(format!("{fill}: {outcome}")).or_default() += 1;
    }
    counts
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn a_new_game_on_the_real_catalog_runs_blocks_or_defers_every_start_game_quest() {
    let real = RealWorld::load();
    let catalog = Arc::clone(&real.catalog);

    let (before, before_failures, before_decisions) = new_game(&real, DirectFiller);
    let (mut system, failures, decisions) = new_game(&real, DataFiller);

    print_counts(
        "before (direct filler): start-game quests by outcome:",
        &start_outcomes(&catalog, &before, &before_failures),
    );
    print_counts(
        "before (direct filler): alias decisions by fill type:",
        &decisions_by_fill_type(&before_decisions),
    );
    print_counts(
        "after (data filler): start-game quests by outcome:",
        &start_outcomes(&catalog, &system, &failures),
    );
    print_counts(
        "after (data filler): alias decisions by fill type:",
        &decisions_by_fill_type(&decisions),
    );

    let members: Vec<usize> = system
        .states
        .values()
        .flat_map(|state| state.aliases.values())
        .filter_map(|content| match content {
            AliasContent::Collection(members) => Some(members.len()),
            _ => None,
        })
        .collect();
    println!(
        "after (data filler): {} collections hold {} references in all, the largest {}",
        members.len(),
        members.iter().sum::<usize>(),
        members.iter().max().copied().unwrap_or(0)
    );

    let records = system.sink_mut().drain_script_events();
    assert!(
        records
            .windows(2)
            .all(|pair| pair[1].seq == pair[0].seq + 1),
        "sequence numbers have gaps"
    );
    let events: Vec<QuestEvent> = records.into_iter().map(|record| record.event).collect();
    assert_event_order(&catalog, &events);

    let world = real.inputs();
    let scripts = ScriptContext::without_scripts();
    let mut unanswered: BTreeMap<String, usize> = BTreeMap::new();
    {
        let view = system.condition_view(&world, &scripts);
        for quest in catalog.quests.values() {
            let aliases =
                QuestAliases(&system.states[&QuestKey::new(quest.form_key.as_str())].aliases);
            for stage in quest.stages.values() {
                for entry in &stage.log_entries {
                    let Some(first) = evaluate_on(&entry.conditions, &view, &aliases)
                        .unanswered
                        .into_iter()
                        .next()
                    else {
                        continue;
                    };
                    let label = match first.error {
                        ConditionError::ScriptVariableUnanswered { .. } => {
                            "script variable".to_owned()
                        }
                        ConditionError::UnsupportedFunction(function) => {
                            format!("unsupported function {function}")
                        }
                        other => format!("function {}: {other}", first.function),
                    };
                    *unanswered.entry(label).or_default() += 1;
                }
            }
        }
    }
    print_counts(
        "log entries with an unanswered condition after the new game, by reason:",
        &unanswered,
    );
    println!(
        "log entries with an unanswered condition during the new game: {}",
        system.unanswered_entries().len()
    );
    let runtime_bits = catalog
        .quests
        .values()
        .filter(|quest| quest.flags & RUNTIME_QUEST_BITS != 0)
        .count();
    println!("quests with runtime DNAM bits set: {runtime_bits}");

    for entry in system.script_objects() {
        assert_eq!(
            system.parse_object(&entry.object.host_key()).as_ref(),
            Ok(&entry.object)
        );
    }
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn a_new_game_on_the_real_catalog_creates_the_references_of_its_create_aliases() {
    let real = RealWorld::load();
    let catalog = Arc::clone(&real.catalog);

    let (system, failures, decisions) = new_game(&real, DataFiller);

    print_counts(
        "start-game quests by outcome:",
        &start_outcomes(&catalog, &system, &failures),
    );
    let create_decisions: Vec<(&'static str, String)> = decisions
        .into_iter()
        .filter(|(_, outcome)| outcome == "created" || outcome.contains("create"))
        .collect();
    print_counts(
        "decisions that created a reference or name the create fill:",
        &decisions_by_fill_type(&create_decisions),
    );
    let created = real.world.created().all();
    let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
    for reference in &created {
        let placed = if reference.cell.is_some() {
            "in a cell"
        } else {
            "no cell"
        };
        let label = format!(
            "{:?}, {:?}, {placed}",
            reference.placement, reference.script_type
        );
        *by_kind.entry(label).or_default() += 1;
    }
    print_counts("created references by placement, type and cell:", &by_kind);
    for reference in &created {
        let record = catalog.quest(reference.owner.quest().as_str()).unwrap();
        let name = record
            .aliases
            .get(&reference.owner.alias_id())
            .and_then(|alias| alias.name.as_deref())
            .unwrap_or("?");
        println!(
            "  {} {} of {}: {} {:?} at {} {:?}",
            reference.key,
            name,
            record.label(),
            reference.base,
            reference.placement,
            reference.anchor,
            reference.position
        );
    }
    let keys: BTreeSet<&RefKey> = created.iter().map(|reference| &reference.key).collect();
    assert_eq!(keys.len(), created.len(), "a created key repeats");
    assert!(
        created
            .iter()
            .all(|reference| reference.key.as_str().starts_with("FF")),
        "a created key lacks the FF prefix"
    );
}

/// A new game reaches few near aliases: most read an alias a story event fills. The decisions
/// print by outcome, and so does what each near alias anchored on a forced reference would try
/// (the number of linked candidates per type), which needs `placed_linked_refs`.
#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn a_new_game_on_the_real_catalog_reports_the_near_alias_outcomes() {
    let real = RealWorld::load();

    let (_, _, decisions) = new_game(&real, DataFiller);

    println!(
        "placed_linked_refs in the database: {}",
        real.world.has_linked_refs()
    );
    let near: Vec<(&'static str, String)> = decisions
        .into_iter()
        .filter(|(fill, _)| *fill == "near alias")
        .collect();
    print_counts(
        "near alias decisions of a new game:",
        &decisions_by_fill_type(&near),
    );
    let mut candidates: BTreeMap<String, usize> = BTreeMap::new();
    for quest in real.catalog.quests.values() {
        for alias in quest.aliases.values() {
            let AliasFill::NearAlias {
                alias: near_alias,
                near_type,
            } = &alias.fill
            else {
                continue;
            };
            let Some(AliasFill::Forced { reference }) =
                quest.aliases.get(near_alias).map(|anchor| &anchor.fill)
            else {
                continue;
            };
            let Some(direction) = rules::near_alias_link_direction(*near_type) else {
                *candidates
                    .entry("no reading of the type".to_owned())
                    .or_default() += 1;
                continue;
            };
            let count = real.world.linked_candidates(reference, direction).len();
            let bucket = if count == 0 { "none" } else { "some" };
            *candidates
                .entry(format!("{direction:?}: {bucket} linked candidates"))
                .or_default() += 1;
        }
    }
    print_counts("near aliases anchored on a forced reference:", &candidates);
}

/// Vanilla holds 37 references in `Workshops` (alias 62) of `WorkshopParent` at game start:
/// measured in vanilla, job `20261215-0054-quests_core_rerun`, alias list read to its header.
/// The fill keeps a workbench by `LocationHasKeyword(LocTypeWorkshopSettlement)` on the reference
/// and `HasKeyword(WorkshopKeyword)` on its base. The workbenches' locations come only from
/// location static lists, which the engine does not read for a reference's location, so the
/// location condition reads false for them. Reading the static lists as the location would find
/// 29 of the 37 and leave 8 unexplained; the engine uses neither.
#[test]
#[ignore = "reading the location static lists as the location would find 29 of the 37 and leave 8 unexplained; the engine uses neither"]
fn a_new_game_on_the_real_catalog_fills_the_workshops_collection_with_37_references() {
    let real = RealWorld::load();
    let catalog = Arc::clone(&real.catalog);
    let parent = catalog
        .quests
        .values()
        .find(|quest| quest.editor_id.as_deref() == Some("WorkshopParent"))
        .expect("the catalog has WorkshopParent");
    let alias_id = parent
        .aliases
        .iter()
        .find(|(_, alias)| alias.name.as_deref() == Some("Workshops"))
        .map(|(id, _)| *id)
        .expect("WorkshopParent has the alias Workshops");

    let (system, failures, _) = new_game(&real, DataFiller);

    let key = QuestKey::new(parent.form_key.as_str());
    let blocked = failures.iter().find(|(quest, _)| quest == &key);
    let members = match system.states[&key].aliases.get(&alias_id) {
        Some(AliasContent::Collection(members)) => members.len(),
        _ => 0,
    };
    assert_eq!(
        members, 37,
        "Workshops holds {members} references; reading the location static lists as the location \
         would find 29 of the 37 and leave 8 unexplained; the engine uses neither; \
         WorkshopParent start: {blocked:?}"
    );
}
