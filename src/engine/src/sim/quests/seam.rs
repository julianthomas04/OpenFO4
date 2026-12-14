//! Lookups the script side and the engine make: resolving keys, the script object listing, who
//! holds a reference, owner quests, and a read-only view of one quest's state.

use std::collections::{BTreeMap, BTreeSet};

use super::errors::{
    AliasFillCause, InstanceGlobalError, OwnerLookupError, QuestError, ResolveError,
};
use super::events::{ObjectiveFlags, StoryEvent};
use super::facts::RefTypes;
use super::keys::{
    AliasKey, AliasKind, HostKey, QuestKey, RefKey, RefScriptType, ScriptObject, ScriptObjectEntry,
};
use super::state::{AliasContent, RunState};
use super::{QuestSystem, WorldInputs};
use crate::assets::db::quests::{OwnerQuests, Quest};

/// One quest's state as the debug tools and the Pip-Boy read it.
#[derive(Clone, Debug, PartialEq)]
pub struct QuestStateView<'a> {
    pub running: bool,
    /// The story event that started the running quest, if one did.
    pub story: Option<&'a StoryEvent>,
    pub completed: bool,
    pub failed: bool,
    pub active: bool,
    pub current_stage: u16,
    pub stages_done: &'a BTreeSet<u16>,
    /// Stage to the index of the log entry it shows.
    pub shown_entries: &'a BTreeMap<u16, u32>,
    /// Objectives with any flag set.
    pub objectives: &'a BTreeMap<u16, ObjectiveFlags>,
    /// The filled aliases in record order.
    pub aliases: Vec<(u32, &'a AliasContent)>,
    /// Optional aliases the last start left empty, with the reason.
    pub unfilled_optional: &'a BTreeMap<u32, AliasFillCause>,
}

impl QuestSystem {
    pub(crate) fn resolve_object(
        &self,
        form_key: &str,
        alias: Option<i32>,
    ) -> Result<ScriptObject, ResolveError> {
        let quest = self
            .catalog
            .quest(form_key)
            .ok_or_else(|| ResolveError::NotAQuest {
                form_key: form_key.to_owned(),
            })?;
        match alias {
            None => Ok(ScriptObject::Quest(QuestKey::new(form_key))),
            Some(alias_id) => alias_object(quest, alias_id),
        }
    }

    pub(crate) fn get_alias(
        &self,
        key: &QuestKey,
        alias_id: i32,
    ) -> Result<ScriptObject, ResolveError> {
        let quest = self
            .catalog
            .quest(key.as_str())
            .ok_or_else(|| ResolveError::UnknownQuest(key.clone()))?;
        alias_object(quest, alias_id)
    }

    /// A whole-text quest key wins over a split, so a quest whose key contains the alias
    /// separator still resolves.
    pub(crate) fn parse_object(&self, host_key: &str) -> Result<ScriptObject, ResolveError> {
        if self.catalog.quest(host_key).is_some() {
            return Ok(ScriptObject::Quest(QuestKey::new(host_key)));
        }
        match HostKey::parse(host_key) {
            HostKey::Form(form_key) => Err(ResolveError::NotAQuest {
                form_key: form_key.to_owned(),
            }),
            HostKey::Malformed => Err(ResolveError::MalformedKey {
                key: host_key.to_owned(),
            }),
            HostKey::Alias { quest, alias_id } => {
                let alias_id = i32::try_from(alias_id).map_err(|_| ResolveError::MalformedKey {
                    key: host_key.to_owned(),
                })?;
                self.resolve_object(quest, Some(alias_id))
            }
        }
    }

