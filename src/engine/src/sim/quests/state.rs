//! The live state of each quest, and the cross-quest records aliases keep.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::errors::AliasFillCause;
use super::events::{ObjectiveFlags, StoryEvent};
use super::keys::{AliasKey, LocationKey, QuestKey, RefKey, ScriptRef};
use crate::conditions::Subject;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct QuestState {
    pub(crate) run: RunState,
    /// Whether the quest ever started, for Run Once.
    pub(crate) ever_started: bool,
    pub(crate) completed: bool,
    pub(crate) failed: bool,
    /// The tracked flag.
    pub(crate) active: bool,
    pub(crate) stages_done: BTreeSet<u16>,
    /// Stage to the index of the log entry it shows.
    pub(crate) shown_entries: BTreeMap<u16, u32>,
    /// Absent: all flags false.
    pub(crate) objectives: BTreeMap<u16, ObjectiveFlags>,
    /// By alias id; absent: empty.
    pub(crate) aliases: BTreeMap<u32, AliasContent>,
    /// Optional aliases the last start left empty, by alias id, with the reason.
    pub(crate) unfilled_optional: BTreeMap<u32, AliasFillCause>,
    /// `UpdateCurrentInstanceGlobal` snapshots by global form key.
    pub(crate) instance_globals: BTreeMap<String, f32>,
}

impl QuestState {
    pub(crate) fn is_running(&self) -> bool {
        matches!(self.run, RunState::Running { .. })
    }

    /// The story event the running quest started from.
    pub(crate) fn story(&self) -> Option<&StoryEvent> {
        match &self.run {
            RunState::Running { story } => story.as_ref(),
            RunState::Stopped => None,
        }
    }

    /// The highest stage done, 0 when none is: what `GetStage` and `GetCurrentStageID` answer
    /// (the shipped `Quest.psc` calls it "the highest completed stage").
    pub(crate) fn current_stage(&self) -> u16 {
        self.stages_done.last().copied().unwrap_or(0)
    }

    /// Everything a reset or a restart clears; the run state and the alias contents stay.
    pub(crate) fn clear_progress(&mut self) {
        self.completed = false;
        self.failed = false;
        self.stages_done.clear();
        self.shown_entries.clear();
        self.objectives.clear();
        self.instance_globals.clear();
    }

    pub(crate) fn objective(&self, index: u16) -> ObjectiveFlags {
        self.objectives.get(&index).copied().unwrap_or_default()
    }

    pub(crate) fn set_objective(&mut self, index: u16, flags: ObjectiveFlags) {
        if flags == ObjectiveFlags::default() {
            self.objectives.remove(&index);
        } else {
            self.objectives.insert(index, flags);
        }
    }

    /// The one place that keeps "an empty alias is absent".
    pub(crate) fn set_alias_content(&mut self, alias_id: u32, content: Option<AliasContent>) {
        match content.filter(|content| !content.is_empty()) {
            Some(content) => self.aliases.insert(alias_id, content),
            None => self.aliases.remove(&alias_id),
        };
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum RunState {
    #[default]
    Stopped,
    Running {
        story: Option<StoryEvent>,
    },
}

/// What a filled alias holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AliasContent {
    Ref(ScriptRef),
    Location(LocationKey),
    /// In the order of adding.
    Collection(Vec<ScriptRef>),
}

impl AliasContent {
    fn is_empty(&self) -> bool {
        matches!(self, Self::Collection(references) if references.is_empty())
    }

    /// What a condition naming the alias runs on: its reference or location; `None` for a
    /// collection, which holds no single one.
    pub(crate) fn subject(&self) -> Option<Subject<'_>> {
        match self {
            Self::Ref(reference) => Some(Subject::Reference(reference.key.as_str())),
            Self::Location(location) => Some(Subject::Location(location.as_str())),
            Self::Collection(_) => None,
        }
    }

    /// The references it holds, in index order.
    pub fn references(&self) -> &[ScriptRef] {
        match self {
            Self::Ref(reference) => std::slice::from_ref(reference),
            Self::Location(_) => &[],
            Self::Collection(references) => references,
        }
    }
}

/// References held by aliases with the Reserves flag. A later reservation of the same reference
/// takes it over; a release only frees what the releasing alias holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Reservations(HashMap<RefKey, AliasKey>);

impl Reservations {
    pub(crate) fn reserve(&mut self, reference: &RefKey, alias: &AliasKey) {
        self.0.insert(reference.clone(), alias.clone());
    }

    pub(crate) fn release(&mut self, reference: &RefKey, alias: &AliasKey) {
        if self.0.get(reference) == Some(alias) {
            self.0.remove(reference);
        }
    }

    /// Whether an alias of a quest other than `quest` reserves the reference.
    pub(crate) fn held_elsewhere(&self, reference: &RefKey, quest: &QuestKey) -> bool {
        self.0
            .get(reference)
            .is_some_and(|holder| holder.quest() != quest)
    }

    #[cfg(test)]
    pub(crate) fn holder(&self, reference: &RefKey) -> Option<&AliasKey> {
        self.0.get(reference)
    }
}

/// `ApplyToRef` records: an alias's effect data recorded on a reference. Stored, not applied.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct AliasEffects(BTreeSet<(AliasKey, RefKey)>);

impl AliasEffects {
    pub(crate) fn apply(&mut self, alias: &AliasKey, reference: &RefKey) {
        self.0.insert((alias.clone(), reference.clone()));
    }

    pub(crate) fn remove(&mut self, alias: &AliasKey, reference: &RefKey) {
        self.0.remove(&(alias.clone(), reference.clone()));
    }

    #[cfg(test)]
    pub(crate) fn contains(&self, alias: &AliasKey, reference: &RefKey) -> bool {
        self.0.contains(&(alias.clone(), reference.clone()))
    }
}
