//! `Quest`: run state, stages and objectives of a quest. Each native asks the quest system and
//! answers at once, so a read after a write in the same function sees the write.

use super::{NativeCall, NativeEntry, NativeError, NativeOutcome, acknowledge, answer};
use crate::papyrus::effects::{HostIdentity, QuestHost, QuestHostError, QuestResult};
use crate::papyrus::value::Value;

natives! {
    "Quest"."Start" => start,
    "Quest"."Stop" => stop,
    "Quest"."Reset" => reset,
    "Quest"."IsRunning" => is_running,
    "Quest"."IsStarting" => is_starting,
    "Quest"."IsStopping" => is_stopping,
    "Quest"."IsStopped" => is_stopped,
    "Quest"."IsActive" => is_active,
    "Quest"."IsCompleted" => is_completed,
    "Quest"."SetActive" => set_active,
    "Quest"."CompleteQuest" => complete_quest,
    "Quest"."GetCurrentStageID" => get_current_stage_id,
    "Quest"."IsStageDone" => is_stage_done,
    "Quest"."SetCurrentStageID" => set_current_stage_id,
    "Quest"."HasObjective" => has_objective,
    "Quest"."IsObjectiveDisplayed" => is_objective_displayed,
    "Quest"."IsObjectiveCompleted" => is_objective_completed,
    "Quest"."IsObjectiveFailed" => is_objective_failed,
    "Quest"."SetObjectiveDisplayed" => set_objective_displayed,
    "Quest"."SetObjectiveCompleted" => set_objective_completed,
    "Quest"."SetObjectiveFailed" => set_objective_failed,
    "Quest"."CompleteAllObjectives" => complete_all_objectives,
    "Quest"."FailAllObjectives" => fail_all_objectives,
    "Quest"."GetAlias" => get_alias,
    "Quest"."UpdateCurrentInstanceGlobal" => update_current_instance_global,
    "Quest"."ResetSpeechChallenges" => reset_speech_challenges,
}

type NativeResult = Result<NativeOutcome, NativeError>;

fn flag(
    call: &NativeCall<'_>,
    read: impl FnOnce(&dyn QuestHost, &HostIdentity) -> QuestResult<bool>,
) -> NativeResult {
    let quest = call.self_identity()?;
    answer(read(&*call.quests, &quest), Value::Bool)
}

fn objective_flag(
    call: &NativeCall<'_>,
    read: impl FnOnce(&dyn QuestHost, &HostIdentity, i32) -> QuestResult<bool>,
) -> NativeResult {
    let quest = call.self_identity()?;
    let objective = call.int(0)?;
    answer(read(&*call.quests, &quest, objective), Value::Bool)
}

/// A call that succeeds answers `true`; a refusal answers `false`, because the quest system
/// refusing is an ordinary outcome of the script's request, not a script error. An unknown form
/// is still an error.
fn answer_success_or_refusal(result: QuestResult<()>) -> NativeResult {
    match result {
        Ok(()) => Ok(NativeOutcome::Return(Value::Bool(true))),
        Err(QuestHostError::Refused(reason)) => {
            tracing::debug!(%reason, "the quest system refused the call");
            Ok(NativeOutcome::Return(Value::Bool(false)))
        }
        Err(error) => Err(error.into()),
    }
}

/// `bool Start()`: false when the quest system refuses, say a required alias that did not fill.
fn start(call: &mut NativeCall<'_>) -> NativeResult {
    let quest = call.self_identity()?;
    let (quests, variables) = call.quests_with_variables();
    answer_success_or_refusal(quests.quest_start(&quest, &variables))
}

/// `Stop()`
fn stop(call: &mut NativeCall<'_>) -> NativeResult {
    let quest = call.self_identity()?;
    let (quests, variables) = call.quests_with_variables();
    acknowledge(quests.quest_stop(&quest, &variables))
}

/// `Reset()`
fn reset(call: &mut NativeCall<'_>) -> NativeResult {
    let quest = call.self_identity()?;
    let (quests, variables) = call.quests_with_variables();
    acknowledge(quests.quest_reset(&quest, &variables))
}

/// `bool IsRunning()`
fn is_running(call: &mut NativeCall<'_>) -> NativeResult {
    flag(call, |quests, quest| quests.quest_is_running(quest))
}

/// `bool IsStarting()`
fn is_starting(call: &mut NativeCall<'_>) -> NativeResult {
    flag(call, |quests, quest| quests.quest_is_starting(quest))
}

/// `bool IsStopping()`
fn is_stopping(call: &mut NativeCall<'_>) -> NativeResult {
    flag(call, |quests, quest| quests.quest_is_stopping(quest))
}

/// `bool IsStopped()`
fn is_stopped(call: &mut NativeCall<'_>) -> NativeResult {
    flag(call, |quests, quest| quests.quest_is_stopped(quest))
}

/// `bool IsActive()`
fn is_active(call: &mut NativeCall<'_>) -> NativeResult {
    flag(call, |quests, quest| quests.quest_is_active(quest))
}

/// `bool IsCompleted()`
fn is_completed(call: &mut NativeCall<'_>) -> NativeResult {
    flag(call, |quests, quest| quests.quest_is_completed(quest))
}

