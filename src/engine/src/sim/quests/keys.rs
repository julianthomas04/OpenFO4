//! The identities the quest system hands out and takes back: quests, aliases, references,
//! locations and the script objects built from them.

use std::fmt;
use std::sync::Arc;

pub use crate::assets::db::quests::AliasKind;

/// Between a quest form key and an alias id in an alias key's text form.
const ALIAS_SEPARATOR: &str = "#alias";

/// A quest by its form key, e.g. "075039:Fallout4.esm".
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct QuestKey(Arc<str>);

impl QuestKey {
    pub fn new(form_key: impl Into<Arc<str>>) -> Self {
        Self(form_key.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for QuestKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One alias of one quest. Aliases are not forms; this is their identity.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AliasKey {
    quest: QuestKey,
    alias_id: u32,
}

impl AliasKey {
    pub fn new(quest: QuestKey, alias_id: u32) -> Self {
        Self { quest, alias_id }
    }

    pub fn quest(&self) -> &QuestKey {
        &self.quest
    }

    pub fn alias_id(&self) -> u32 {
        self.alias_id
    }
}

impl fmt::Display for AliasKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{ALIAS_SEPARATOR}{}", self.quest, self.alias_id)
    }
}

/// A placed or runtime reference by its form key.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RefKey(Arc<str>);

impl RefKey {
    pub fn new(form_key: impl Into<Arc<str>>) -> Self {
        Self(form_key.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Lets maps keyed by reference be read with a plain form key.
impl std::borrow::Borrow<str> for RefKey {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RefKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A location (LCTN) by its form key.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LocationKey(Arc<str>);

impl LocationKey {
    pub fn new(form_key: impl Into<Arc<str>>) -> Self {
        Self(form_key.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for LocationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Whether a reference is an actor. The script side maps it to its own types.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RefScriptType {
    ObjectReference,
    Actor,
}

/// A reference with its type, as every quest function takes and returns it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ScriptRef {
    pub key: RefKey,
    pub script_type: RefScriptType,
}

/// A script object the quest system owns: a quest, or an alias with the kind its data gives it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ScriptObject {
    Quest(QuestKey),
    Alias { key: AliasKey, kind: AliasKind },
}

impl ScriptObject {
    /// The quest form key, or the alias key's display form; [`HostKey::parse`] reads it back.
    pub fn host_key(&self) -> String {
        match self {
            Self::Quest(quest) => quest.to_string(),
            Self::Alias { key, .. } => key.to_string(),
        }
    }
}

/// One entry of the script object listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptObjectEntry {
    pub object: ScriptObject,
    /// The start-game flag of the quest (of the alias's quest for an alias).
    pub start_game_enabled: bool,
}

/// A form with its record type, where the receiver needs the type (story event forms).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FormRef {
    pub key: String,
    /// e.g. `*b"FACT"`, `*b"WEAP"`.
    pub record: [u8; 4],
}

/// A host key split into its parts, before the catalog is asked whether they exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HostKey<'a> {
    /// No alias separator: the whole text names a form.
    Form(&'a str),
    Alias {
        quest: &'a str,
        alias_id: u32,
    },
    /// The text has the alias separator but no alias id after it.
    Malformed,
}

impl<'a> HostKey<'a> {
    /// Splits at the last alias separator, since a plugin name may contain the separator's `#`.
    pub(crate) fn parse(text: &'a str) -> Self {
        let Some(at) = text.rfind(ALIAS_SEPARATOR) else {
            return Self::Form(text);
        };
        let digits = &text[at + ALIAS_SEPARATOR.len()..];
        let well_formed = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
        match digits.parse::<u32>() {
            Ok(alias_id) if well_formed => Self::Alias {
                quest: &text[..at],
                alias_id,
            },
            _ => Self::Malformed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alias_text(quest: &str, alias_id: u32) -> String {
        AliasKey::new(QuestKey::new(quest), alias_id).to_string()
    }

    #[test]
    fn an_alias_key_displays_as_its_quest_the_separator_and_its_id() {
        assert_eq!(alias_text("000801:Test.esm", 12), "000801:Test.esm#alias12");
    }

    #[test]
    fn alias_keys_parse_back_from_their_display_form() {
        for (quest, alias_id) in [
            ("000801:Test.esm", 0),
            ("000801:Test.esm", 128),
            ("000801:Odd#Name.esm", 3),
            ("000801:Odd#alias.esm", 7),
        ] {
            assert_eq!(
                HostKey::parse(&alias_text(quest, alias_id)),
                HostKey::Alias { quest, alias_id },
                "{quest} alias {alias_id}"
            );
        }
    }

    #[test]
    fn a_separator_without_a_number_after_it_is_malformed() {
        for text in [
            "000801:Test.esm#alias",
            "000801:Test.esm#aliasX",
            "000801:Test.esm#alias+3",
            "000801:Test.esm#alias99999999999",
        ] {
            assert_eq!(HostKey::parse(text), HostKey::Malformed, "{text}");
        }
    }

    #[test]
    fn text_without_the_separator_names_a_form() {
        assert_eq!(
            HostKey::parse("000801:Test.esm"),
            HostKey::Form("000801:Test.esm")
        );
    }

    #[test]
    fn the_host_key_of_a_quest_is_its_form_key_and_of_an_alias_its_display_form() {
        let quest = QuestKey::new("000801:Test.esm");
        let alias = ScriptObject::Alias {
            key: AliasKey::new(quest.clone(), 4),
            kind: AliasKind::Collection,
        };

        assert_eq!(ScriptObject::Quest(quest).host_key(), "000801:Test.esm");
        assert_eq!(alias.host_key(), "000801:Test.esm#alias4");
    }
}
