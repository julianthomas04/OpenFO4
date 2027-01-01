//! A debug command on a quest waits for the startup fragments the quest's start queued, so the
//! stage it sets cannot overtake them.

use super::quest_seam::{install, quest, with_stage};
use super::*;
use crate::assets::db::quests::{LogEntry, Quest};
use crate::assets::db::scripts::{QuestAttachment, ScriptFragment};
use crate::game_flow::StartProgress;
use crate::papyrus::StackId;
use crate::papyrus::test_vm::wait;
use crate::rendering::quest_debug::tick_quest_debug_runner;
use crate::rendering::script_link::stage_calls::StageCall;
use crate::rendering::script_link::{Cause, MIN_TRANSLATED_PER_FRAME, QuestScripts, Work};
use crate::rendering::start_progress::start_progress;
use crate::sim::pipboy::PipBoyAction;
use crate::sim::{DebugQuestCommand, DebugQuestRunner, QuestKey, SimCommand};

const ALPHA: &str = "0A0001:Test.esm";
const STARTUP_STAGE: u32 = 0x2;
const FRAME: f32 = 0.1;

fn startup_call() -> StageCall {
    StageCall {
        quest: QuestKey::new(ALPHA),
        startup: true,
    }
}

fn filler(number: usize) -> String {
    format!("0B{number:04X}:Test.esm")
}

fn open_entry() -> LogEntry {
    LogEntry {
        row_id: 1,
        index: 0,
        flags: 0,
        text: None,
        next_quest: None,
        conditions: Vec::new(),
    }
}

/// Alpha has a startup stage (10) and an ordinary one (20), each with one open log entry.
fn alpha() -> Quest {
    let mut record = with_stage(with_stage(quest(ALPHA), 10), 20);
    for stage in [10, 20] {
        record.stages.get_mut(&stage).unwrap().log_entries = vec![open_entry()];
    }
    record.stages.get_mut(&10).unwrap().flags = STARTUP_STAGE;
    record
}

/// Says `who` 1, waits, says `who` 2.
fn announcing(function: &str, who: &str, seconds: f32) -> FunctionBuilder {
    let first = notify(func(function), &format!("{who} 1"));
    notify(wait(first, seconds), &format!("{who} 2"))
}

fn fragment(stage: i64, function: &str) -> ScriptFragment {
    ScriptFragment {
        owner: ALPHA.to_owned(),
        kind: "quest_stage".to_owned(),
        stage: Some(stage),
        stage_index: Some(0),
        fragment_index: Some(0),
        flags: None,
        script: "FragmentScript".to_owned(),
        function: function.to_owned(),
    }
}

/// Alpha's startup fragment waits `early` seconds, the fragment of stage 20 waits `late`; with
/// `fillers` more quests in the catalog.
fn linked(early: f32, late: f32, fillers: usize) -> Linked {
    let fragments = script("FragmentScript")
        .parent("Quest")
        .function(announcing("RunEarly", "early", early))
        .function(announcing("RunLate", "late", late));
    let attachment = QuestAttachment {
        owner: ALPHA.to_owned(),
        kind: "fragment".to_owned(),
        alias_id: None,
        script: "FragmentScript".to_owned(),
        properties: Vec::new(),
    };
    let link = ScriptLink::new(
        base_types().add(fragments).source(),
        Box::new(ScriptedRandom::silent()),
        enables(),
        Duration::from_millis(1),
    )
    .with_quest_scripts(QuestScripts::from_attachments(vec![attachment]))
    .with_stage_fragments(vec![fragment(10, "RunEarly"), fragment(20, "RunLate")]);
    let mut linked = started(link);
    let quests = std::iter::once(alpha())
        .chain((0..fillers).map(|number| quest(&filler(number))))
        .collect();
    install(&mut linked.sim, quests);
    run(&mut linked);
    linked
}

/// Starts Alpha, then sets its stage 20.
fn debug_script() -> String {
    format!("start {ALPHA}; setstage {ALPHA} 20")
}

/// Starts `fillers` filler quests and then Alpha in the simulation, past the runner's hold.
fn start_fillers_then_alpha(link: &mut Linked, fillers: usize) {
    for quest in (0..fillers).map(filler).chain([ALPHA.to_owned()]) {
        link.sim
            .run_quest_debug(&DebugQuestCommand::Start(quest))
            .unwrap();
    }
}

