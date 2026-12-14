//! Dev switch `OPENFO4_CONTAINER_ITEMS`, for captures: the contents a placed container gets instead
//! of its record's entries the first time it is filled, so the same container can be shown with
//! any number of stacks. Syntax: `<ref>=<item>x<count>,<item>x<count>;<ref>=...`, form keys as the
//! database writes them (`0ADF3B:Fallout4.esm`); an empty list after `=` makes the container empty.
//! Blanks around the parts are ignored. Each item may be an item or a leveled list, as in a
//! record.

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
        let entries = items
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(entry)
            .collect::<Result<Vec<_>, _>>()?;
        if overrides.insert(ref_key.to_owned(), entries).is_some() {
            return Err(OverrideError::Repeated(ref_key.to_owned()));
        }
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
        item: form_key(item)?.to_owned(),
        count,
    })
}

/// `text` without blanks when it has the shape `<hex id>:<plugin>`.
fn form_key(text: &str) -> Result<&str, OverrideError> {
    let key = text.trim();
    let shaped = key.split_once(':').is_some_and(|(id, plugin)| {
        !id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit()) && !plugin.trim().is_empty()
    });
    if shaped {
        Ok(key)
    } else {
        Err(OverrideError::NotAFormKey(key.to_owned()))
    }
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
