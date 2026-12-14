//! Every quest rule the data does not settle, one function each. Each body is the first reading;
//! each is to measure against vanilla, and a measurement changes only the body.

use std::collections::BTreeMap;

use super::events::ObjectiveFlags;
use super::keys::ScriptRef;
use crate::assets::db::quests::{LogEntry, Quest, QuestCatalog};
use crate::sim::globals::ClockGlobal;

/// What `Start()` on a running quest answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SecondStart {
    /// `Ok(StartOutcome::AlreadyRunning)`: no change, and the caller reports success.
    Succeed,
    #[allow(dead_code, reason = "the other reading, until measured")]
    Fail,
}

/// What `SetCurrentStageID` does on a stopped quest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StoppedQuestStage {
    StartFirst,
    #[allow(dead_code, reason = "the other reading, until measured")]
    Refuse,
}

/// What `AddRef` of a reference the collection holds already does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CollectionDuplicate {
    Ignore,
    #[allow(dead_code, reason = "the other reading, until measured")]
    Append,
}

/// To measure: the order start-game quests start in at new game. First reading: priority
/// descending, then form key.
pub(crate) fn start_order(catalog: &QuestCatalog) -> Vec<&Quest> {
    let mut quests: Vec<&Quest> = catalog
        .quests
        .values()
        .filter(|quest| quest.start_game_enabled())
        .collect();
    quests.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| a.form_key.cmp(&b.form_key))
    });
    quests
}

/// To measure: whether `Start()` on a running quest returns true. First reading: it does, and
/// changes nothing.
pub(crate) fn start_when_running() -> SecondStart {
    SecondStart::Succeed
}

/// To measure: whether a required alias the data cannot fill (fill type none) blocks the start.
/// First reading: no.
pub(crate) fn empty_required_alias_blocks() -> bool {
    false
}

/// To measure: the order of several startup stages. First reading: ascending, after `Started`
/// (the position is the body of the start commit).
pub(crate) fn startup_stage_order(quest: &Quest) -> Vec<u16> {
    quest
        .stages
        .values()
        .filter(|stage| stage.is_startup())
        .map(|stage| stage.index)
        .collect()
}

/// To measure: whether a start after a stop clears stages done, objectives and the end flags.
/// First reading: yes.
pub(crate) fn restart_progress() -> bool {
    true
}

/// To measure: whether `SetCurrentStageID` on a stopped quest starts it or fails. First reading:
/// it starts the quest first.
pub(crate) fn stage_on_stopped_quest() -> StoppedQuestStage {
    StoppedQuestStage::StartFirst
}

/// To measure: whether a stage the record does not define can be set. First reading: no.
pub(crate) fn undefined_stage_settable() -> bool {
    false
}

/// To measure: whether setting a done stage without Allow Repeated Stages is refused with no
/// effect at all. First reading: yes.
pub(crate) fn stage_repeat_refused(quest: &Quest, done: bool) -> bool {
    done && !quest.allow_repeated_stages()
}

/// To measure: whether a stage set below the current one becomes current. First reading: the
/// last set stage is current.
pub(crate) fn current_stage_after_set(_current: u16, set: u16) -> u16 {
    set
}

/// To measure: which passing log entry is shown and gives the complete or fail flag. First
/// reading: the first one in record order.
pub(crate) fn shown_log_entry<'a>(passed: &[&'a LogEntry]) -> Option<&'a LogEntry> {
    passed.first().copied()
}

/// To measure: whether completing or failing a quest (by log entry or `CompleteQuest`) stops it.
/// First reading: no; scripts call `Stop()` themselves.
pub(crate) fn completion_stops_quest() -> bool {
    false
}

/// To measure: whether `Reset()` starts the quest again. First reading: if it was running.
pub(crate) fn restart_after_reset(was_running: bool, _quest: &Quest) -> bool {
    was_running
}

/// To measure: whether `Reset()` acts on a run-once quest. First reading: yes.
pub(crate) fn reset_allowed(_quest: &Quest) -> bool {
    true
}

/// To measure inside `OnQuestInit`: `IsStarting()`. First reading: false, since a start finishes
/// inside the call.
pub(crate) fn is_starting_answer() -> bool {
    false
}

/// To measure inside `OnQuestShutdown`: `IsStopping()`. First reading: false, since a stop
/// finishes inside the call.
pub(crate) fn is_stopping_answer() -> bool {
    false
}

/// To measure: whether objective writes need a running quest. First reading: no.
pub(crate) fn objective_change_needs_running() -> bool {
    false
}

/// To measure: which objectives `CompleteAllObjectives` and `FailAllObjectives` touch. First
/// reading: the displayed ones not yet completed or failed, ascending.
pub(crate) fn all_objectives_scope(objectives: &BTreeMap<u16, ObjectiveFlags>) -> Vec<u16> {
    objectives
        .iter()
        .filter(|(_, flags)| flags.displayed && !flags.completed && !flags.failed)
        .map(|(&index, _)| index)
        .collect()
}

/// To measure: whether completing an objective that is not displayed displays it. First
/// reading: no.
pub(crate) fn complete_displays() -> bool {
    false
}

/// To measure: whether `ForceRefTo`, `ForceLocationTo` and `AddRef` need a running quest.
/// First reading: yes.
pub(crate) fn alias_change_needs_running() -> bool {
    true
}

/// To measure: whether `ForceRefTo` with the reference already held raises events. First
/// reading: no events and no change.
pub(crate) fn force_same_reference_events() -> bool {
    false
}

/// To measure: `AddRef` of a reference the collection already holds. First reading: no change.
pub(crate) fn collection_duplicates() -> CollectionDuplicate {
    CollectionDuplicate::Ignore
}

/// To measure: the order of a collection after `RemoveRef`. First reading: the gap closes and
/// the order of the rest is kept.
pub(crate) fn collection_remove(references: &mut Vec<ScriptRef>, index: usize) -> ScriptRef {
    references.remove(index)
}

/// To measure: which clock globals a script may set. First reading: `GameHour` and `TimeScale`.
pub(crate) fn clock_global_writable(global: ClockGlobal) -> bool {
    matches!(global, ClockGlobal::GameHour | ClockGlobal::TimeScale)
}

/// To measure: whether `SetValue` rounds on short and long globals. First reading: no rounding.
pub(crate) fn stored_global_value(value: f32) -> f32 {
    value
}

/// To measure: whether `GameMonth` counts from 0 or 1. First reading: the value the clock was
/// started from, read back unchanged.
pub(crate) fn game_month_value(clock_month: u8) -> f32 {
    f32::from(clock_month)
}