fn said(actions: Vec<EngineAction>) -> Vec<String> {
    actions
        .into_iter()
        .filter_map(|action| match action {
            EngineAction::Message(text) => Some(text),
            _ => None,
        })
        .collect()
}

fn tick_runner(slot: &mut Option<DebugQuestRunner>, link: &mut Linked, world_shown: bool) {
    tick_quest_debug_runner(slot, &mut link.sim, &link.link, FRAME, world_shown);
}

fn frame_with_budget(link: &mut Linked, steps: u64) -> Vec<String> {
    said(link.tick_with_budget(FRAME, &mut InstructionBudget::new(steps)))
}

/// Plays `frames` frames: the runner ticks, then the scripts.
fn play(link: &mut Linked, slot: &mut Option<DebugQuestRunner>, frames: usize) -> Vec<String> {
    let mut heard = Vec::new();
    for _ in 0..frames {
        tick_runner(slot, link, true);
        heard.extend(frame_with_budget(link, 100_000));
    }
    heard
}

const EARLY_THEN_LATE: [&str; 4] = ["early 1", "early 2", "late 1", "late 2"];

#[test]
fn the_stage_a_command_sets_runs_after_the_startup_fragment_ended_whatever_their_waits() {
    for (early, late) in [(0.6, 0.2), (0.2, 0.6), (0.4, 0.4)] {
        let mut link = linked(early, late, 0);
        let mut slot = Some(DebugQuestRunner::new(&debug_script()));

        let heard = play(&mut link, &mut slot, 60);

        assert_eq!(heard, EARLY_THEN_LATE, "waits {early} and {late}");
        assert!(slot.is_none(), "the runner finished");
        assert_eq!(link.stats().unwrap().errors, 0);
    }
}

#[test]
fn events_not_yet_turned_into_work_hold_the_command_too() {
    let fillers = MIN_TRANSLATED_PER_FRAME + 4;
    let mut link = linked(0.6, 0.2, fillers);
    start_fillers_then_alpha(&mut link, fillers);
    let mut heard = frame_with_budget(&mut link, 0);
    assert!(!link.sim.has_queued_quest_script_events(), "all drained");
    let mut slot = Some(DebugQuestRunner::new(&format!("setstage {ALPHA} 20")));

    tick_runner(&mut slot, &mut link, true);

    assert!(
        slot.is_some(),
        "Alpha's startup stage waits behind the fillers in the link; the command must wait too"
    );
    heard.extend(play(&mut link, &mut slot, 60));
    assert!(slot.is_none(), "it ran once they were translated");
    assert_eq!(heard, EARLY_THEN_LATE);
}

#[test]
fn a_command_waits_while_a_startup_fragment_of_its_quest_is_tracked_and_runs_once_it_ended() {
    let mut link = linked(0.1, 0.1, 0);
    let call = startup_call();
    link.link.stage_calls.queued_from(&[Work::Call {
        form: ALPHA.to_owned(),
        script: "FragmentScript".to_owned(),
        function: "RunEarly".to_owned(),
        args: Vec::new(),
        cause: Cause::Script,
        stage_of: Some(call.clone()),
    }]);
    let mut slot = Some(DebugQuestRunner::new(&format!("start {ALPHA}")));

    tick_runner(&mut slot, &mut link, true);
    assert!(slot.is_some(), "the call is queued");

    link.link.stage_calls.spawned(&call, StackId(1));
    tick_runner(&mut slot, &mut link, true);
    assert!(slot.is_some(), "its stack runs");

    link.link.stage_calls.finished(&[StackId(1)]);
    tick_runner(&mut slot, &mut link, true);
    assert!(slot.is_none(), "its stack ended");
}

