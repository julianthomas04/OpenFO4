//! The quest catalog of a converted installation: structural invariants of the loaded tables, with
//! no row counts because the database is rebuilt as the installer changes.
//!
//! Ignored by default (needs an installation whose database was converted with the quest tables).
//! Run with `cargo test --test integration quest_catalog_real_install -- --ignored --nocapture`; the
//! database is `OPENFO4_DB` when set, else the `data/data.db` of the installation in
//! `OPENFO4_INSTALL_DIR` (see `tests/integration/common`).

use crate::common;

use openfo4::assets::db::DbClient;
use openfo4::assets::db::quests::{AliasFill, AliasKind, QuestCatalog};

fn catalog() -> QuestCatalog {
    let db = DbClient::new(common::database_path().to_str().unwrap()).unwrap();
    db.get_quest_catalog()
        .expect("the quest rows are complete")
        .expect("the database has the quest tables; re-run the installer's database step")
}

#[test]
#[ignore = "needs a converted installation (OPENFO4_INSTALL_DIR)"]
fn the_quest_catalog_is_structurally_sound() {
    let catalog = catalog();

    assert!(!catalog.quests.is_empty(), "no quest was loaded");
    for (key, quest) in &catalog.quests {
        assert_eq!(&quest.form_key, key);
        for (index, stage) in &quest.stages {
            assert_eq!(stage.index, *index, "{key}");
            let indices: Vec<u32> = stage.log_entries.iter().map(|e| e.index).collect();
            assert!(
                indices.windows(2).all(|pair| pair[0] < pair[1]),
                "{key} stage {index}: log entry indices {indices:?} are not increasing"
            );
            for entry in &stage.log_entries {
                if let Some(next) = &entry.next_quest {
                    assert!(
                        catalog.quests.contains_key(next),
                        "{key} stage {index} names unknown next quest {next}"
                    );
                }
            }
        }
        for (index, objective) in &quest.objectives {
            assert_eq!(objective.index, *index, "{key}");
            for target in &objective.targets {
                assert!(
                    quest.aliases.contains_key(&target.alias),
                    "{key} objective {index} targets missing alias {}",
                    target.alias
                );
            }
        }
        let ords: Vec<u32> = quest
            .aliases_in_record_order()
            .iter()
            .map(|alias| alias.ord)
            .collect();
        assert!(
            ords.windows(2).all(|pair| pair[0] < pair[1]),
            "{key}: alias positions {ords:?} repeat"
        );
        for (alias_id, alias) in &quest.aliases {
            assert_eq!(alias.alias_id, *alias_id, "{key}");
            assert_alias_is_consistent(&catalog, key, alias);
            assert!(
                alias.kind == AliasKind::Collection || alias.max_initial_fill.is_none(),
                "{key} alias {alias_id}: only a collection alias has a marker count"
            );
        }
    }
    for (scene, quest) in catalog
        .scene_quests
        .iter()
        .filter_map(|(scene, quest)| Some((scene, quest?)))
    {
        assert!(
            catalog.quests.contains_key(quest),
            "scene {scene} names unknown quest {quest}"
        );
    }
}

fn assert_alias_is_consistent(
    catalog: &QuestCatalog,
    quest: &str,
    alias: &openfo4::assets::db::quests::Alias,
) {
    let id = alias.alias_id;
    match alias.kind {
        AliasKind::Reference | AliasKind::Collection => assert!(
            !matches!(
                alias.fill,
                AliasFill::SpecificLocation { .. } | AliasFill::AliasLocation { .. }
            ),
            "{quest} alias {id}: a reference or collection alias has a location fill"
        ),
        AliasKind::Location => {
            assert!(
                matches!(
                    alias.fill,
                    AliasFill::SpecificLocation { .. }
                        | AliasFill::AliasLocation { .. }
                        | AliasFill::External { .. }
                        | AliasFill::FromEvent { .. }
                        | AliasFill::Conditions
                        | AliasFill::None
                ),
                "{quest} alias {id}: a location alias has the fill {:?}",
                alias.fill
            );
        }
    }
    if let AliasFill::External {
        quest: other,
        alias: other_alias,
    } = &alias.fill
    {
        assert!(
            catalog.alias(other, *other_alias).is_some(),
            "{quest} alias {id} reads missing alias {other_alias} of quest {other}"
        );
    }
}