/// `SetActive(bool abActive)`
fn set_active(call: &mut NativeCall<'_>) -> NativeResult {
    let quest = call.self_identity()?;
    let active = call.bool(0)?;
    acknowledge(call.quests.quest_set_active(&quest, active))
}

/// `CompleteQuest()`
fn complete_quest(call: &mut NativeCall<'_>) -> NativeResult {
    let quest = call.self_identity()?;
    let (quests, variables) = call.quests_with_variables();
    acknowledge(quests.quest_complete_quest(&quest, &variables))
}

/// `int GetCurrentStageID()`
fn get_current_stage_id(call: &mut NativeCall<'_>) -> NativeResult {
    let quest = call.self_identity()?;
    answer(call.quests.quest_current_stage_id(&quest), Value::Int)
}

/// `bool IsStageDone(int aiStage)`
fn is_stage_done(call: &mut NativeCall<'_>) -> NativeResult {
    let quest = call.self_identity()?;
    let stage = call.int(0)?;
    answer(call.quests.quest_is_stage_done(&quest, stage), Value::Bool)
}

/// `bool SetCurrentStageID(int aiStageID)`
fn set_current_stage_id(call: &mut NativeCall<'_>) -> NativeResult {
    let quest = call.self_identity()?;
    let stage = call.int(0)?;
    let (quests, variables) = call.quests_with_variables();
    answer_success_or_refusal(quests.quest_set_current_stage_id(&quest, stage, &variables))
}

/// `bool HasObjective(int aiObjective)`
fn has_objective(call: &mut NativeCall<'_>) -> NativeResult {
    objective_flag(call, |quests, quest, objective| {
        quests.quest_has_objective(quest, objective)
    })
}

/// `bool IsObjectiveDisplayed(int aiObjective)`
fn is_objective_displayed(call: &mut NativeCall<'_>) -> NativeResult {
    objective_flag(call, |quests, quest, objective| {
        quests.quest_is_objective_displayed(quest, objective)
    })
}

/// `bool IsObjectiveCompleted(int aiObjective)`
fn is_objective_completed(call: &mut NativeCall<'_>) -> NativeResult {
    objective_flag(call, |quests, quest, objective| {
        quests.quest_is_objective_completed(quest, objective)
    })
}

/// `bool IsObjectiveFailed(int aiObjective)`
fn is_objective_failed(call: &mut NativeCall<'_>) -> NativeResult {
    objective_flag(call, |quests, quest, objective| {
        quests.quest_is_objective_failed(quest, objective)
    })
}

/// `SetObjectiveDisplayed(int aiObjective, bool abDisplayed, bool abForce)`
fn set_objective_displayed(call: &mut NativeCall<'_>) -> NativeResult {
    let quest = call.self_identity()?;
    let (objective, displayed, force) = (call.int(0)?, call.bool(1)?, call.bool(2)?);
    acknowledge(
        call.quests
            .quest_set_objective_displayed(&quest, objective, displayed, force),
    )
}

/// `SetObjectiveCompleted(int aiObjective, bool abCompleted)`
fn set_objective_completed(call: &mut NativeCall<'_>) -> NativeResult {
    let quest = call.self_identity()?;
    let (objective, completed) = (call.int(0)?, call.bool(1)?);
    acknowledge(
        call.quests
            .quest_set_objective_completed(&quest, objective, completed),
    )
}

/// `SetObjectiveFailed(int aiObjective, bool abFailed)`
fn set_objective_failed(call: &mut NativeCall<'_>) -> NativeResult {
    let quest = call.self_identity()?;
    let (objective, failed) = (call.int(0)?, call.bool(1)?);
    acknowledge(
        call.quests
            .quest_set_objective_failed(&quest, objective, failed),
    )
}

/// `CompleteAllObjectives()`
fn complete_all_objectives(call: &mut NativeCall<'_>) -> NativeResult {
    let quest = call.self_identity()?;
    acknowledge(call.quests.quest_complete_all_objectives(&quest))
}

/// `FailAllObjectives()`
fn fail_all_objectives(call: &mut NativeCall<'_>) -> NativeResult {
    let quest = call.self_identity()?;
    acknowledge(call.quests.quest_fail_all_objectives(&quest))
}

/// `Alias GetAlias(int aiAliasID)`
fn get_alias(call: &mut NativeCall<'_>) -> NativeResult {
    let quest = call.self_identity()?;
    let alias_id = call.int(0)?;
    let alias = call.quests.quest_alias(&quest, alias_id);
    answer(alias, |form| call.host_object(Some(form)))
}

/// `bool UpdateCurrentInstanceGlobal(GlobalVariable aUpdateGlobal)`
fn update_current_instance_global(call: &mut NativeCall<'_>) -> NativeResult {
    let quest = call.self_identity()?;
    let global = call.some_object(0).map(|object| call.identity(object))?;
    answer(
        call.quests
            .quest_update_current_instance_global(&quest, &global),
        Value::Bool,
    )
}

/// `ResetSpeechChallenges()`: there is no dialogue system whose challenges could be reset.
#[allow(
    clippy::unnecessary_wraps,
    reason = "every native has the signature of the native table"
)]
fn reset_speech_challenges(_: &mut NativeCall<'_>) -> NativeResult {
    Ok(super::done())
}