#[test]
fn a_call_of_a_stage_that_is_not_a_startup_stage_does_not_hold_a_command() {
    for running in [false, true] {
        let mut link = linked(0.1, 0.1, 0);
        let call = StageCall {
            quest: QuestKey::new(ALPHA),
            startup: false,
        };
        link.link.stage_calls.queued_from(&[Work::Call {
            form: ALPHA.to_owned(),
            script: "FragmentScript".to_owned(),
            function: "RunLate".to_owned(),
            args: Vec::new(),
            cause: Cause::Script,
            stage_of: Some(call.clone()),
        }]);
        if running {
            link.link.stage_calls.spawned(&call, StackId(1));
        }
        let mut slot = Some(DebugQuestRunner::new(&format!("start {ALPHA}")));

        tick_runner(&mut slot, &mut link, true);

        assert!(slot.is_none(), "stack running: {running}");
    }
}
#[test]
fn the_fragment_of_an_ordinary_stage_a_command_set_does_not_hold_the_next_command() {
    let mut link = linked(0.1, 5.0, 0);
    let mut slot = Some(DebugQuestRunner::new(&format!(
        "start {ALPHA}; setstage {ALPHA} 20; setactive {ALPHA}"
    )));

    let heard = play(&mut link, &mut slot, 10);

    assert_eq!(
        heard,
        EARLY_THEN_LATE[..3],
        "stage 20's fragment still waits"
    );
    assert!(slot.is_none(), "the runner finished");
}

#[test]
fn a_startup_fragment_call_that_is_queued_and_not_served_holds_its_quest() {
    let mut link = linked(0.1, 0.1, 0);
    link.sim
        .run_quest_debug(&crate::sim::DebugQuestCommand::Start(ALPHA.to_owned()))
        .unwrap();

    frame_with_budget(&mut link, 0);

    assert_eq!(
        link.link
            .startup_hold(&QuestKey::new(ALPHA), &link.sim)
            .as_deref(),
        Some("1 startup fragment calls queued, 0 stacks running")
    );
}

#[test]
fn a_startup_fragment_call_that_starts_no_stack_releases_its_quest() {
    let mut link = linked(0.1, 0.1, 0);
    let call = Work::Call {
        form: ALPHA.to_owned(),
        script: "FragmentScript".to_owned(),
        function: "Missing".to_owned(),
        args: Vec::new(),
        cause: Cause::Script,
        stage_of: Some(startup_call()),
    };
    link.link
        .stage_calls
        .queued_from(std::slice::from_ref(&call));
    link.link.queue.push_back(call);

    frame_with_budget(&mut link, 100_000);

    assert_eq!(
        link.link.startup_hold(&QuestKey::new(ALPHA), &link.sim),
        None
    );
}

#[test]
fn a_held_command_gives_up_on_frame_time_while_the_world_is_hidden() {
    let mut link = linked(0.1, 0.1, 0);
    link.link.stage_calls.queued_from(&[Work::Call {
        form: ALPHA.to_owned(),
        script: "FragmentScript".to_owned(),
        function: "RunEarly".to_owned(),
        args: Vec::new(),
        cause: Cause::Script,
        stage_of: Some(startup_call()),
    }]);
    let mut slot = Some(DebugQuestRunner::new(&format!("start {ALPHA}")));
    let seconds = crate::sim::quests::HOLD_GIVE_UP_SECONDS as f32;

    tick_quest_debug_runner(&mut slot, &mut link.sim, &link.link, 1.0, false);
    assert!(slot.is_some(), "held after 1 s of a hidden world");

    tick_quest_debug_runner(&mut slot, &mut link.sim, &link.link, seconds - 2.0, false);
    assert!(slot.is_some(), "still held shortly before the give-up time");

    tick_quest_debug_runner(&mut slot, &mut link.sim, &link.link, 1.0, false);
    assert!(
        slot.is_none(),
        "given up after {seconds} s of a hidden world"
    );
}

#[test]
fn a_wait_does_not_count_a_frame_while_the_pip_boy_is_open() {
    let mut link = linked(0.1, 0.1, 0);
    link.sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
    assert!(link.sim.pipboy_snapshot().model.open, "the Pip-Boy is open");
    let mut slot = Some(DebugQuestRunner::new(&format!("wait 0.5; start {ALPHA}")));

    for _ in 0..3 {
        tick_quest_debug_runner(&mut slot, &mut link.sim, &link.link, 1.0, true);
    }

    assert!(slot.is_some(), "the open Pip-Boy paused the wait");
}

/// A link in which Alpha's start was translated by the hand-over that precedes a new game.
fn started_alpha_before_a_new_game() -> Linked {
    let mut link = linked(0.1, 0.1, 0);
    link.sim
        .run_quest_debug(&crate::sim::DebugQuestCommand::Start(ALPHA.to_owned()))
        .unwrap();
    link.link.before_new_game(&mut link.sim);
    link
}

