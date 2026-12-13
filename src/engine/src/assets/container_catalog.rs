//! Builds the container catalog from the database's `containers` table.

use anyhow::Context;
use serde::Deserialize;

use crate::assets::db::DbClient;
use crate::assets::db::containers::Container;
use crate::sim::containers::{ContainerCatalog, ContainerDefinition, ContainerEntry};

/// One element of a record's `items` JSON as the installer writes it.
#[derive(Deserialize)]
struct StoredEntry {
    item: String,
    count: i64,
}

/// Reads every container record; one malformed row fails the load with an error naming it.
pub fn load_container_catalog(db: &DbClient) -> anyhow::Result<ContainerCatalog> {
    let catalog = build_container_catalog(&db.get_containers().context("reading containers")?)?;
    tracing::info!("Container catalog: {} containers", catalog.len());
    Ok(catalog)
}

pub fn build_container_catalog(rows: &[Container]) -> anyhow::Result<ContainerCatalog> {
    let definitions = rows
        .iter()
        .map(definition_of)
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(ContainerCatalog::new(definitions))
}

fn definition_of(row: &Container) -> anyhow::Result<ContainerDefinition> {
    let form_key = row
        .form_key
        .clone()
        .context("a container record has no form key")?;
    let flags = row
        .flags
        .as_deref()
        .with_context(|| format!("container {form_key} has no flags"))?
        .parse::<u32>()
        .with_context(|| format!("container {form_key} has flags that are not a number"))?;
    let entries = row
        .items
        .as_deref()
        .map(|json| entries_of(json).with_context(|| format!("container {form_key} items")))
        .transpose()?
        .unwrap_or_default();
    Ok(ContainerDefinition {
        form_key,
        editor_id: row.editor_id.clone(),
        name: row.name.clone(),
        open_sound: row.open_sound.clone(),
        close_sound: row.close_sound.clone(),
        flags,
        entries,
    })
}

fn entries_of(json: &str) -> anyhow::Result<Vec<ContainerEntry>> {
    serde_json::from_str::<Vec<StoredEntry>>(json)?
        .into_iter()
        .map(|stored| {
            let count = u32::try_from(stored.count)
                .ok()
                .filter(|count| *count > 0)
                .with_context(|| {
                    format!(
                        "{} has the count {}, not a stack size",
                        stored.item, stored.count
                    )
                })?;
            Ok(ContainerEntry {
                item: stored.item,
                count,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(form_key: &str, flags: Option<&str>, items: Option<&str>) -> Container {
        Container {
            form_key: Some(form_key.to_owned()),
            editor_id: Some("TestChest".to_owned()),
            name: Some("Chest".to_owned()),
            model_path: None,
            open_sound: Some("0D0001:Test.esm".to_owned()),
            close_sound: Some("0D0002:Test.esm".to_owned()),
            flags: flags.map(str::to_owned),
            items: items.map(str::to_owned),
            is_marker: false,
        }
    }

    #[test]
    fn a_record_is_read_with_its_entries_sounds_and_raw_flags() {
        let catalog = build_container_catalog(&[row(
            "0C0001:Test.esm",
            Some("3"),
            Some(r#"[{"item":"0AA001:Test.esm","count":5},{"item":"0B0001:Test.esm","count":1}]"#),
        )])
        .unwrap();

        let chest = catalog.get("0C0001:Test.esm").unwrap();
        assert_eq!(chest.name.as_deref(), Some("Chest"));
        assert_eq!(chest.editor_id.as_deref(), Some("TestChest"));
        assert_eq!(chest.open_sound.as_deref(), Some("0D0001:Test.esm"));
        assert_eq!(chest.close_sound.as_deref(), Some("0D0002:Test.esm"));
        assert_eq!(chest.flags, 3);
        assert_eq!(
            chest.entries,
            [
                ContainerEntry {
                    item: "0AA001:Test.esm".to_owned(),
                    count: 5
                },
                ContainerEntry {
                    item: "0B0001:Test.esm".to_owned(),
                    count: 1
                },
            ]
        );
    }

    #[test]
    fn a_record_without_items_is_empty() {
        let catalog = build_container_catalog(&[row("0C0001:Test.esm", Some("0"), None)]).unwrap();

        assert_eq!(catalog.get("0C0001:Test.esm").unwrap().entries, []);
    }

    #[test]
    fn malformed_rows_fail_the_load_naming_the_record() {
        let cases = [
            (Some("x"), None, "flags"),
            (None, None, "no flags"),
            (Some("0"), Some("{not json"), "items"),
            (
                Some("0"),
                Some(r#"[{"item":"0AA001:Test.esm","count":0}]"#),
                "count 0",
            ),
            (
                Some("0"),
                Some(r#"[{"item":"0AA001:Test.esm","count":-2}]"#),
                "count -2",
            ),
        ];
        for (flags, items, expected) in cases {
            let error =
                build_container_catalog(&[row("0C00EE:Test.esm", flags, items)]).unwrap_err();
            let message = format!("{error:#}");
            assert!(message.contains("0C00EE:Test.esm"), "{message}");
            assert!(message.contains(expected), "{message}");
        }
    }
}
