//! Dev switch `OPENFO4_CONTAINER_ITEMS`, for captures: the contents a placed container gets instead
//! of its record's entries the first time it is filled, so the same container can be shown with
//! any number of stacks. Syntax: `<ref>=<item>x<count>,<item>x<count>;<ref>=...`, form keys as
//! `<id>:<plugin>` with the record's id within its plugin (`0ADF3B:Fallout4.esm`), in any case and
//! with or without leading zeros; an empty list after `=` makes the container empty. Blanks
//! around the parts are ignored. Each item may be an item or a leveled list, as in a record. At
//! startup [`spelled_as_stored`] spells every key as the database stores it and warns about a
//! reference that is no placed container, whose override can never be used.

use std::collections::HashMap;

use super::containers::ContainerEntry;

pub const ENV_VAR: &str = "OPENFO4_CONTAINER_ITEMS";

/// The contents to fill each named reference with, by reference key.
pub type ContainerOverrides = HashMap<String, Vec<ContainerEntry>>;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum OverrideError {
    #[error("'{0}' has no '=' between the reference and its items")]
    NoEquals(String),
    #[error("'{0}' is not a form key such as 0ADF3B:Fallout4.esm")]
    NotAFormKey(String),
    #[error(
        "'{0}' has an id of more than six digits, which no record has: name the id within its plugin, without the load order"
    )]
    IdTooLong(String),
    #[error("'{0}' has no 'x<count>' after the item")]
    NoCount(String),
    #[error("the count of '{0}' is not a whole number from 1 up")]
    BadCount(String),
    #[error("the reference {0} is named twice")]
    Repeated(String),
}

/// The overrides `text` names; an empty text names none.
pub fn parse(text: &str) -> Result<ContainerOverrides, OverrideError> {
    let mut overrides = ContainerOverrides::new();
    for part in text
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let (ref_key, items) = part
            .split_once('=')
            .ok_or_else(|| OverrideError::NoEquals(part.to_owned()))?;
        let ref_key = form_key(ref_key)?;
        let entries = entries(items)?;
        if overrides.contains_key(&ref_key) {
            return Err(OverrideError::Repeated(ref_key));
        }
        overrides.insert(ref_key, entries);
    }
    Ok(overrides)
}

/// The overrides the environment names; none when the variable is unset.
pub fn from_env() -> anyhow::Result<ContainerOverrides> {
    let Some(text) = crate::utils::optional_env_var(ENV_VAR) else {
        return Ok(ContainerOverrides::new());
    };
    let overrides = parse(&text).map_err(|error| anyhow::anyhow!("{ENV_VAR}: {error}"))?;
    for (ref_key, entries) in &overrides {
        tracing::info!(
            "{ENV_VAR}: container {ref_key} will hold {} entries instead of its record's",
            entries.len()
        );
    }
    Ok(overrides)
}

/// The stacks of a list `<item>x<count>,<item>x<count>`; an empty text names none.
pub(super) fn entries(text: &str) -> Result<Vec<ContainerEntry>, OverrideError> {
    text.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(entry)
        .collect()
}

/// Where the keys of the switches are checked against the records.
pub trait StoredKeys {
    /// The key a record is stored under that is `key` but for the case of its letters.
    fn record_key(&self, key: &str) -> anyhow::Result<Option<String>>;
    /// The same for a placed reference of a container record.
    fn placed_container_key(&self, key: &str) -> anyhow::Result<Option<String>>;
}

/// `overrides` with every key spelled as `stored` stores it. A reference that is no placed
/// container is warned about and left out, since no container can ever be filled from it; an
/// item no record has stays as written and is warned about again when its container is filled.
pub fn spelled_as_stored(
    overrides: ContainerOverrides,
    stored: &impl StoredKeys,
) -> anyhow::Result<ContainerOverrides> {
    let mut spelled = ContainerOverrides::new();
    for (ref_key, entries) in overrides {
        let Some(stored_ref) = stored.placed_container_key(&ref_key)? else {
            tracing::warn!(
                "{ENV_VAR}: {ref_key} is no placed container; its override is never used"
            );
            continue;
        };
        spelled.insert(stored_ref, spelled_entries(ENV_VAR, entries, stored)?);
    }
    Ok(spelled)
}

/// `entries` with every item spelled as `stored` stores it; an item no record has stays as
/// written, warned about under the switch `switch`.
pub(super) fn spelled_entries(
    switch: &str,
    entries: Vec<ContainerEntry>,
    stored: &impl StoredKeys,
) -> anyhow::Result<Vec<ContainerEntry>> {
    entries
        .into_iter()
        .map(|entry| {
            let item = stored.record_key(&entry.item)?.unwrap_or_else(|| {
                tracing::warn!("{switch}: no record has the key {}", entry.item);
                entry.item.clone()
            });
            Ok(ContainerEntry { item, ..entry })
        })
        .collect()
}

fn entry(text: &str) -> Result<ContainerEntry, OverrideError> {
    let (item, count) = text
        .rsplit_once('x')
        .ok_or_else(|| OverrideError::NoCount(text.to_owned()))?;
    let count = count
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|count| *count > 0)
        .ok_or_else(|| OverrideError::BadCount(text.to_owned()))?;
    Ok(ContainerEntry {
        item: form_key(item)?,
        count,
    })
}

/// The digits of a record id within its plugin, as the database writes it.
const ID_DIGITS: usize = 6;