    /// Quests in form key order, each quest's aliases right after it in alias id order.
    pub(crate) fn script_objects(&self) -> impl Iterator<Item = ScriptObjectEntry> + '_ {
        self.catalog.quests.values().flat_map(|quest| {
            let key = QuestKey::new(quest.form_key.as_str());
            let start_game_enabled = quest.start_game_enabled();
            let aliases = quest.aliases.values().map({
                let key = key.clone();
                move |alias| ScriptObjectEntry {
                    object: ScriptObject::Alias {
                        key: AliasKey::new(key.clone(), alias.alias_id),
                        kind: alias.kind,
                    },
                    start_game_enabled,
                }
            });
            std::iter::once(ScriptObjectEntry {
                object: ScriptObject::Quest(key),
                start_game_enabled,
            })
            .chain(aliases)
        })
    }

    /// Filled aliases holding the reference, in quest key then alias id order.
    pub(crate) fn aliases_holding(&self, reference: &RefKey) -> Vec<(AliasKey, AliasKind)> {
        self.catalog
            .quests
            .values()
            .flat_map(|quest| {
                let key = QuestKey::new(quest.form_key.as_str());
                let state = self.states.get(&key);
                quest.aliases.values().filter_map(move |alias| {
                    let content = state?.aliases.get(&alias.alias_id)?;
                    content
                        .references()
                        .iter()
                        .any(|held| &held.key == reference)
                        .then(|| (AliasKey::new(key.clone(), alias.alias_id), alias.kind))
                })
            })
            .collect()
    }

    /// `Actor` for the player and placed actors, else the type an alias stores the reference
    /// with, else unknown.
    pub(crate) fn ref_script_type(
        &self,
        reference: &RefKey,
        facts: &RefTypes,
    ) -> Option<RefScriptType> {
        if facts.is_actor(reference) {
            return Some(RefScriptType::Actor);
        }
        self.catalog.quests.keys().find_map(|quest| {
            let state = self.states.get(&QuestKey::new(quest.as_str()))?;
            state.aliases.values().find_map(|content| {
                content
                    .references()
                    .iter()
                    .find(|held| &held.key == reference)
                    .map(|held| held.script_type)
            })
        })
    }

    pub(crate) fn scene_owner(&self, scene: &str) -> Result<QuestKey, OwnerLookupError> {
        owner(&self.catalog.scene_quests, scene)
    }

    pub(crate) fn topic_info_owner(&self, info: &str) -> Result<QuestKey, OwnerLookupError> {
        owner(&self.catalog.topic_info_quests, info)
    }

    pub(crate) fn package_owner(&self, package: &str) -> Result<QuestKey, OwnerLookupError> {
        owner(&self.catalog.package_quests, package)
    }

    pub(crate) fn quest_by_editor_id(&self, editor_id: &str) -> Option<QuestKey> {
        self.editor_ids
            .get(&editor_id.to_ascii_lowercase())
            .cloned()
    }

    pub(crate) fn state_view(&self, key: &QuestKey) -> Option<QuestStateView<'_>> {
        let (quest, state) = self.known(key)?;
        let story = match &state.run {
            RunState::Running { story } => story.as_ref(),
            RunState::Stopped => None,
        };
        Some(QuestStateView {
            running: state.is_running(),
            story,
            completed: state.completed,
            failed: state.failed,
            active: state.active,
            current_stage: state.current_stage,
            stages_done: &state.stages_done,
            shown_entries: &state.shown_entries,
            objectives: &state.objectives,
            aliases: quest
                .aliases_in_record_order()
                .into_iter()
                .filter_map(|alias| Some((alias.alias_id, state.aliases.get(&alias.alias_id)?)))
                .collect(),
            unfilled_optional: &state.unfilled_optional,
        })
    }

    /// Snapshots the global for the quest's text when the quest's text reads it.
    pub(crate) fn update_instance_global(
        &mut self,
        key: &QuestKey,
        global: &str,
        world: &WorldInputs<'_>,
    ) -> Result<bool, InstanceGlobalError> {
        let (quest, _) = self
            .known(key)
            .ok_or_else(|| InstanceGlobalError::UnknownQuest(key.clone()))?;
        let value = world
            .globals
            .value(global, world.clock)
            .map_err(|_| InstanceGlobalError::UnknownGlobal(global.to_owned()))?;
        if !quest
            .text_globals
            .iter()
            .any(|text_global| text_global == global)
        {
            return Ok(false);
        }
        self.state_mut(key)
            .instance_globals
            .insert(global.to_owned(), value);
        Ok(true)
    }

    pub(crate) fn set_active(&mut self, key: &QuestKey, active: bool) -> Result<(), QuestError> {
        if self.known(key).is_none() {
            return Err(QuestError::UnknownQuest(key.clone()));
        }
        self.state_mut(key).active = active;
        Ok(())
    }
}

fn alias_object(quest: &Quest, alias_id: i32) -> Result<ScriptObject, ResolveError> {
    let key = QuestKey::new(quest.form_key.as_str());
    let alias = u32::try_from(alias_id)
        .ok()
        .and_then(|id| quest.aliases.get(&id))
        .ok_or_else(|| ResolveError::UnknownAlias {
            quest: key.clone(),
            alias_id,
        })?;
    Ok(ScriptObject::Alias {
        key: AliasKey::new(key, alias.alias_id),
        kind: alias.kind,
    })
}

fn owner(owners: &OwnerQuests, form_key: &str) -> Result<QuestKey, OwnerLookupError> {
    match owners.get(form_key) {
        None => Err(OwnerLookupError::UnknownForm(form_key.to_owned())),
        Some(None) => Err(OwnerLookupError::NoOwner(form_key.to_owned())),
        Some(Some(quest)) => Ok(QuestKey::new(quest)),
    }
}
