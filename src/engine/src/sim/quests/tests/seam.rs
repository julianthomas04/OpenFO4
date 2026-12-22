use std::sync::Arc;

use crate::assets::db::quests::{AliasFill, OwnerQuests, QuestCatalog};
use crate::sim::quests::QuestSystem;
use crate::sim::quests::errors::{InstanceGlobalError, OwnerLookupError, ResolveError};
use crate::sim::quests::facts::{PLAYER_REF, RefTypes};
use crate::sim::quests::keys::{AliasKind, RefKey, RefScriptType, ScriptObject, ScriptObjectEntry};
use crate::sim::quests::state::AliasContent;
use crate::sim::quests::test_support::*;

fn two_quests() -> Vec<crate::assets::db::quests::Quest> {
    let first = with_alias(
        with_alias(
            quest(Q1, START_GAME_ENABLED),
            9,
            AliasKind::Collection,
            0,
            AliasFill::Conditions,
        ),
        2,
        AliasKind::Reference,
        0,
        AliasFill::Conditions,
    );
    let second = with_alias(
        quest(Q2, 0),
        0,
        AliasKind::Location,
        0,
        AliasFill::Conditions,
    );
    vec![second, first]
}

fn alias_object(quest: &str, alias_id: u32, kind: AliasKind) -> ScriptObject {
    ScriptObject::Alias {
        key: ak(quest, alias_id),
        kind,
    }
}

#[test]
fn a_quest_form_resolves_to_the_quest_and_a_value_with_an_alias_to_that_quests_alias() {
    let harness = Harness::plain(two_quests());
    let system = &harness.system;

    assert_eq!(
        system.resolve_object(Q1, None),
        Ok(ScriptObject::Quest(qk(Q1)))
    );
    assert_eq!(
        system.resolve_object(Q2, Some(0)),
        Ok(alias_object(Q2, 0, AliasKind::Location))
    );
    assert_eq!(
        system.resolve_object(Q1, Some(9)),
        Ok(alias_object(Q1, 9, AliasKind::Collection))
    );
}

#[test]
fn a_negative_or_missing_alias_id_is_an_unknown_alias() {
    let harness = Harness::plain(two_quests());

    for alias_id in [-1, 5] {
        assert_eq!(
            harness.system.resolve_object(Q1, Some(alias_id)),
            Err(ResolveError::UnknownAlias {
                quest: qk(Q1),
                alias_id
            })
        );
    }
}

#[test]
fn a_form_that_is_not_a_quest_resolves_to_not_a_quest_with_or_without_an_alias() {
    let harness = Harness::plain(two_quests());

    for alias in [None, Some(1)] {
        assert_eq!(
            harness.system.resolve_object(R1, alias),
            Err(ResolveError::NotAQuest {
                form_key: R1.into()
            })
        );
    }
}

#[test]
fn get_alias_on_an_unknown_quest_names_the_quest() {
    let harness = Harness::plain(two_quests());

    assert_eq!(
        harness.system.get_alias(&qk(Q3), 0),
        Err(ResolveError::UnknownQuest(qk(Q3)))
    );
    assert_eq!(
        harness.system.get_alias(&qk(Q1), 2),
        Ok(alias_object(Q1, 2, AliasKind::Reference))
    );
}

#[test]
fn every_listed_script_object_parses_back_from_its_host_key() {
    let harness = Harness::plain(two_quests());

    for entry in harness.system.script_objects() {
        assert_eq!(
            harness.system.parse_object(&entry.object.host_key()),
            Ok(entry.object.clone())
        );
    }
}

#[test]
fn host_keys_that_name_nothing_or_are_malformed_are_rejected() {
    let harness = Harness::plain(two_quests());
    let system = &harness.system;

    assert_eq!(
        system.parse_object(R1),
        Err(ResolveError::NotAQuest {
            form_key: R1.into()
        })
    );
    assert_eq!(
        system.parse_object(&format!("{Q1}#alias")),
        Err(ResolveError::MalformedKey {
            key: format!("{Q1}#alias")
        })
    );
    assert_eq!(
        system.parse_object(&format!("{Q1}#alias77")),
        Err(ResolveError::UnknownAlias {
            quest: qk(Q1),
            alias_id: 77
        })
    );
}

#[test]
fn a_quest_whose_key_contains_the_alias_separator_parses_as_that_quest() {
    let odd = "000805:Odd#alias.esm";
    let harness = Harness::plain(vec![with_alias(
        quest(odd, 0),
        3,
        AliasKind::Reference,
        0,
        AliasFill::Conditions,
    )]);

    assert_eq!(
        harness.system.parse_object(odd),
        Ok(ScriptObject::Quest(qk(odd)))
    );
    assert_eq!(
        harness.system.parse_object(&format!("{odd}#alias3")),
        Ok(alias_object(odd, 3, AliasKind::Reference))
    );
}

#[test]
fn the_listing_has_quests_in_key_order_each_followed_by_its_aliases_in_id_order() {
    let harness = Harness::plain(two_quests());

    let listing: Vec<ScriptObjectEntry> = harness.system.script_objects().collect();

    let entry = |object, start_game_enabled| ScriptObjectEntry {
        object,
        start_game_enabled,
    };
    assert_eq!(
        listing,
        [
            entry(ScriptObject::Quest(qk(Q1)), true),
            entry(alias_object(Q1, 2, AliasKind::Reference), true),
            entry(alias_object(Q1, 9, AliasKind::Collection), true),
            entry(ScriptObject::Quest(qk(Q2)), false),
            entry(alias_object(Q2, 0, AliasKind::Location), false),
        ]
    );
}