/// `text` of the shape `<hex id>:<plugin>` as the database writes a key: blanks removed, the id
/// in upper case with its leading zeros. The plugin keeps its case; [`spelled_as_stored`] matches
/// it.
fn form_key(text: &str) -> Result<String, OverrideError> {
    let key = text.trim();
    let not_a_key = || OverrideError::NotAFormKey(key.to_owned());
    let (id, plugin) = key.split_once(':').ok_or_else(not_a_key)?;
    let (id, plugin) = (id.trim(), plugin.trim());
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_hexdigit()) || plugin.is_empty() {
        return Err(not_a_key());
    }
    let id = id.trim_start_matches('0');
    if id.len() > ID_DIGITS {
        return Err(OverrideError::IdTooLong(key.to_owned()));
    }
    Ok(format!(
        "{:0>width$}:{plugin}",
        id.to_ascii_uppercase(),
        width = ID_DIGITS
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BIN_REF: &str = "0C1F01:Test.esm";
    const OTHER_REF: &str = "0C1F02:Test.esm";
    const GIZMO: &str = "0AB001:Test.esm";
    const SPROCKET: &str = "0AB002:Test.esm";

    fn entry_of(item: &str, count: u32) -> ContainerEntry {
        ContainerEntry {
            item: item.to_owned(),
            count,
        }
    }

    #[test]
    fn references_with_items_counts_and_an_empty_list_are_read() {
        let overrides = parse(&format!(
            " {BIN_REF} = {GIZMO}x5, {SPROCKET} x 1 ; {OTHER_REF}= "
        ))
        .unwrap();

        assert_eq!(overrides.len(), 2);
        assert_eq!(
            overrides[BIN_REF],
            [entry_of(GIZMO, 5), entry_of(SPROCKET, 1)]
        );
        assert_eq!(overrides[OTHER_REF], []);
    }

    #[test]
    fn ids_are_written_as_the_database_writes_them_and_load_order_ids_are_refused() {
        let overrides = parse("c1f01:Test.esm = ab001 : Test.esm x2").unwrap();
        assert_eq!(overrides[BIN_REF], [entry_of(GIZMO, 2)]);

        assert_eq!(
            parse("010C1F01:Test.esm="),
            Err(OverrideError::IdTooLong("010C1F01:Test.esm".to_owned()))
        );
        assert_eq!(
            parse(&format!("{BIN_REF}=0c1f01:Test.esm x1; 000C1F01:Test.esm=")),
            Err(OverrideError::Repeated(BIN_REF.to_owned()))
        );
    }

    /// Records keyed by their stored spelling, looked up ignoring case.
    struct Stored {
        records: Vec<&'static str>,
        containers: Vec<&'static str>,
    }

    fn found(keys: &[&str], key: &str) -> Option<String> {
        keys.iter()
            .find(|stored| stored.eq_ignore_ascii_case(key))
            .map(|stored| (*stored).to_owned())
    }

    impl StoredKeys for Stored {
        fn record_key(&self, key: &str) -> anyhow::Result<Option<String>> {
            Ok(found(&self.records, key))
        }

        fn placed_container_key(&self, key: &str) -> anyhow::Result<Option<String>> {
            Ok(found(&self.containers, key))
        }
    }

    #[test]
    fn keys_take_the_stored_spelling_and_a_reference_that_is_no_container_is_left_out() {
        let stored = Stored {
            records: vec![GIZMO],
            containers: vec![BIN_REF],
        };
        let overrides = parse(&format!(
            "0C1F01:TEST.ESM={}x1,{SPROCKET}x2; {OTHER_REF}={GIZMO}x1",
            GIZMO.to_ascii_lowercase()
        ))
        .unwrap();

        let spelled = spelled_as_stored(overrides, &stored).unwrap();

        assert_eq!(spelled.len(), 1);
        assert_eq!(
            spelled[BIN_REF],
            [entry_of(GIZMO, 1), entry_of(SPROCKET, 2)]
        );
    }

    #[test]
    fn an_empty_text_names_no_override() {
        assert_eq!(parse("").unwrap(), ContainerOverrides::new());
        assert_eq!(parse(" ; ").unwrap(), ContainerOverrides::new());
    }

    #[test]
    fn malformed_parts_are_refused_naming_them() {
        let cases = [
            (
                BIN_REF.to_owned(),
                OverrideError::NoEquals(BIN_REF.to_owned()),
            ),
            (
                format!("bin={GIZMO}x1"),
                OverrideError::NotAFormKey("bin".to_owned()),
            ),
            (
                format!("{BIN_REF}={GIZMO}"),
                OverrideError::NoCount(GIZMO.to_owned()),
            ),
            (
                format!("{BIN_REF}={GIZMO}x0"),
                OverrideError::BadCount(format!("{GIZMO}x0")),
            ),
            (
                format!("{BIN_REF}={GIZMO}xmany"),
                OverrideError::BadCount(format!("{GIZMO}xmany")),
            ),
            (
                format!("{BIN_REF}=gizmox2"),
                OverrideError::NotAFormKey("gizmo".to_owned()),
            ),
            (
                format!("{BIN_REF}={GIZMO}x1;{BIN_REF}="),
                OverrideError::Repeated(BIN_REF.to_owned()),
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(parse(&text), Err(expected), "{text}");
        }
    }
}
