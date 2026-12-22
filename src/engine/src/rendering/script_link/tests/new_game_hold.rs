//! Before the new game has begun, what the engine raises for scripts is held and delivered after
//! the begin; the game start's own stacks run on a clock of their own.

use super::quest_seam::{quest, with_stage};
use super::*;
use crate::assets::db::quests::Quest;
use crate::assets::db::scripts::QuestAttachment;
use crate::papyrus::test_pex::float;
use crate::papyrus::test_vm::wait;
use crate::rendering::new_game::begin_when_ready;
use crate::rendering::script_link::QuestScripts;

const START_GAME_QUEST: &str = "0A0001:Test.esm";
const START_GAME_ENABLED: u32 = 0x1;
const START_GAME_STAGE: u16 = 50;

fn start_game_quest() -> Quest {
    let mut start_game = with_stage(quest(START_GAME_QUEST), START_GAME_STAGE);
    start_game.flags = START_GAME_ENABLED;
    start_game
}

fn quest_attachment(owner: &str, kind: &str, script: &str) -> QuestAttachment {
    QuestAttachment {
        owner: owner.to_owned(),
        kind: kind.to_owned(),
        alias_id: None,
        script: script.to_owned(),
        properties: Vec::new(),
    }
}

/// A closed link of these scripts, its quest system knowing the start-game quest and `quests`.
fn closed_link(scripts: Scripts, attachments: Vec<QuestAttachment>, quests: Vec<Quest>) -> Linked {
    let link = ScriptLink::new(
        scripts.source(),
        Box::new(ScriptedRandom::silent()),
        enables(),
        Duration::from_millis(1),
    )
    .with_quest_scripts(QuestScripts::from_attachments(attachments));
    let mut linked = closed(link);
    let mut installed = vec![start_game_quest()];
    installed.extend(quests);
    super::quest_seam::install(&mut linked.sim, installed);
    linked.sim.set_quest_script_events(true);
    linked
}

fn begin(link: &mut Linked) {
    let mut pending = true;
    begin_when_ready(
        &mut pending,
        &mut link.link,
        link.vm.as_ref(),
        &mut link.sim,
    );
    assert!(!pending, "the new game did not begin");
}

/// Ticks of `dt` until `done` holds, at most `limit` of them; whether it held.
fn tick_until(link: &mut Linked, dt: f32, limit: u32, done: impl Fn(&Linked) -> bool) -> bool {
    for _ in 0..limit {
        if done(link) {
            return true;
        }
        link.tick_with_budget(dt, &mut InstructionBudget::new(100_000));
    }
    done(link)
}

/// The HUD lines of `count` ticks of `dt`.
fn messages_of_ticks(link: &mut Linked, dt: f32, count: u32) -> Vec<EngineAction> {
    (0..count)
        .flat_map(|_| link.tick_with_budget(dt, &mut InstructionBudget::new(100_000)))
        .filter(|action| matches!(action, EngineAction::Message(_)))
        .collect()
}

/// Begins the new game once the quests are ready, then ticks without time until the scripts
/// are released and once more; the HUD lines of those ticks, from the begin on.
fn begin_and_release(link: &mut Linked) -> Vec<EngineAction> {
    assert!(
        tick_until(link, 0.0, 10, |link| link.quests_ready()),
        "the quests never got ready"
    );
    begin(link);
    let mut lines = Vec::new();
    for _ in 0..10 {
        let released = link.is_released();
        lines.extend(messages_of_ticks(link, 0.0, 1));
        if released {
            return lines;
        }
    }
    panic!("the scripts were never released");
}

mod clock {
    //! Until the scripts are released the clock runs for the game start's stacks only, and no
    //! timer runs at all.

    use super::*;

    const REFERENCE: &str = "R";
    const TICK: f32 = 0.25;

    fn start_timer(f: FunctionBuilder, seconds: f32) -> FunctionBuilder {
        f.method(
            "StartTimer",
            id("self"),
            "::nonevar",
            vec![float(seconds), int(1)],
        )
    }

    fn on_timer(text: &str) -> FunctionBuilder {
        notify(func("OnTimer").param("aiTimerID", "Int"), text)
    }