#[test]
fn a_startup_fragment_queued_before_a_new_game_holds_its_quest() {
    let link = started_alpha_before_a_new_game();

    assert_eq!(
        link.link
            .startup_hold(&QuestKey::new(ALPHA), &link.sim)
            .as_deref(),
        Some("1 startup fragment calls queued, 0 stacks running")
    );
}

#[test]
fn serving_a_call_queued_before_a_new_game_leaves_the_count_of_a_later_one() {
    let mut link = started_alpha_before_a_new_game();
    link.link
        .queue
        .retain(|work| matches!(work, Work::Call { .. }));
    let later = Work::Call {
        form: ALPHA.to_owned(),
        script: "FragmentScript".to_owned(),
        function: "RunEarly".to_owned(),
        args: Vec::new(),
        cause: Cause::Script,
        stage_of: Some(startup_call()),
    };
    link.link
        .stage_calls
        .queued_from(std::slice::from_ref(&later));
    link.link.queue.push_back(later);

    let first = link.link.queue.pop_front().expect("the earlier call");
    let vm = link.vm.as_mut().expect("a machine");
    link.link.serve(vm, first, &link.sim);

    assert_eq!(
        link.link
            .startup_hold(&QuestKey::new(ALPHA), &link.sim)
            .as_deref(),
        Some("1 startup fragment calls queued, 1 stacks running")
    );
}

mod readiness {
    use super::*;

    fn alpha_key() -> QuestKey {
        QuestKey::new(ALPHA)
    }

    #[test]
    fn nothing_holds_a_quest_nothing_was_queued_for() {
        let link = linked(0.1, 0.1, 0);

        assert_eq!(link.link.startup_hold(&alpha_key(), &link.sim), None);
    }

    #[test]
    fn events_the_quest_system_recorded_hold_it() {
        let mut link = linked(0.1, 0.1, 0);
        link.sim
            .run_quest_debug(&crate::sim::DebugQuestCommand::Start(ALPHA.to_owned()))
            .unwrap();
        assert!(link.sim.has_queued_quest_script_events());

        assert!(link.link.startup_hold(&alpha_key(), &link.sim).is_some());
    }

    #[test]
    fn events_drained_but_not_yet_turned_into_work_hold_it() {
        let fillers = MIN_TRANSLATED_PER_FRAME + 4;
        let mut link = linked(0.1, 0.1, fillers);
        for number in 0..fillers {
            link.sim
                .run_quest_debug(&crate::sim::DebugQuestCommand::Start(filler(number)))
                .unwrap();
        }
        link.sim
            .run_quest_debug(&crate::sim::DebugQuestCommand::Start(ALPHA.to_owned()))
            .unwrap();

        frame_with_budget(&mut link, 0);

        assert!(!link.sim.has_queued_quest_script_events());
        assert!(link.link.startup_hold(&alpha_key(), &link.sim).is_some());
    }

    #[test]
    fn a_tracked_startup_fragment_holds_only_its_quest_and_the_reason_names_it() {
        let mut link = linked(0.1, 0.1, 0);
        link.link.stage_calls.queued_from(&[Work::Call {
            form: ALPHA.to_owned(),
            script: "FragmentScript".to_owned(),
            function: "RunEarly".to_owned(),
            args: Vec::new(),
            cause: Cause::Script,
            stage_of: Some(startup_call()),
        }]);

        let reason = link.link.startup_hold(&alpha_key(), &link.sim);

        assert!(
            reason.is_some_and(|reason| reason.contains("1 startup fragment calls queued")),
            "names what is queued"
        );
        assert_eq!(
            link.link
                .startup_hold(&QuestKey::new("0A0002:Test.esm"), &link.sim),
            None
        );
    }

    #[test]
    fn with_the_scripts_off_nothing_holds() {
        let off = ScriptLink::off(enables().0);

        assert_eq!(off.startup_hold(&alpha_key(), &flat_world()), None);
    }
}

#[test]
fn nothing_is_in_flight_while_no_stage_was_set() {
    let link = linked(0.1, 0.1, 0);

    assert!(!link.link.stage_work_in_flight(&link.sim));
}

