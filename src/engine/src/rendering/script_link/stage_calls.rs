//! The fragment calls the quest system's stage sets queued, and the stacks started for them: which
//! of them are queued or run still. The debug quest runner holds a command on a quest until the
//! calls of the startup stages its start set ended, so a stage it sets can never overtake them.

use std::collections::BTreeMap;

use super::Work;
use crate::papyrus::StackId;
use crate::sim::QuestKey;

/// What a fragment call was queued for: a stage of `quest`, one of its startup stages or not.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct StageCall {
    pub quest: QuestKey,
    pub startup: bool,
}

#[derive(Debug, Default)]
pub(super) struct StageCalls {
    /// The fragment calls waiting in the work queues.
    queued: BTreeMap<StageCall, usize>,
    /// The stacks started for them that did not end yet.
    running: BTreeMap<StackId, StageCall>,
}

impl StageCalls {
    /// Counts the stage fragment calls among freshly queued `work`.
    pub(super) fn queued_from(&mut self, work: &[Work]) {
        for item in work {
            if let Work::Call {
                stage_of: Some(call),
                ..
            } = item
            {
                *self.queued.entry(call.clone()).or_default() += 1;
            }
        }
    }

    /// A queued call started `stack`.
    pub(super) fn spawned(&mut self, call: &StageCall, stack: StackId) {
        self.dequeue(call);
        self.running.insert(stack, call.clone());
    }

    /// A queued call started nothing.
    pub(super) fn dropped(&mut self, call: &StageCall) {
        self.dequeue(call);
    }

    /// The stacks in `ended` ended, whatever way.
    pub(super) fn finished(&mut self, ended: &[StackId]) {
        for stack in ended {
            self.running.remove(stack);
        }
    }

    /// Whether no startup stage fragment of `quest` is queued or running.
    pub(super) fn is_settled(&self, quest: &QuestKey) -> bool {
        self.startup_queued(quest) == 0 && self.startup_running(quest) == 0
    }

    /// Whether no stage fragment call of any quest is queued or running.
    pub(super) fn is_idle(&self) -> bool {
        self.queued.is_empty() && self.running.is_empty()
    }

    /// What still holds `quest` back, for a log line.
    pub(super) fn describe(&self, quest: &QuestKey) -> String {
        format!(
            "{} startup fragment calls queued, {} stacks running",
            self.startup_queued(quest),
            self.startup_running(quest)
        )
    }

    fn startup_queued(&self, quest: &QuestKey) -> usize {
        self.queued
            .iter()
            .filter(|(call, _)| call.startup && &call.quest == quest)
            .map(|(_, count)| count)
            .sum()
    }

    fn startup_running(&self, quest: &QuestKey) -> usize {
        self.running
            .values()
            .filter(|call| call.startup && &call.quest == quest)
            .count()
    }

