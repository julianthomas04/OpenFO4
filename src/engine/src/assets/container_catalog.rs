//! Builds the container catalog from the database's `containers` table.

use anyhow::Context;
use serde::Deserialize;

use crate::assets::db::DbClient;
use crate::assets::db::containers::Container;
use crate::sim::container_overrides::StoredKeys;
use crate::sim::containers::{ContainerCatalog, ContainerDefinition, ContainerEntry};

/// One element of a record's `items` JSON as the installer writes it.
#[derive(Deserialize)]
struct StoredEntry {
    item: String,
    count: i64,
}

impl StoredKeys for DbClient {
    fn record_key(&self, key: &str) -> anyhow::Result<Option<String>> {
        self.get_record_key(key)
    }

    fn placed_container_key(&self, key: &str) -> anyhow::Result<Option<String>> {
        self.get_placed_container_key(key)
    }
}

/// Reads every container record. Only a failed read of the table is an error; a row the catalog
/// cannot use is left out with a warning (see [`build_container_catalog`]).
pub fn load_container_catalog(db: &DbClient) -> anyhow::Result<ContainerCatalog> {
    let rows = db.get_containers().context("reading containers")?;
    let catalog = build_container_catalog(&rows);
    tracing::info!(
        "Container catalog: {} of {} containers",
        catalog.len(),
        rows.len()
    );
    Ok(catalog)
}

/// The records of `rows`. A row without a form key or with an `items` value that is not the
/// installer's JSON is left out with a warning; an entry whose count is not a positive stack size
/// is left out of its record with a warning. Columns the catalog does not read cannot fail it.
pub fn build_container_catalog(rows: &[Container]) -> ContainerCatalog {
    ContainerCatalog::new(rows.iter().filter_map(|row| match definition_of(row) {
        Ok(definition) => Some(definition),
        Err(error) => {
            tracing::warn!("container record left out: {error:#}");
            None
        }
    }))
}

fn definition_of(row: &Container) -> anyhow::Result<ContainerDefinition> {
    let form_key = row
        .form_key
        .clone()
        .context("a container record has no form key")?;
    let entries = row
        .items
        .as_deref()
        .map(|json| {
            entries_of(&form_key, json).with_context(|| format!("container {form_key} items"))
        })
        .transpose()?
        .unwrap_or_default();
    Ok(ContainerDefinition {
        form_key,
        editor_id: row.editor_id.clone(),
        name: row.name.clone(),
        entries,
        open_sound: non_blank(row.open_sound.as_deref()),
        close_sound: non_blank(row.close_sound.as_deref()),
        take_all_sound: non_blank(row.take_all_sound.as_deref()),
    })
}

/// A sound column's form key; a blank value names no sound.
fn non_blank(key: Option<&str>) -> Option<String> {
    key.map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
}

fn entries_of(form_key: &str, json: &str) -> anyhow::Result<Vec<ContainerEntry>> {
    Ok(serde_json::from_str::<Vec<StoredEntry>>(json)?
        .into_iter()
        .filter_map(|stored| match u32::try_from(stored.count) {
            Ok(count) if count > 0 => Some(ContainerEntry {
                item: stored.item,
                count,
            }),
            _ => {
                tracing::warn!(
                    "container {form_key}: the entry {} has the count {}, not a stack size, and is left out",
                    stored.item,
                    stored.count
                );
                None
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHEST: &str = "0C0001:Test.esm";
    const GIZMO: &str = "0AA001:Test.esm";
    const GIZMO_LIST: &str = "0B0001:Test.esm";
    const CHEST_OPENS: &str = "0D0001:Test.esm";

    fn row(form_key: Option<&str>, items: Option<&str>) -> Container {
        Container {
            form_key: form_key.map(str::to_owned),
            editor_id: Some("TestChest".to_owned()),
            name: Some("Test Chest".to_owned()),
            model_path: None,
            open_sound: Some(CHEST_OPENS.to_owned()),
            close_sound: Some("  ".to_owned()),
            flags: Some("not a number".to_owned()),
            items: items.map(str::to_owned),
            is_marker: false,
            take_all_sound: None,
            filter_list: None,
        }
    }

    fn entry(item: &str, count: u32) -> ContainerEntry {
        ContainerEntry {
            item: item.to_owned(),
            count,
        }
    }

    #[test]
    fn a_record_is_read_with_its_names_and_entries_whatever_the_unread_columns_hold() {
        let catalog = build_container_catalog(&[row(
            Some(CHEST),
            Some(r#"[{"item":"0AA001:Test.esm","count":5},{"item":"0B0001:Test.esm","count":1}]"#),
        )]);

        let chest = catalog.get(CHEST).unwrap();
        assert_eq!(chest.name.as_deref(), Some("Test Chest"));
        assert_eq!(chest.editor_id.as_deref(), Some("TestChest"));
        assert_eq!(chest.entries, [entry(GIZMO, 5), entry(GIZMO_LIST, 1)]);
    }

    #[test]
    fn a_record_keeps_its_open_sound_and_a_blank_close_sound_names_none() {
        let catalog = build_container_catalog(&[row(Some(CHEST), None)]);

        let chest = catalog.get(CHEST).unwrap();
        assert_eq!(chest.open_sound.as_deref(), Some(CHEST_OPENS));
        assert_eq!(chest.close_sound, None);
    }

    #[test]
    fn a_record_keeps_its_take_all_sound() {
        let catalog = build_container_catalog(&[Container {
            take_all_sound: Some(CHEST_OPENS.to_owned()),
            ..row(Some(CHEST), None)
        }]);

        let chest = catalog.get(CHEST).unwrap();
        assert_eq!(chest.take_all_sound.as_deref(), Some(CHEST_OPENS));
        assert!(catalog.sounds().any(|sound| sound == CHEST_OPENS));
    }

    #[test]
    fn the_extra_data_keys_of_an_entry_do_not_fail_the_read() {
        let catalog = build_container_catalog(&[row(
            Some(CHEST),
            Some(
                r#"[{"item":"0AA001:Test.esm","count":2,"owner":"0D0001:Test.esm","owner_global":"0E0001:Test.esm","owner_rank":3,"condition":0.5}]"#,
            ),
        )]);

        assert_eq!(catalog.get(CHEST).unwrap().entries, [entry(GIZMO, 2)]);
    }

    #[test]
    fn a_record_without_items_is_empty() {
        let catalog = build_container_catalog(&[row(Some(CHEST), None)]);

        assert_eq!(catalog.get(CHEST).unwrap().entries, []);
    }

    #[test]
    fn an_entry_without_a_positive_stack_size_is_left_out_and_the_rest_kept() {
        let catalog = build_container_catalog(&[row(
            Some(CHEST),
            Some(
                r#"[{"item":"0AA0F0:Test.esm","count":0},{"item":"0AA0F1:Test.esm","count":-2},
                    {"item":"0AA0F2:Test.esm","count":4294967296},{"item":"0AA001:Test.esm","count":3}]"#,
            ),
        )]);

        assert_eq!(catalog.get(CHEST).unwrap().entries, [entry(GIZMO, 3)]);
    }

    #[test]
    fn a_row_without_a_form_key_or_with_unreadable_items_is_left_out_alone() {
        let kept = "0C0002:Test.esm";
        let broken = "0C00EE:Test.esm";
        let catalog = build_container_catalog(&[
            row(None, None),
            row(Some(broken), Some("{not json")),
            row(Some(kept), None),
        ]);

        assert_eq!(catalog.len(), 1);
        assert!(catalog.get(kept).is_some());
        assert!(catalog.get(broken).is_none());
    }
}
