use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

/// A Papyrus identifier. Papyrus compares identifiers ASCII-case-insensitively, so equality,
/// hashing and ordering ignore ASCII case while [`Name::as_str`] keeps the original spelling.
/// Cloning shares the text.
#[derive(Clone)]
pub struct Name(Rc<str>);

impl Name {
    pub fn new(text: &str) -> Self {
        Self(Rc::from(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The text as a shared, case-sensitive string.
    pub fn shared_text(&self) -> Rc<str> {
        Rc::clone(&self.0)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn folded_bytes(&self) -> impl Iterator<Item = u8> + '_ {
        self.0.bytes().map(|byte| byte.to_ascii_lowercase())
    }
}

impl PartialEq for Name {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(&other.0)
    }
}

impl Eq for Name {}

impl Hash for Name {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for byte in self.folded_bytes() {
            state.write_u8(byte);
        }
        state.write_u8(0xff);
    }
}

impl PartialOrd for Name {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Name {
    fn cmp(&self, other: &Self) -> Ordering {
        self.folded_bytes().cmp(other.folded_bytes())
    }
}

impl From<&str> for Name {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.0, f)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, HashMap};

    use super::*;

    #[test]
    fn names_differing_only_in_ascii_case_are_equal() {
        assert_eq!(Name::new("OnInit"), Name::new("oninit"));
        assert_ne!(Name::new("OnInit"), Name::new("OnInits"));
    }

    #[test]
    fn non_ascii_letters_are_not_case_folded() {
        assert_ne!(Name::new("É"), Name::new("é"));
    }

    #[test]
    fn the_original_spelling_is_kept() {
        let name = Name::new("OnInit");
        assert_eq!(name.as_str(), "OnInit");
        assert_eq!(name.to_string(), "OnInit");
    }

    #[test]
    fn a_hash_map_finds_a_name_under_another_case() {
        let mut map = HashMap::new();
        map.insert(Name::new("Health"), 7);
        assert_eq!(map.get(&Name::new("HEALTH")), Some(&7));
        assert_eq!(map.get(&Name::new("Healt")), None);
    }

    #[test]
    fn ordering_ignores_ascii_case_and_is_total() {
        assert!(Name::new("apple") < Name::new("Banana"));
        assert_eq!(Name::new("a").cmp(&Name::new("A")), Ordering::Equal);
        let set: BTreeSet<Name> = ["b", "A", "a", "B", "c"].map(Name::new).into();
        assert_eq!(set.len(), 3);
    }

    #[test]
    fn a_prefix_orders_before_its_extension() {
        assert!(Name::new("Ab") < Name::new("aBc"));
    }

    #[test]
    fn clones_share_the_text() {
        let name = Name::new("Shared");
        let clone = name.clone();
        assert!(std::ptr::eq(name.as_str(), clone.as_str()));
    }
}
