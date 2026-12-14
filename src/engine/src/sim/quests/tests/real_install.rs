//! A new game on the converted installation's catalog, with the direct filler and no script
//! variables. Structural outcomes only: the data is rebuilt as the installer changes, so no counts
//! are asserted; the summary is printed.
//!
//! Run with `cargo test --lib sim::quests::tests::real_install -- --ignored --nocapture`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::assets::db::quests::{AliasFill, QuestCatalog, QuestStage};
use crate::assets::db::test_support::installed_database;
use crate::assets::world_clock_start::load_world_clock;
use crate::conditions::{ConditionError, evaluate};
use crate::sim::globals::GlobalStore;
use crate::sim::quests::errors::{AliasFillCause, StartError};
use crate::sim::quests::events::QuestEvent;
use crate::sim::quests::facts::RefTypes;
use crate::sim::quests::keys::QuestKey;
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

/// The outcome of one failed start, as the summary groups it.
fn outcome_label(catalog: &QuestCatalog, error: &StartError) -> String {
    match error {
        StartError::AliasNotFilled { alias, cause } => {
            let fill = catalog
                .alias(alias.quest().as_str(), alias.alias_id())
                .map_or("missing alias", |record| fill_type(&record.fill));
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

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn a_new_game_on_the_real_catalog_runs_blocks_or_defers_every_start_game_quest() {
    let db = installed_database();
    let catalog = Arc::new(
        db.get_quest_catalog()
            .unwrap()
            .expect("the database has the quest tables"),
    );
    let globals = GlobalStore::new(db.get_globals().unwrap());
    let facts = RefTypes::from_placed_actors(&db.get_placed_actors().unwrap());
    let clock = load_world_clock(&db).unwrap();
    let mut system = QuestSystem::default();
    system.install(Arc::clone(&catalog));
    system.sink_mut().set_recording(true);
    let world = WorldInputs {
        globals: &globals,
        clock: &clock,
        facts: &facts,
    };
    let scripts = ScriptContext::without_scripts();

    let failures = system.begin_new_game(&world, &scripts);

    let records = system.sink_mut().drain_script_events();
    assert!(
        records
            .windows(2)
            .all(|pair| pair[1].seq == pair[0].seq + 1),
        "sequence numbers have gaps"
    );
    let events: Vec<QuestEvent> = records.into_iter().map(|record| record.event).collect();
    assert_event_order(&catalog, &events);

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
            outcome_label(&catalog, error)
        } else {
            assert!(running, "{} neither runs nor failed", quest.label());
            "running".to_owned()
        };
        *outcomes.entry(label).or_default() += 1;
    }
    println!("start-game quests by outcome:");
    for (label, count) in &outcomes {
        println!("  {count:5}  {label}");
    }

    let mut unanswered: BTreeMap<String, usize> = BTreeMap::new();
    {
        let view = system.condition_view(&world, &scripts);
        for quest in catalog.quests.values() {
            for stage in quest.stages.values() {
                for entry in &stage.log_entries {
                    let label = match evaluate(&entry.conditions, &view) {
                        Ok(_) => continue,
                        Err(ConditionError::ScriptVariableUnanswered { .. }) => {
                            "script variable".to_owned()
                        }
                        Err(ConditionError::UnsupportedFunction(function)) => {
                            format!("unsupported function {function}")
                        }
                        Err(other) => format!("{other}"),
                    };
                    *unanswered.entry(label).or_default() += 1;
                }
            }
        }
    }
    println!("log entries left out after the new game, by reason:");
    for (label, count) in &unanswered {
        println!("  {count:5}  {label}");
    }
    println!(
        "log entries left out during the new game: {}",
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