#[test]
fn a_fragment_call_of_any_stage_is_work_in_flight_until_its_stack_ended() {
    for startup in [true, false] {
        let mut link = linked(0.1, 0.1, 0);
        let call = StageCall {
            quest: QuestKey::new(ALPHA),
            startup,
        };
        link.link.stage_calls.queued_from(&[Work::Call {
            form: ALPHA.to_owned(),
            script: "FragmentScript".to_owned(),
            function: "RunLate".to_owned(),
            args: Vec::new(),
            cause: Cause::Script,
            stage_of: Some(call.clone()),
        }]);
        assert!(
            link.link.stage_work_in_flight(&link.sim),
            "queued, startup {startup}"
        );

        link.link.stage_calls.spawned(&call, StackId(1));
        assert!(
            link.link.stage_work_in_flight(&link.sim),
            "running, startup {startup}"
        );

        link.link.stage_calls.finished(&[StackId(1)]);
        assert!(
            !link.link.stage_work_in_flight(&link.sim),
            "ended, startup {startup}"
        );
    }
}

#[test]
fn events_not_yet_turned_into_work_are_work_in_flight_in_the_simulation_and_in_the_link() {
    let fillers = MIN_TRANSLATED_PER_FRAME + 4;
    let mut link = linked(0.6, 0.2, fillers);
    start_fillers_then_alpha(&mut link, fillers);

    assert!(
        link.sim.has_queued_quest_script_events(),
        "queued in the simulation"
    );
    assert!(
        link.link.stage_work_in_flight(&link.sim),
        "in the simulation"
    );

    frame_with_budget(&mut link, 0);
    assert!(!link.sim.has_queued_quest_script_events(), "all drained");
    assert!(
        link.link.stage_work_in_flight(&link.sim),
        "waiting in the link"
    );

    play(&mut link, &mut None, 60);
    assert!(!link.link.stage_work_in_flight(&link.sim), "everything ran");
}

mod debug_start {
    use super::*;

    const SEAT: &str = "0A0003:Test.esm";

    fn read(runner: Option<&DebugQuestRunner>, link: &Linked) -> Option<StartProgress> {
        start_progress(true, runner, &link.link, &link.sim)
    }

    fn progress(unrun: bool, in_flight: bool, seated: bool) -> StartProgress {
        StartProgress::new(unrun, in_flight, seated)
    }

    #[test]
    fn a_load_no_debug_start_armed_has_no_progress_whatever_is_pending() {
        let mut link = linked(0.1, 0.1, 0);
        link.sim.apply(SimCommand::SitInFurniture {
            reference: SEAT.to_owned(),
        });
        let runner = DebugQuestRunner::new(&format!("start {ALPHA}"));

        let read = start_progress(false, Some(&runner), &link.link, &link.sim);

        assert_eq!(read, None);
    }

    #[test]
    fn an_armed_start_at_rest_with_no_runner_left_has_nothing_pending() {
        let link = linked(0.1, 0.1, 0);

        assert_eq!(read(None, &link), Some(progress(false, false, false)));
    }

    #[test]
    fn a_leading_command_still_to_run_is_reported_until_it_ran() {
        let mut link = linked(0.1, 0.1, 0);
        let mut slot = Some(DebugQuestRunner::new("start 0A0009:Test.esm; wait 5"));
        assert_eq!(
            read(slot.as_ref(), &link),
            Some(progress(true, false, false))
        );

        tick_runner(&mut slot, &mut link, false);

        assert_eq!(
            read(slot.as_ref(), &link),
            Some(progress(false, false, false))
        );
    }

    #[test]
    fn a_stage_fragment_call_on_its_way_is_reported_as_work_in_flight() {
        let mut link = linked(0.1, 0.1, 0);
        link.link.stage_calls.queued_from(&[Work::Call {
            form: ALPHA.to_owned(),
            script: "FragmentScript".to_owned(),
            function: "RunEarly".to_owned(),
            args: Vec::new(),
            cause: Cause::Script,
            stage_of: Some(startup_call()),
        }]);

        assert_eq!(read(None, &link), Some(progress(false, true, false)));
    }

    #[test]
    fn a_player_in_furniture_is_reported_as_seated() {
        let mut link = linked(0.1, 0.1, 0);

        link.sim.apply(SimCommand::SitInFurniture {
            reference: SEAT.to_owned(),
        });

        assert_eq!(read(None, &link), Some(progress(false, false, true)));
    }
}
