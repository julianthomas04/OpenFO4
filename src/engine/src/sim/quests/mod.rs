//! The quest system: live quest state, the operations scripts and the engine run on it, and the
//! two queues that report what happened. Plain data, no script machine: the script side reaches
//! it through the `SimWorld` methods in `natives.rs` and reads it back through the queues.

mod aliases;
mod commands;
mod conditions;
mod created;
mod debug_commands;
mod debug_runner;
mod engine_events;
mod errors;
mod events;
mod facts;
mod fill;
mod keys;
mod lifecycle;
mod natives;
mod objectives;
mod player_view;
pub(crate) mod rules;
mod script_vars;
mod seam;
mod stages;
mod state;
mod story;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
mod text;
mod world_facts;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

pub use commands::QuestCommand;
pub use created::{CreatePlacement, CreatedReference};
pub use debug_commands::{
    DebugCommandError, DebugQuestCommand, QuestOverviewRow, parse_debug_script,
};
pub use debug_runner::{
    DebugCommandTarget, DebugFrame, DebugQuestRunner, HOLD_GIVE_UP_SECONDS,
    HOLD_WARN_INTERVAL_SECONDS,
};
pub use errors::{
    AliasError, AliasFillCause, DeferredFill, FillFailure, GlobalError, InstanceGlobalError,
    ObjectiveError, OwnerLookupError, QuestError, ResetError, ResetOutcome, ResolveError,
    StageError, StartError, StartOutcome,
};
pub use events::{
    AliasEventMember, AliasTarget, ObjectiveFlags, QuestEvent, QuestEventRecord, QuestNotice,
    StoryEvent, StoryEventCode,
};
pub use facts::{PLAYER_REF, RefTypes};
pub use keys::{
    AliasKey, AliasKind, FormRef, LocationKey, QuestKey, RefKey, RefScriptType, ScriptObject,
    ScriptObjectEntry, ScriptRef,
};
pub use player_view::{QuestClass, QuestTarget};
pub use script_vars::{NoScriptVariables, ScriptContext, ScriptVariables};
pub use seam::QuestStateView;
pub use state::AliasContent;
pub use story::{Blocked, BlockedBy, StoryError, StoryOutcome, StoryReport};
pub use world_facts::{PlayerPlace, WorldFacts};

use crate::assets::db::quests::{Quest, QuestCatalog};
use crate::conditions::ConditionError;
use crate::sim::globals::GlobalStore;
use crate::sim::world_clock::WorldClock;
use conditions::QuestConditionView;
use events::EventSink;
use fill::{AliasFiller, DataFiller};
use state::{AliasEffects, QuestState, Reservations};
use story::StoryState;

/// The state beside the quests that conditions and fills read.
pub(crate) struct WorldInputs<'a> {
    pub(crate) globals: &'a GlobalStore,
    pub(crate) clock: &'a WorldClock,
    pub(crate) facts: &'a RefTypes,
    pub(crate) world: &'a WorldFacts,
}

/// One log entry whose conditions could not be answered: quest, stage, entry index.
pub(crate) type LogEntryId = (QuestKey, u16, u32);

pub(crate) struct QuestSystem {
    catalog: Arc<QuestCatalog>,
    /// One entry per catalog quest, made at install. Looked up by key only: its order must never
    /// reach an event or a listing.
    states: HashMap<QuestKey, QuestState>,
    reservations: Reservations,
    effects: AliasEffects,
    sink: EventSink,
    filler: Box<dyn AliasFiller>,
    /// Lowercase editor id to quest.
    editor_ids: HashMap<String, QuestKey>,
    /// Log entries with a condition that could not be answered, which counted as not passed,
    /// with the latest reason.
    unanswered_entries: BTreeMap<LogEntryId, ConditionError>,
    /// The Story Manager tree and what its events started.
    story: StoryState,
}

impl Default for QuestSystem {
    fn default() -> Self {
        Self::with_filler(Box::new(DataFiller))
    }
}

impl QuestSystem {
    /// No catalog: every quest is unknown.
    pub(crate) fn with_filler(filler: Box<dyn AliasFiller>) -> Self {
        Self {
            catalog: Arc::default(),
            states: HashMap::new(),
            reservations: Reservations::default(),
            effects: AliasEffects::default(),
            sink: EventSink::default(),
            filler,
            editor_ids: HashMap::new(),
            unanswered_entries: BTreeMap::new(),
            story: StoryState::default(),
        }
    }

    /// Replaces the catalog and every quest's state with the stopped state of a new session.
    /// Evaluates no condition, starts nothing and queues nothing; the queues and their numbering
    /// stay.
    pub(crate) fn install(&mut self, catalog: Arc<QuestCatalog>) {
        self.states = catalog
            .quests
            .keys()
            .map(|key| (QuestKey::new(key.as_str()), QuestState::default()))
            .collect();
        self.editor_ids = catalog
            .quests
            .values()
            .filter_map(|quest| {
                let editor_id = quest.editor_id.as_deref()?;
                Some((
                    editor_id.to_ascii_lowercase(),
                    QuestKey::new(quest.form_key.as_str()),
                ))
            })
            .collect();
        self.reservations = Reservations::default();
        self.effects = AliasEffects::default();
        self.unanswered_entries.clear();
        self.story.forget_history();
        self.catalog = catalog;
    }

    pub(crate) fn catalog(&self) -> &QuestCatalog {
        &self.catalog
    }

    pub(crate) fn shared_catalog(&self) -> Arc<QuestCatalog> {
        Arc::clone(&self.catalog)
    }

    pub(crate) fn sink(&self) -> &EventSink {
        &self.sink
    }

    pub(crate) fn sink_mut(&mut self) -> &mut EventSink {
        &mut self.sink
    }

    #[cfg(test)]
    pub(crate) fn unanswered_entries(&self) -> &BTreeMap<LogEntryId, ConditionError> {
        &self.unanswered_entries
    }

    /// The quest's record and state; `None` for a quest the catalog does not have.
    fn known(&self, key: &QuestKey) -> Option<(&Quest, &QuestState)> {
        let quest = self.catalog.quest(key.as_str())?;
        Some((quest, self.states.get(key)?))
    }

    fn condition_view<'a>(
        &'a self,
        world: &'a WorldInputs<'a>,
        scripts: &'a ScriptContext<'a>,
    ) -> QuestConditionView<'a> {
        QuestConditionView {
            quests: self,
            globals: world.globals,
            clock: world.clock,
            facts: world.world,
            scripts,
        }
    }
}
