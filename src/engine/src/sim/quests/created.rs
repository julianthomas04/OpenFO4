//! References the quest system creates for create-reference aliases: what they are, where they
//! stand, and the registry that keeps them while their quest runs.
//!
//! A created reference has no plugin form id. Its key is `FF` and a six-digit hex counter
//! (`FF000001`), the load-order prefix vanilla gives created references. A plugin reference key
//! is `id:plugin` and a runtime drop key is `id:*dropped`, so a key without a colon cannot
//! collide with either. The counter starts at 1 and is never reused within a session.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::keys::{AliasKey, RefKey, RefScriptType};
use super::world_facts::{PlacedReference, Space};

/// Raw ALCA mode of an alias that creates its object at the anchor.
const MODE_AT: u32 = 0;
/// Raw ALCA mode of an alias that creates its object inside the anchor.
const MODE_IN: u32 = 0x8000;
/// The first digit pair of a created reference's key.
const KEY_PREFIX: &str = "FF";
/// The counter fills the six digits after the prefix.
const LAST_ID: u32 = 0xFF_FFFF;

/// Where a created reference is put (Mutagen 0.50.1 `CreateReferenceToObject.CreateEnum`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreatePlacement {
    /// In the world at the anchor's position, in its cell.
    At,
    /// In the anchor's inventory. Every object of this mode in the data is an item.
    In,
}

impl CreatePlacement {
    pub(crate) fn from_raw(mode: u32) -> Option<Self> {
        match mode {
            MODE_AT => Some(Self::At),
            MODE_IN => Some(Self::In),
            _ => None,
        }
    }
}

/// A reference created for an alias of a running quest.
#[derive(Clone, Debug, PartialEq)]
pub struct CreatedReference {
    pub key: RefKey,
    /// The form the alias creates: an item, an NPC, a static and so on. A leveled list stays the
    /// list (`rules::created_base`).
    pub base: String,
    /// `Actor` for an NPC base, else `ObjectReference`.
    pub script_type: RefScriptType,
    pub placement: CreatePlacement,
    /// The reference the alias creates at or in.
    pub anchor: RefKey,
    /// Raw ALCL. Mutagen 0.50.1 `Level` names 0 to 3 (Easy, Medium, Hard, `VeryHard`) and the
    /// data holds 4 too. Nothing in the engine levels an actor, so nothing reads it.
    pub level: u32,
    /// The alias that created it.
    pub owner: AliasKey,
    /// The anchor's cell, space and position (Bethesda units) when the reference was created;
    /// `None` and the origin for an inventory placement in an anchor the facts do not place.
    pub cell: Option<String>,
    pub(crate) space: Option<Space>,
    pub position: [f64; 3],
}

impl CreatedReference {
    pub(crate) fn placed(&self) -> PlacedReference {
        PlacedReference {
            base: self.base.clone(),
            cell: self.cell.clone(),
            space: self.space.clone(),
            position: Some(self.position),
            persistent: true,
            initially_hidden: false,
            dead: (self.script_type == RefScriptType::Actor).then_some(false),
            actor: self.script_type == RefScriptType::Actor,
        }
    }
}

/// A created reference that is already registered.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("created reference {0} is already registered")]
pub(crate) struct DuplicateCreated(pub(crate) RefKey);

#[derive(Debug)]
struct Registry {
    next_id: u32,
    by_key: HashMap<RefKey, CreatedReference>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            next_id: 1,
            by_key: HashMap::new(),
        }
    }
}

/// Every created reference of the session. It sits in the world facts and takes `&self`
/// everywhere: a quest start registers references while the start holds the facts shared.
#[derive(Debug, Default)]
pub(crate) struct CreatedRefs(Mutex<Registry>);

impl CreatedRefs {
    fn registry(&self) -> MutexGuard<'_, Registry> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The key of the `skip`-th reference registered from now on, for a start that plans several
    /// before it registers any. `None` once the six digits are used up.
    pub(crate) fn upcoming_key(&self, skip: usize) -> Option<RefKey> {
        let id = u32::try_from(skip)
            .ok()?
            .checked_add(self.registry().next_id)?;
        (id <= LAST_ID).then(|| RefKey::new(format!("{KEY_PREFIX}{id:06X}")))
    }

    pub(crate) fn register(&self, created: CreatedReference) -> Result<(), DuplicateCreated> {
        let mut registry = self.registry();
        if registry.by_key.contains_key(&created.key) {
            return Err(DuplicateCreated(created.key));
        }
        if let Some(id) = counter_of(&created.key) {
            registry.next_id = registry.next_id.max(id.saturating_add(1));
        }
        registry.by_key.insert(created.key.clone(), created);
        Ok(())
    }

