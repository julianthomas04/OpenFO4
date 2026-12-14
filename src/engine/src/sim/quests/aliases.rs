//! Reference, location and collection alias reads and writes, and the effect records.

use super::QuestSystem;
use super::errors::AliasError;
use super::events::{AliasTarget, QuestEvent};
use super::keys::{AliasKey, AliasKind, LocationKey, QuestKey, RefKey, ScriptRef};
use super::rules::{self, CollectionDuplicate};
use super::state::{AliasContent, QuestState};
use crate::assets::db::quests::Alias;

impl QuestSystem {
    /// The alias's record after the checks every alias function makes, whatever its kind.
    pub(crate) fn alias_record(&self, key: &AliasKey) -> Result<&Alias, AliasError> {
        let quest = self
            .catalog
            .quest(key.quest().as_str())
            .ok_or_else(|| AliasError::UnknownQuest(key.quest().clone()))?;
        quest
            .aliases
            .get(&key.alias_id())
            .ok_or_else(|| AliasError::UnknownAlias(key.clone()))
    }

    /// The alias's record if it has the kind the call needs.
    fn alias_of_kind(&self, key: &AliasKey, expected: AliasKind) -> Result<&Alias, AliasError> {
        let alias = self.alias_record(key)?;
        if alias.kind == expected {
            Ok(alias)
        } else {
            Err(AliasError::WrongKind {
                alias: key.clone(),
                expected,
                actual: alias.kind,
            })
        }
    }

    /// As `alias_of_kind`, for a write that adds: the quest must run if the rule says so.
    fn alias_to_add_to(&self, key: &AliasKey, expected: AliasKind) -> Result<Alias, AliasError> {
        let alias = self.alias_of_kind(key, expected)?;
        if rules::alias_change_needs_running() && !self.is_running(key.quest()) {
            return Err(AliasError::NotRunning(key.clone()));
        }
        Ok(alias.clone())
    }

    fn is_running(&self, quest: &QuestKey) -> bool {
        self.states.get(quest).is_some_and(QuestState::is_running)
    }

    fn content(&self, key: &AliasKey) -> Option<&AliasContent> {
        self.states.get(key.quest())?.aliases.get(&key.alias_id())
    }

    pub(crate) fn reference(&self, key: &AliasKey) -> Result<Option<ScriptRef>, AliasError> {
        self.alias_of_kind(key, AliasKind::Reference)?;
        Ok(match self.content(key) {
            Some(AliasContent::Ref(reference)) => Some(reference.clone()),
            _ => None,
        })
    }

    /// Holds `reference` with the type the caller gives, whatever the fill rules and reservations
    /// say.
    pub(crate) fn force_ref_to(
        &mut self,
        key: &AliasKey,
        reference: &ScriptRef,
    ) -> Result<(), AliasError> {
        let alias = self.alias_to_add_to(key, AliasKind::Reference)?;
        let held_already = matches!(
            self.content(key),
            Some(AliasContent::Ref(held)) if held.key == reference.key
        );
        if held_already && !rules::force_same_reference_events() {
            self.state_mut(key.quest())
                .set_alias_content(alias.alias_id, Some(AliasContent::Ref(reference.clone())));
            return Ok(());
        }
        self.clear_alias(key, &alias);
        self.fill_alias(key.quest(), &alias, AliasContent::Ref(reference.clone()));
        Ok(())
    }

    pub(crate) fn clear_reference(&mut self, key: &AliasKey) -> Result<(), AliasError> {
        let alias = self.alias_of_kind(key, AliasKind::Reference)?.clone();
        self.clear_alias(key, &alias);
        Ok(())
    }

    pub(crate) fn apply_to_ref(
        &mut self,
        key: &AliasKey,
        reference: &RefKey,
    ) -> Result<(), AliasError> {
        self.alias_of_kind(key, AliasKind::Reference)?;
        self.effects.apply(key, reference);
        Ok(())
    }

    pub(crate) fn remove_from_ref(
        &mut self,
        key: &AliasKey,
        reference: &RefKey,
    ) -> Result<(), AliasError> {
        self.alias_of_kind(key, AliasKind::Reference)?;
        self.effects.remove(key, reference);
        Ok(())
    }

    pub(crate) fn location(&self, key: &AliasKey) -> Result<Option<LocationKey>, AliasError> {
        self.alias_of_kind(key, AliasKind::Location)?;
        Ok(match self.content(key) {
            Some(AliasContent::Location(location)) => Some(location.clone()),
            _ => None,
        })
    }