    fn dequeue(&mut self, call: &StageCall) {
        if let Some(count) = self.queued.get_mut(call) {
            *count -= 1;
            if *count == 0 {
                self.queued.remove(call);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rendering::script_link::Cause;

    const ALPHA: &str = "0A0001:Test.esm";
    const BETA: &str = "0A0002:Test.esm";

    fn stage(quest: &str, startup: bool) -> StageCall {
        StageCall {
            quest: QuestKey::new(quest),
            startup,
        }
    }

    fn call(stage_of: Option<StageCall>) -> Work {
        Work::Call {
            form: ALPHA.to_owned(),
            script: "Fragments".to_owned(),
            function: "Fragment".to_owned(),
            args: Vec::new(),
            cause: Cause::Script,
            stage_of,
        }
    }

    fn alpha() -> QuestKey {
        QuestKey::new(ALPHA)
    }

    #[test]
    fn a_quest_nothing_was_tracked_for_is_settled() {
        assert!(StageCalls::default().is_settled(&alpha()));
    }

    #[test]
    fn nothing_tracked_is_idle() {
        assert!(StageCalls::default().is_idle());
    }

    #[test]
    fn a_call_of_any_stage_of_any_quest_keeps_the_tracker_busy_until_its_stack_ended() {
        for tracked_call in [stage(ALPHA, true), stage(ALPHA, false), stage(BETA, false)] {
            let mut tracked = StageCalls::default();
            tracked.queued_from(&[call(Some(tracked_call.clone()))]);
            assert!(!tracked.is_idle(), "queued: {tracked_call:?}");

            tracked.spawned(&tracked_call, StackId(7));
            assert!(!tracked.is_idle(), "running: {tracked_call:?}");

            tracked.finished(&[StackId(7)]);
            assert!(tracked.is_idle(), "ended: {tracked_call:?}");
        }
    }

    #[test]
    fn a_call_that_started_no_stack_leaves_the_tracker_idle() {
        let mut tracked = StageCalls::default();
        tracked.queued_from(&[call(Some(stage(ALPHA, false)))]);

        tracked.dropped(&stage(ALPHA, false));

        assert!(tracked.is_idle());
    }

    #[test]
    fn a_queued_startup_call_holds_its_quest_until_its_stack_ended() {
        let mut tracked = StageCalls::default();
        tracked.queued_from(&[call(Some(stage(ALPHA, true)))]);
        assert!(!tracked.is_settled(&alpha()), "queued");

        tracked.spawned(&stage(ALPHA, true), StackId(7));
        assert!(!tracked.is_settled(&alpha()), "running");

        tracked.finished(&[StackId(7)]);
        assert!(tracked.is_settled(&alpha()), "ended");
    }

    #[test]
    fn a_call_of_a_stage_that_is_not_a_startup_stage_holds_nothing() {
        let mut tracked = StageCalls::default();

        tracked.queued_from(&[call(Some(stage(ALPHA, false)))]);
        assert!(tracked.is_settled(&alpha()), "queued");

        tracked.spawned(&stage(ALPHA, false), StackId(4));
        assert!(tracked.is_settled(&alpha()), "running");
    }

    #[test]
    fn the_fragments_of_one_quest_do_not_hold_another() {
        let mut tracked = StageCalls::default();
        tracked.queued_from(&[call(Some(stage(BETA, true)))]);
        assert!(tracked.is_settled(&alpha()), "queued");
        tracked.spawned(&stage(BETA, true), StackId(3));

        assert!(tracked.is_settled(&alpha()));
        assert!(!tracked.is_settled(&QuestKey::new(BETA)));
    }

    #[test]
    fn a_call_that_started_no_stack_no_longer_holds_its_quest() {
        let mut tracked = StageCalls::default();
        tracked.queued_from(&[call(Some(stage(ALPHA, true)))]);

        tracked.dropped(&stage(ALPHA, true));

        assert!(tracked.is_settled(&alpha()));
    }

    #[test]
    fn every_stack_of_the_quest_must_end_and_a_stack_of_another_quest_ending_changes_nothing() {
        let mut tracked = StageCalls::default();
        let startup = stage(ALPHA, true);
        tracked.queued_from(&[call(Some(startup.clone())), call(Some(startup.clone()))]);
        tracked.spawned(&startup, StackId(1));
        tracked.spawned(&startup, StackId(2));

        tracked.finished(&[StackId(1), StackId(9)]);
        assert!(!tracked.is_settled(&alpha()), "one stack runs still");

        tracked.finished(&[StackId(2)]);
        assert!(tracked.is_settled(&alpha()));
    }

    #[test]
    fn a_second_queued_call_keeps_the_quest_held_after_the_first_ran_to_its_end() {
        let mut tracked = StageCalls::default();
        let startup = stage(ALPHA, true);
        tracked.queued_from(&[call(Some(startup.clone())), call(Some(startup.clone()))]);
        tracked.spawned(&startup, StackId(1));
        tracked.finished(&[StackId(1)]);

        assert!(!tracked.is_settled(&alpha()));
    }

    #[test]
    fn it_says_what_is_left_of_the_startup_calls_only() {
        let mut tracked = StageCalls::default();
        let startup = stage(ALPHA, true);
        tracked.queued_from(&[
            call(Some(startup.clone())),
            call(Some(startup.clone())),
            call(Some(startup.clone())),
            call(Some(stage(ALPHA, false))),
        ]);
        tracked.spawned(&startup, StackId(1));
        tracked.spawned(&stage(ALPHA, false), StackId(2));

        assert_eq!(
            tracked.describe(&alpha()),
            "2 startup fragment calls queued, 1 stacks running"
        );
    }
}