    fn timed<'a>(name: &'a str, parent: &str, seconds: f32) -> (&'a str, ObjectBuilder) {
        let builder = script(name)
            .parent(parent)
            .function(start_timer(func("OnInit"), seconds))
            .function(on_timer(name));
        (name, builder)
    }

    fn waiting<'a>(name: &'a str, parent: &str, seconds: f32) -> (&'a str, ObjectBuilder) {
        let builder = script(name)
            .parent(parent)
            .function(notify(wait(func("OnInit"), seconds), name));
        (name, builder)
    }

    /// A start-game quest whose script is `quest_script`, and the reference `R` of a drawn cell
    /// whose script is `reference_script`.
    fn quest_and_reference(
        (quest_name, quest_script): (&str, ObjectBuilder),
        (reference_name, reference_script): (&str, ObjectBuilder),
    ) -> Linked {
        let mut link = closed_link(
            base_types().add(quest_script).add(reference_script),
            vec![quest_attachment(START_GAME_QUEST, "quest", quest_name)],
            Vec::new(),
        );
        load(&mut link, &cell(&[REFERENCE], &[(REFERENCE, reference_name)]));
        link
    }

    #[test]
    fn a_zero_interval_timer_is_held_until_the_release_wherever_it_was_started() {
        let mut link = quest_and_reference(
            timed("QuestTimer", "Quest", 0.0),
            timed("ReferenceTimer", "ObjectReference", 0.0),
        );

        let held = messages_of_ticks(&mut link, TICK, 8);
        let released = begin_and_release(&mut link);

        assert_eq!(held, []);
        assert_eq!(
            released,
            [message("QuestTimer"), message("ReferenceTimer")]
        );
    }

    #[test]
    fn a_timer_counts_from_the_release_not_from_its_start() {
        let mut link = quest_and_reference(
            timed("QuestTimer", "Quest", 2.0),
            timed("ReferenceTimer", "ObjectReference", 2.0),
        );

        let held = messages_of_ticks(&mut link, TICK, 40);
        let released = begin_and_release(&mut link);
        let before_two = messages_of_ticks(&mut link, TICK, 7);
        let at_two = messages_of_ticks(&mut link, TICK, 1);

        assert_eq!(held, []);
        assert_eq!(released, []);
        assert_eq!(before_two, []);
        assert_eq!(at_two, [message("QuestTimer"), message("ReferenceTimer")]);
    }

    #[test]
    fn a_zero_wait_of_the_game_start_wakes_and_one_of_a_reference_waits_for_the_release() {
        let mut link = quest_and_reference(
            waiting("QuestWait", "Quest", 0.0),
            waiting("ReferenceWait", "ObjectReference", 0.0),
        );

        let held = messages_of_ticks(&mut link, 0.0, 4);
        let ready = link.quests_ready();
        let released = begin_and_release(&mut link);

        assert_eq!(held, [message("QuestWait")]);
        assert!(ready, "the pass waits for the zero wait of the game start");
        assert_eq!(released, [message("ReferenceWait")]);
    }

    #[test]
    fn a_wait_inside_the_attach_pass_ends_by_its_own_clock_while_the_rest_stands_still() {
        const COUNT: i32 = 3;
        let counting = script("Counting")
            .parent("Quest")
            .variable("count", "Int", int(0))
            .function(wait(func("OnInit"), 2.0).op(Opcode::Assign, [id("count"), int(COUNT)]));
        let mut link = quest_and_reference(("Counting", counting), waiting("ReferenceWait", "ObjectReference", 2.0));

        let mut ticks = 0;
        while !link.quests_ready() && ticks < 40 {
            link.tick_with_budget(TICK, &mut InstructionBudget::new(100_000));
            ticks += 1;
        }
        let count = link
            .vm
            .as_ref()
            .unwrap()
            .read_variable(START_GAME_QUEST, None, "count");
        let reference_before = messages_of_ticks(&mut link, TICK, 8);
        let released = begin_and_release(&mut link);
        let reference_after = messages_of_ticks(&mut link, TICK, 8);

        assert_eq!(ticks, 9, "the pass ends in the tick after 2 s of its own clock");
        assert!(!link.quest_pass.gave_up());
        assert_eq!(count, Some(COUNT as f32));
        assert_eq!(reference_before, []);
        assert_eq!(released, []);
        assert_eq!(reference_after, [message("ReferenceWait")]);
    }

    /// The quest's `OnInit` sends a custom event to a reference script and polls for the effect
    /// of a function that handler starts without waiting.
    #[test]
    fn a_stack_a_start_set_stack_spawns_is_in_the_set_transitively() {
        const EVENT: &str = "StartQuest_Ping";
        let quest_script = script("StartQuest")
            .parent("Quest")
            .variable("done", "Bool", boolean(false))
            .function(
                wait(func("OnInit"), TICK)
                    .local("args", "Var[]")
                    .op(Opcode::ArrayCreate, [id("args"), int(0)])
                    .method(
                        "SendCustomEvent",
                        id("self"),
                        "::nonevar",
                        vec![string(EVENT), id("args")],
                    )
                    .global_call("Utility", "Wait", "::nonevar", vec![float(TICK)])
                    .op(Opcode::JmpF, [id("done"), int(-1)]),
            )
            .function(func("Finish").op(Opcode::Assign, [id("done"), boolean(true)]));
        let variable = "::TheQuest_var";
        let helper = script("Helper")
            .parent("ObjectReference")
            .variable(variable, "StartQuest", none())
            .auto_property("TheQuest", "StartQuest", variable)
            .function(func("OnInit").method(
                "RegisterForCustomEvent",
                id("self"),
                "::nonevar",
                vec![id(variable), string(EVENT)],
            ))
            .function(
                func(&format!("::remote_{EVENT}"))
                    .param("akSender", "StartQuest")
                    .param("akArgs", "Var[]")
                    .method(
                        "CallFunctionNoWait",
                        id("self"),
                        "::nonevar",
                        vec![string("Second"), none()],
                    ),
            )
            .function(wait(func("Second"), 1.0).method("Finish", id(variable), "::nonevar", vec![]));
        let mut link = closed_link(
            base_types().add(quest_script).add(helper),
            vec![quest_attachment(START_GAME_QUEST, "quest", "StartQuest")],
            Vec::new(),
        );
        let helper_cell = Arc::new(CellScripts {
            placements: vec![placement(REFERENCE, true)],
            scripts: HashMap::from([(
                REFERENCE.to_owned(),
                vec![AttachedScript {
                    name: "Helper".to_owned(),
                    properties: vec![object_property("TheQuest", START_GAME_QUEST, None)],
                }],
            )]),
            ..CellScripts::default()
        });
        load(&mut link, &helper_cell);

        let ready = tick_until(&mut link, TICK, 40, |link| link.quests_ready());

        assert!(ready, "the pass never ended");
        assert!(!link.quest_pass.gave_up());
        assert_eq!(link.stats().unwrap().errors, 0);
    }
}