#[test]
fn the_listing_is_empty_before_a_catalog_is_installed() {
    assert_eq!(QuestSystem::default().script_objects().count(), 0);
}

#[test]
fn the_aliases_holding_a_reference_include_collections_and_end_with_the_stop() {
    let filler = ScriptedFiller::default().with(Q1, 2, filled_ref(R1)).with(
        Q1,
        9,
        crate::sim::quests::fill::FillOutcome::Filled(AliasContent::Collection(vec![
            object_ref(R2),
            object_ref(R1),
        ])),
    );
    let mut harness = Harness::new(two_quests(), filler);
    harness.start(Q1).unwrap();

    assert_eq!(
        harness.system.aliases_holding(&RefKey::new(R1)),
        [
            (ak(Q1, 2), AliasKind::Reference),
            (ak(Q1, 9), AliasKind::Collection)
        ]
    );
    harness.stop(Q1);
    assert_eq!(harness.system.aliases_holding(&RefKey::new(R1)), []);
}

#[test]
fn reference_types_come_from_the_actor_index_else_from_the_alias_that_holds_the_reference() {
    let mut harness = Harness::plain(two_quests());
    harness.start(Q1).unwrap();
    harness
        .system
        .force_ref_to(&ak(Q1, 2), &object_ref(R2))
        .unwrap();
    let facts = RefTypes::new([RefKey::new(R1)]);
    let type_of = |key| harness.system.ref_script_type(&RefKey::new(key), &facts);

    assert_eq!(type_of(PLAYER_REF), Some(RefScriptType::Actor));
    assert_eq!(type_of(R1), Some(RefScriptType::Actor));
    assert_eq!(type_of(R2), Some(RefScriptType::ObjectReference));
    assert_eq!(type_of(R3), None);
}

#[test]
fn owner_lookups_tell_a_known_form_without_a_quest_from_an_unknown_form() {
    let mut system = QuestSystem::default();
    let owners = || -> OwnerQuests {
        [
            ("S1".to_owned(), Some(Q1.to_owned())),
            ("S2".to_owned(), None),
        ]
        .into_iter()
        .collect()
    };
    system.install(Arc::new(QuestCatalog {
        scene_quests: owners(),
        topic_info_quests: owners(),
        package_quests: owners(),
        ..QuestCatalog::default()
    }));

    for lookup in [
        QuestSystem::scene_owner,
        QuestSystem::topic_info_owner,
        QuestSystem::package_owner,
    ] {
        assert_eq!(lookup(&system, "S1"), Ok(qk(Q1)));
        assert_eq!(
            lookup(&system, "S2"),
            Err(OwnerLookupError::NoOwner("S2".into()))
        );
        assert_eq!(
            lookup(&system, "S3"),
            Err(OwnerLookupError::UnknownForm("S3".into()))
        );
    }
}

#[test]
fn a_quest_is_found_by_its_editor_id_in_any_case() {
    let mut record = quest(Q1, 0);
    record.editor_id = Some("TestQuestOne".into());
    let harness = Harness::plain(vec![record]);

    assert_eq!(
        harness.system.quest_by_editor_id("testquestONE"),
        Some(qk(Q1))
    );
    assert_eq!(harness.system.quest_by_editor_id("TestQuestTwo"), None);
}

#[test]
fn an_instance_global_is_kept_only_for_a_global_the_quest_text_reads() {
    let mut record = quest(Q1, 0);
    record.text_globals = vec![COUNTER.into()];
    let mut harness = Harness::plain(vec![record]);
    let Harness { globals, clock, .. } = &mut harness;
    globals.set(COUNTER, 6.0, clock).unwrap();

    let update = |harness: &mut Harness, quest: &str, global: &str| {
        harness.run(|system, world, _| system.update_instance_global(&qk(quest), global, world))
    };

    assert_eq!(update(&mut harness, Q1, COUNTER), Ok(true));
    assert_eq!(update(&mut harness, Q1, GAME_HOUR), Ok(false));
    assert_eq!(
        update(&mut harness, Q1, "FFFFFF:Test.esm"),
        Err(InstanceGlobalError::UnknownGlobal("FFFFFF:Test.esm".into()))
    );
    assert_eq!(
        update(&mut harness, Q2, COUNTER),
        Err(InstanceGlobalError::UnknownQuest(qk(Q2)))
    );
    let snapshots = &harness.state(Q1).instance_globals;
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots.get(COUNTER), Some(&6.0));
}

#[test]
fn the_state_view_shows_the_highest_done_stage_as_the_current_stage() {
    let record = with_stage(with_stage(quest(Q1, 0), 10, 0, vec![]), 20, 0, vec![]);
    let mut harness = Harness::plain(vec![record]);
    harness.start(Q1).unwrap();
    harness.set_stage(Q1, 20).unwrap();
    harness.set_stage(Q1, 10).unwrap();

    let view = harness.system.state_view(&qk(Q1)).unwrap();

    assert_eq!(view.current_stage, 20);
}

#[test]
fn the_state_view_lists_the_filled_aliases_in_record_order() {
    let filler = ScriptedFiller::default().with(Q1, 2, filled_ref(R1)).with(
        Q1,
        9,
        crate::sim::quests::fill::FillOutcome::Filled(AliasContent::Collection(vec![object_ref(
            R2,
        )])),
    );
    let mut harness = Harness::new(two_quests(), filler);
    harness.start(Q1).unwrap();

    let view = harness.system.state_view(&qk(Q1)).unwrap();

    assert!(view.running);
    let ids: Vec<u32> = view.aliases.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, [9, 2], "alias 9 comes first in record order");
    assert!(harness.system.state_view(&qk(Q3)).is_none());
}
