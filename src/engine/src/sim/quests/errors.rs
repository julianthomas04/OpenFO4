//! Every error and outcome type the quest functions return.

use std::fmt;

use super::events::AliasEventMember;
use super::keys::{AliasKey, AliasKind, QuestKey};
use crate::sim::world_clock::ClockError;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ResolveError {
    /// The form is not a quest in the catalog. With no alias this is the normal answer for a
    /// plain form: the value is not the quest system's.
    #[error("{form_key} is not a quest")]
    NotAQuest { form_key: String },
    /// A `QuestKey` the caller holds names no quest.
    #[error("unknown quest {0}")]
    UnknownQuest(QuestKey),
    /// The quest exists but has no alias with this id (or the id is negative).
    #[error("quest {quest} has no alias {alias_id}")]
    UnknownAlias { quest: QuestKey, alias_id: i32 },
    /// The text has the alias separator but not a number after it.
    #[error("{key} is not a quest or alias key")]
    MalformedKey { key: String },
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OwnerLookupError {
    #[error("{0} is not a known form of this kind")]
    UnknownForm(String),
    /// The record names no quest.
    #[error("{0} names no quest")]
    NoOwner(String),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum QuestError {
    #[error("unknown quest {0}")]
    UnknownQuest(QuestKey),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartOutcome {
    Started,
    AlreadyRunning,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StartError {
    #[error("unknown quest {0}")]
    UnknownQuest(QuestKey),
    /// Only if `rules::start_when_running` says a second start fails (to measure).
    #[error("quest {0} is already running")]
    AlreadyRunning(QuestKey),
    #[error("quest {0} is run-once and ran before")]
    RunOnceEnded(QuestKey),
    /// A required alias did not fill; the first one in record order.
    #[error("quest {} cannot start: alias {alias}: {cause}", alias.quest())]
    AliasNotFilled {
        alias: AliasKey,
        cause: AliasFillCause,
    },
}

/// Why an alias stayed empty. `Deferred` is the engine's gap (a fill not built yet), `Failed` a
/// fill that vanilla would also fail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AliasFillCause {
    Empty,
    Failed(FillFailure),
    Deferred(DeferredFill),
}

impl fmt::Display for AliasFillCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("the data gives it nothing to hold"),
            Self::Failed(failure) => write!(f, "fill failed: {failure}"),
            Self::Deferred(deferred) => write!(f, "fill not built: {deferred}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FillFailure {
    NoMatch,
    Ambiguous {
        matches: usize,
    },
    InitiallyDisabled,
    /// The reference is an actor that starts dead.
    Dead,
    Reserved,
    SourceEmpty {
        alias: AliasKey,
    },
    /// A fill condition could not be answered (unsupported function or script variable).
    NotPassed {
        function: u16,
    },
    /// A from-event alias, and the quest was started without a story event.
    NoEvent,
    /// A from-event alias reads one event code and another event started the quest.
    EventCodeMismatch {
        alias_event: String,
        raised: String,
    },
    /// The event the quest started from does not carry the member the alias takes.
    EventMemberMissing {
        member: AliasEventMember,
    },
    /// The alias data names no member this kind of alias can take.
    EventMemberNotFillable,
}

impl fmt::Display for FillFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoMatch => f.write_str("nothing matches"),
            Self::Ambiguous { matches } => write!(f, "{matches} candidates match"),
            Self::InitiallyDisabled => f.write_str("the reference is initially disabled"),
            Self::Dead => f.write_str("the reference starts dead"),
            Self::Reserved => f.write_str("the reference is reserved by another quest"),
            Self::SourceEmpty { alias } => write!(f, "alias {alias} it reads from is empty"),
            Self::NotPassed { function } => {
                write!(f, "condition function {function} could not be answered")
            }
            Self::NoEvent => f.write_str("the quest was not started by a story event"),
            Self::EventCodeMismatch {
                alias_event,
                raised,
            } => write!(
                f,
                "the alias reads a {alias_event} event and a {raised} event started the quest"
            ),
            Self::EventMemberMissing { member } => {
                write!(f, "the starting event carries no {member}")
            }
            Self::EventMemberNotFillable => {
                f.write_str("the alias data names no event member this alias can take")
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeferredFill {
    /// The fill needs what the quest system is not handed yet: the loaded area, the player's
    /// position or place, or a keyword narrowing no data uses.
    NotBuilt,
    /// The database lacks `placed_linked_refs`, which every near-alias fill reads. An alias that
    /// reads a deferred alias of the same quest is deferred for the same reason.
    NearAlias,
}

impl fmt::Display for DeferredFill {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotBuilt => {
                "the fill needs the loaded area, the player's place or a keyword narrowing, not built yet"
            }
            Self::NearAlias => {
                "near-alias fills need the placed_linked_refs table, which the database lacks"
            }
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResetOutcome {
    /// Progress cleared; the quest stays stopped (`rules::restart_after_reset` said no).
    Reset,
    /// Progress cleared and the quest started again (`rules::restart_after_reset`).
    Restarted,
    /// Progress cleared, the restart failed; the quest is stopped.
    RestartFailed(StartError),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ResetError {
    #[error("unknown quest {0}")]
    UnknownQuest(QuestKey),
    /// Only if `rules::reset_allowed` refuses a run-once quest (to measure).
    #[error("quest {0} is run-once and cannot be reset")]
    RunOnce(QuestKey),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StageError {
    #[error("unknown quest {0}")]
    UnknownQuest(QuestKey),
    /// Negative or above 65535: no stage can have this index.
    #[error("quest {quest} has no stage {stage}")]
    StageOutOfRange { quest: QuestKey, stage: i32 },
    /// Only if `rules::undefined_stage_settable` says no (to measure).
    #[error("quest {quest} defines no stage {stage}")]
    UndefinedStage { quest: QuestKey, stage: u16 },
    /// Done before, and the quest lacks Allow Repeated Stages.
    #[error("stage {stage} of quest {quest} is already done")]
    AlreadyDone { quest: QuestKey, stage: u16 },
    /// Only if `rules::stage_on_stopped_quest` says refuse (to measure).
    #[error("quest {0} is not running")]
    NotRunning(QuestKey),
    /// `rules::stage_on_stopped_quest` says start first, and the start failed.
    #[error(transparent)]
    StartFailed(StartError),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ObjectiveError {
    #[error("unknown quest {0}")]
    UnknownQuest(QuestKey),
    #[error("quest {quest} has no objective {objective}")]
    UndefinedObjective { quest: QuestKey, objective: i32 },
    /// Only if `rules::objective_change_needs_running` says so (to measure).
    #[error("quest {0} is not running")]
    NotRunning(QuestKey),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InstanceGlobalError {
    #[error("unknown quest {0}")]
    UnknownQuest(QuestKey),
    #[error("unknown global {0}")]
    UnknownGlobal(String),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AliasError {
    #[error("unknown quest {0}")]
    UnknownQuest(QuestKey),
    #[error("unknown alias {0}")]
    UnknownAlias(AliasKey),
    #[error("alias {alias} is a {actual:?} alias, the call needs {expected:?}")]
    WrongKind {
        alias: AliasKey,
        expected: AliasKind,
        actual: AliasKind,
    },
    /// Only if `rules::alias_change_needs_running` says so (to measure).
    #[error("the quest of alias {0} is not running")]
    NotRunning(AliasKey),
    #[error("alias {alias} holds {count} references, index {index} is outside")]
    IndexOutOfRange {
        alias: AliasKey,
        index: i32,
        count: usize,
    },
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum GlobalError {
    #[error("unknown global {0}")]
    UnknownGlobal(String),
    /// The clock refused the value (e.g. `GameHour` outside 0..=24).
    #[error("global {global}: {error}")]
    ClockRefused { global: String, error: ClockError },
    /// A clock-backed global that scripts may not write (`rules::clock_global_writable`, to measure).
    #[error("global {0} follows the world clock and cannot be set")]
    ClockOwned(String),
    /// The data marks the global constant.
    #[error("global {0} is constant")]
    Constant(String),
}