mod gate {
    use super::*;
    use crate::rendering::script_link::new_game_gate::GateError;

    /// The start-game quest with a script that does nothing, not attached yet.
    fn start_game_link() -> Linked {
        closed_link(
            base_types().add(script("StartScript").parent("Quest")),
            vec![quest_attachment(START_GAME_QUEST, "quest", "StartScript")],
            Vec::new(),
        )
    }

    #[test]
    fn the_scripts_are_released_once_the_begins_events_are_translated_and_stay_released() {
        let mut link = start_game_link();
        assert!(!link.is_released(), "released at construction");
        run(&mut link);
        assert!(link.quests_ready());
        assert!(!link.is_released(), "released before the begin");

        begin(&mut link);
        let at_the_begin = link.is_released();
        run(&mut link);
        let later: Vec<bool> = (0..5)
            .map(|_| {
                run(&mut link);
                link.is_released()
            })
            .collect();

        assert!(
            !at_the_begin,
            "released before the begin's events were translated"
        );
        assert_eq!(later, [true; 5]);
    }

    #[test]
    fn scripts_off_are_released_from_construction() {
        let mut off = ScriptLink::off(EnableOverlay::default());

        assert!(off.is_released());
        assert_eq!(off.new_game_began(), Ok(()));
        assert!(off.is_released());
    }

    #[test]
    fn a_begin_before_the_quests_are_ready_or_a_second_begin_is_an_error() {
        let mut link = start_game_link();

        let too_early = link.new_game_began();
        run(&mut link);
        let first = link.new_game_began();
        let second = link.new_game_began();

        assert_eq!(too_early, Err(GateError::BeganBeforeReady));
        assert_eq!(first, Ok(()));
        assert_eq!(second, Err(GateError::BeganTwice));
    }
}