    /// Makes a reference the facts answer for until the guard drops, without taking its key out of
    /// the counter: a fill plans a reference its conditions must see before the start registers it.
    pub(crate) fn stage(&self, created: CreatedReference) -> StagedReference<'_> {
        let key = created.key.clone();
        self.registry().by_key.insert(key.clone(), created);
        StagedReference { refs: self, key }
    }

    pub(crate) fn delete(&self, key: &RefKey) -> Option<CreatedReference> {
        self.registry().by_key.remove(key)
    }

    #[cfg(test)]
    pub(crate) fn get(&self, key: &str) -> Option<CreatedReference> {
        self.registry().by_key.get(key).cloned()
    }

    pub(crate) fn placed(&self, key: &str) -> Option<PlacedReference> {
        self.registry()
            .by_key
            .get(key)
            .map(CreatedReference::placed)
    }

    /// Every created reference, in key order.
    pub(crate) fn all(&self) -> Vec<CreatedReference> {
        let mut all: Vec<CreatedReference> = self.registry().by_key.values().cloned().collect();
        all.sort_by(|a, b| a.key.cmp(&b.key));
        all
    }
}

/// A reference staged for a fill; leaving scope takes it out again.
pub(crate) struct StagedReference<'a> {
    refs: &'a CreatedRefs,
    key: RefKey,
}

impl Drop for StagedReference<'_> {
    fn drop(&mut self) {
        self.refs.delete(&self.key);
    }
}

impl Clone for CreatedRefs {
    fn clone(&self) -> Self {
        let registry = self.registry();
        Self(Mutex::new(Registry {
            next_id: registry.next_id,
            by_key: registry.by_key.clone(),
        }))
    }
}

impl PartialEq for CreatedRefs {
    fn eq(&self, other: &Self) -> bool {
        let (a, b) = (self.registry(), other.registry());
        a.next_id == b.next_id && a.by_key == b.by_key
    }
}

/// The counter inside a created reference's key.
fn counter_of(key: &RefKey) -> Option<u32> {
    let digits = key.as_str().strip_prefix(KEY_PREFIX)?;
    (digits.len() == 6)
        .then(|| u32::from_str_radix(digits, 16).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::super::keys::QuestKey;
    use super::*;

    fn created(key: &str) -> CreatedReference {
        CreatedReference {
            key: RefKey::new(key),
            base: "000C03:Test.esm".into(),
            script_type: RefScriptType::ObjectReference,
            placement: CreatePlacement::At,
            anchor: RefKey::new("000901:Test.esm"),
            level: 0,
            owner: AliasKey::new(QuestKey::new("000801:Test.esm"), 1),
            cell: None,
            space: None,
            position: [0.0; 3],
        }
    }

    #[test]
    fn keys_count_up_from_one_behind_the_created_prefix() {
        let refs = CreatedRefs::default();

        assert_eq!(refs.upcoming_key(0), Some(RefKey::new("FF000001")));
        assert_eq!(refs.upcoming_key(2), Some(RefKey::new("FF000003")));
    }

    #[test]
    fn a_registered_key_is_never_handed_out_again_even_after_it_is_deleted() {
        let refs = CreatedRefs::default();
        refs.register(created("FF000001")).unwrap();
        refs.delete(&RefKey::new("FF000001"));

        assert_eq!(refs.upcoming_key(0), Some(RefKey::new("FF000002")));
    }

    #[test]
    fn the_counter_stops_after_the_six_digits() {
        let refs = CreatedRefs::default();
        assert_eq!(refs.upcoming_key(0xFF_FFFE), Some(RefKey::new("FFFFFFFF")));
        assert_eq!(refs.upcoming_key(0xFF_FFFF), None);

        refs.register(created("FFFFFFFF")).unwrap();

        assert_eq!(refs.upcoming_key(0), None);
    }

    #[test]
    fn a_staged_reference_is_known_until_its_guard_drops_and_never_moves_the_counter() {
        let refs = CreatedRefs::default();

        let staged = refs.stage(created("FF000001"));
        assert!(refs.placed("FF000001").is_some());
        assert_eq!(refs.upcoming_key(0), Some(RefKey::new("FF000001")));

        drop(staged);
        assert_eq!(refs.placed("FF000001"), None);
    }

    #[test]
    fn a_key_registered_twice_is_refused_and_keeps_the_first() {
        let refs = CreatedRefs::default();
        let first = created("FF000001");
        let mut second = created("FF000001");
        second.base = "000C04:Test.esm".into();
        refs.register(first.clone()).unwrap();

        assert_eq!(
            refs.register(second),
            Err(DuplicateCreated(RefKey::new("FF000001")))
        );
        assert_eq!(refs.get("FF000001"), Some(first));
    }
}