    pub(crate) fn force_location_to(
        &mut self,
        key: &AliasKey,
        location: &LocationKey,
    ) -> Result<(), AliasError> {
        let alias = self.alias_to_add_to(key, AliasKind::Location)?;
        let held_already = matches!(
            self.content(key),
            Some(AliasContent::Location(held)) if held == location
        );
        if held_already && !rules::force_same_reference_events() {
            return Ok(());
        }
        self.clear_alias(key, &alias);
        self.fill_alias(
            key.quest(),
            &alias,
            AliasContent::Location(location.clone()),
        );
        Ok(())
    }

    pub(crate) fn clear_location(&mut self, key: &AliasKey) -> Result<(), AliasError> {
        let alias = self.alias_of_kind(key, AliasKind::Location)?.clone();
        self.clear_alias(key, &alias);
        Ok(())
    }

    /// The references of a collection alias in index order; empty when it holds none.
    pub(crate) fn collection(&self, key: &AliasKey) -> Result<&[ScriptRef], AliasError> {
        self.alias_of_kind(key, AliasKind::Collection)?;
        Ok(self.content(key).map_or(&[][..], AliasContent::references))
    }

    pub(crate) fn collection_at(
        &self,
        key: &AliasKey,
        index: i32,
    ) -> Result<ScriptRef, AliasError> {
        let references = self.collection(key)?;
        usize::try_from(index)
            .ok()
            .and_then(|at| references.get(at))
            .cloned()
            .ok_or_else(|| AliasError::IndexOutOfRange {
                alias: key.clone(),
                index,
                count: references.len(),
            })
    }

    pub(crate) fn collection_find(
        &self,
        key: &AliasKey,
        reference: &RefKey,
    ) -> Result<Option<i32>, AliasError> {
        Ok(self
            .collection(key)?
            .iter()
            .position(|held| &held.key == reference)
            .map(|at| i32::try_from(at).unwrap_or(i32::MAX)))
    }

    pub(crate) fn collection_add(
        &mut self,
        key: &AliasKey,
        reference: &ScriptRef,
    ) -> Result<(), AliasError> {
        let alias = self.alias_to_add_to(key, AliasKind::Collection)?;
        let held = self.collection(key)?;
        let duplicate = held.iter().position(|other| other.key == reference.key);
        if let Some(at) = duplicate
            && rules::collection_duplicates() == CollectionDuplicate::Ignore
        {
            let mut references = held.to_vec();
            references[at] = reference.clone();
            self.state_mut(key.quest())
                .set_alias_content(alias.alias_id, Some(AliasContent::Collection(references)));
            return Ok(());
        }
        if alias.reserves() {
            self.reservations.reserve(&reference.key, key);
        }
        let state = self.state_mut(key.quest());
        let mut references = match state.aliases.remove(&alias.alias_id) {
            Some(AliasContent::Collection(references)) => references,
            _ => Vec::new(),
        };
        references.push(reference.clone());
        state.set_alias_content(alias.alias_id, Some(AliasContent::Collection(references)));
        self.sink.script(QuestEvent::AliasFilled {
            alias: key.clone(),
            target: AliasTarget::Ref(reference.clone()),
        });
        Ok(())
    }

    pub(crate) fn collection_remove(
        &mut self,
        key: &AliasKey,
        reference: &RefKey,
    ) -> Result<(), AliasError> {
        let alias = self.alias_of_kind(key, AliasKind::Collection)?.clone();
        let state = self.state_mut(key.quest());
        let Some(AliasContent::Collection(mut references)) = state.aliases.remove(&alias.alias_id)
        else {
            return Ok(());
        };
        let removed = references
            .iter()
            .position(|held| &held.key == reference)
            .map(|at| rules::collection_remove(&mut references, at));
        state.set_alias_content(alias.alias_id, Some(AliasContent::Collection(references)));
        if let Some(removed) = removed {
            self.reservations.release(&removed.key, key);
            self.sink.script(QuestEvent::AliasCleared {
                alias: key.clone(),
                target: AliasTarget::Ref(removed),
            });
        }
        Ok(())
    }

    pub(crate) fn collection_remove_all(&mut self, key: &AliasKey) -> Result<(), AliasError> {
        let alias = self.alias_of_kind(key, AliasKind::Collection)?.clone();
        self.clear_alias(key, &alias);
        Ok(())
    }
}
