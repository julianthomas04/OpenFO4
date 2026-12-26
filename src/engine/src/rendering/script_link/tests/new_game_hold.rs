//! Before the new game has begun, what the engine raises for scripts is held and delivered after
//! the begin; the game start's own stacks run on a clock of their own.

use super::quest_seam::{quest, with_alias, with_stage};
use super::*;
use crate::assets::db::quests::{LogEntry, Quest};
use crate::assets::db::scripts::{QuestAttachment, ScriptFragment};
use crate::papyrus::test_pex::float;
use crate::papyrus::test_vm::wait;
use crate::rendering::new_game::begin_when_ready;
use crate::rendering::script_link::QuestScripts;
use crate::rendering::trigger_volumes::{PlayerCapsule, TriggerVolume, VolumeSource};
use crate::sim::PlayerCapsuleSpec;
use glam::Vec3;
use rapier3d::prelude::{Pose, SharedShape};

const START_GAME_QUEST: &str = "0A0001:Test.esm";
const START_GAME_ENABLED: u32 = 0x1;
const START_GAME_STAGE: u16 = 50;

fn start_game_quest() -> Quest {
    let mut start_game = with_stage(quest(START_GAME_QUEST), START_GAME_STAGE);
    start_game.flags = START_GAME_ENABLED;
    start_game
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
    let mut installed = vec![start_game_quest()];
    installed.extend(quests);
    closed_link_of(scripts, attachments, installed)
}

/// A closed link of these scripts, its quest system knowing `installed` only.
fn closed_link_of(
    scripts: Scripts,
    attachments: Vec<QuestAttachment>,
    installed: Vec<Quest>,
) -> Linked {
    closed_link_with_fragments(scripts, attachments, installed, Vec::new())
}

/// A closed link as `closed_link_of` makes it, whose quest stages run these fragments.
fn closed_link_with_fragments(
    scripts: Scripts,
    attachments: Vec<QuestAttachment>,
    installed: Vec<Quest>,
    fragments: Vec<ScriptFragment>,
) -> Linked {
    let link = ScriptLink::new(
        scripts.source(),
        Box::new(ScriptedRandom::silent()),
        enables(),
        Duration::from_millis(1),
    )
    .with_quest_scripts(QuestScripts::from_attachments(attachments))
    .with_stage_fragments(fragments);
    let mut linked = closed(link);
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

const FAR: Vec3 = Vec3::new(1000.0, 0.0, 0.0);

fn volume(key: &str, center: Vec3) -> TriggerVolume {
    TriggerVolume::new(
        key.to_owned(),
        VolumeSource::Primitive,
        Pose::from_translation(center),
        SharedShape::cuboid(10.0, 10.0, 10.0),
    )
}

fn player_at(center: Vec3) -> PlayerCapsule {
    PlayerCapsule::new(&PlayerCapsuleSpec {
        center,
        half_cylinder: 3.8,
        radius: 2.5,
    })
}

/// A cell of trigger references, each with a volume at its center and one script.
fn trigger_cell(triggers: &[(&str, Vec3, AttachedScript)]) -> Arc<CellScripts> {
    Arc::new(CellScripts {
        placements: triggers
            .iter()
            .map(|(key, _, _)| placement(key, true))
            .collect(),
        scripts: triggers
            .iter()
            .map(|(key, _, script)| ((*key).to_owned(), vec![script.clone()]))
            .collect(),
        triggers: triggers
            .iter()
            .map(|(key, center, _)| volume(key, *center))
            .collect(),
        ..CellScripts::default()
    })
}

/// Says `<name> enter` and `<name> leave` as the player crosses its volume.
fn crossing_script(name: &str, parent: &str) -> ObjectBuilder {
    let crossing = |event: &str, text: String| {
        notify(func(event).param("akActionRef", "ObjectReference"), &text)
    };
    script(name)
        .parent(parent)
        .function(crossing("OnTriggerEnter", format!("{name} enter")))
        .function(crossing("OnTriggerLeave", format!("{name} leave")))
}

fn instructions_executed(link: &Linked) -> u64 {
    link.vm
        .as_ref()
        .expect("the link has a machine")
        .instructions_executed()
}

fn texts_of(actions: &[EngineAction]) -> Vec<String> {
    actions
        .iter()
        .filter_map(|action| match action {
            EngineAction::Message(text) => Some(text.clone()),
            _ => None,
        })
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

    pub(super) fn timed<'a>(name: &'a str, parent: &str, seconds: f32) -> (&'a str, ObjectBuilder) {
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
    pub(super) fn quest_and_reference(
        (quest_name, quest_script): (&str, ObjectBuilder),
        (reference_name, reference_script): (&str, ObjectBuilder),
    ) -> Linked {
        let mut link = closed_link(
            base_types().add(quest_script).add(reference_script),
            vec![quest_attachment(START_GAME_QUEST, "quest", quest_name)],
            Vec::new(),
        );
        load(
            &mut link,
            &cell(&[REFERENCE], &[(REFERENCE, reference_name)]),
        );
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
        assert_eq!(released, [message("QuestTimer"), message("ReferenceTimer")]);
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
        let mut link = quest_and_reference(
            ("Counting", counting),
            waiting("ReferenceWait", "ObjectReference", 2.0),
        );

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

        assert_eq!(
            ticks, 9,
            "the pass ends in the tick after 2 s of its own clock"
        );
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
            .function(wait(func("Second"), 1.0).method(
                "Finish",
                id(variable),
                "::nonevar",
                vec![],
            ));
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
    use crate::sim::QuestKey;
    use crate::sim::quests::ScriptContext;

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
        assert!(!off.new_game_began());
        assert!(off.is_released());
    }

    #[test]
    fn a_second_begin_does_not_begin_again() {
        let mut link = start_game_link();
        run(&mut link);

        let first = link.new_game_began();
        let second = link.new_game_began();

        assert!(first);
        assert!(!second);
    }

    #[test]
    fn the_scripts_hold_what_the_engine_raised_until_they_are_released() {
        let mut link = start_game_link();

        let at_construction = link.holds_what_the_engine_raised();
        begin_and_release(&mut link);
        let after_the_release = link.holds_what_the_engine_raised();

        assert!(at_construction, "not held at construction");
        assert!(!after_the_release, "still held after the release");
    }

    #[test]
    fn a_quest_event_recorded_before_the_begin_reaches_its_script_with_the_begin() {
        let stage_listener = script("StageListener").parent("Quest").function(notify(
            func("OnStageSet")
                .param("auiStageID", "Int")
                .param("auiItemID", "Int"),
            "stage set",
        ));
        let mut link = closed_link(
            base_types().add(stage_listener),
            vec![quest_attachment(START_GAME_QUEST, "quest", "StageListener")],
            Vec::new(),
        );
        assert!(
            tick_until(&mut link, 0.0, 10, |link| link.quests_ready()),
            "the quests never got ready"
        );
        link.sim
            .quest_set_current_stage_id(
                &QuestKey::new(START_GAME_QUEST),
                i32::from(START_GAME_STAGE),
                &ScriptContext::without_scripts(),
            )
            .expect("the start-game quest takes the stage before the begin");

        let served = begin_and_release(&mut link);

        assert_eq!(texts_of(&served), ["stage set"]);
    }
}

mod trigger {
    //! A trigger crossed before the release is held and served after the begin's own work.

    use super::*;
    use crate::assets::db::quests::{AliasFill, AliasKind, QuestCatalog};
    use crate::assets::db::scenes::{Scene, SceneCatalog, ScenePhase};
    use crate::sim::{QuestKey, RefTypes};

    const TRIGGERED_QUEST: &str = "0A0002:Test.esm";
    const SCENE: &str = "0A0003:Test.esm";
    const TRIGGERED_STAGE: u16 = 0;
    const FRAGMENT_WAIT: f32 = 3.0;
    const TICK: f32 = 0.25;
    fn with_property(builder: ObjectBuilder, name: &str, ty: &str) -> ObjectBuilder {
        let variable = format!("::{name}_var");
        builder
            .variable(&variable, ty, none())
            .auto_property(name, ty, &variable)
    }

    fn scene_type() -> ObjectBuilder {
        script("Scene")
            .parent("Form")
            .function(func("Start").native())
    }

    /// The triggered quest's stage fragment: waits, then starts the start-game quest's scene.
    fn stage_fragment_script() -> ObjectBuilder {
        let fragment = wait(func("Fragment_Stage_0000"), FRAGMENT_WAIT).method(
            "Start",
            id("::TheScene_var"),
            "::nonevar",
            vec![],
        );
        with_property(script("StageFragment").parent("Quest"), "TheScene", "Scene")
            .function(fragment)
    }

    /// Sets the triggered quest's stage when the player enters its volume.
    fn stage_trigger_script() -> ObjectBuilder {
        let enter = func("OnTriggerEnter")
            .param("akActionRef", "ObjectReference")
            .method(
                "SetCurrentStageID",
                id("::TheQuest_var"),
                "::nonevar",
                vec![int(i32::from(TRIGGERED_STAGE))],
            );
        with_property(
            script("StageTrigger").parent("ObjectReference"),
            "TheQuest",
            "Quest",
        )
        .function(enter)
    }

    /// The start-game quest, whose scene sets its stage at the end, and the triggered quest.
    fn install_with_scene(sim: &mut SimWorld) {
        let mut triggered = with_stage(quest(TRIGGERED_QUEST), TRIGGERED_STAGE);
        triggered
            .stages
            .get_mut(&TRIGGERED_STAGE)
            .unwrap()
            .log_entries
            .push(open_entry());
        let scene = Scene {
            form_key: SCENE.to_owned(),
            editor_id: None,
            quest: Some(START_GAME_QUEST.to_owned()),
            flags: 0,
            stage_on_begin: None,
            stage_on_end: Some(START_GAME_STAGE),
            conditions: Vec::new(),
            phases: vec![ScenePhase::default()],
            actions: Vec::new(),
        };
        let catalog = QuestCatalog {
            quests: [start_game_quest(), triggered]
                .into_iter()
                .map(|quest| (quest.form_key.clone(), quest))
                .collect(),
            scenes: SceneCatalog {
                scenes: HashMap::from([(SCENE.to_owned(), scene)]),
                ..SceneCatalog::default()
            },
            ..QuestCatalog::default()
        };
        sim.install_quests(Arc::new(catalog), RefTypes::default());
    }

    fn triggered_scene_link() -> Linked {
        let scripts = base_types()
            .add(scene_type())
            .add(stage_fragment_script())
            .add(stage_trigger_script());
        let link = ScriptLink::new(
            scripts.source(),
            Box::new(ScriptedRandom::silent()),
            enables(),
            Duration::from_millis(1),
        )
        .with_quest_scripts(QuestScripts::from_attachments(vec![QuestAttachment {
            properties: vec![object_property("TheScene", SCENE, None)],
            ..quest_attachment(TRIGGERED_QUEST, "fragment", "StageFragment")
        }]))
        .with_stage_fragments(vec![ScriptFragment {
            owner: TRIGGERED_QUEST.to_owned(),
            kind: "quest_stage".to_owned(),
            stage: Some(i64::from(TRIGGERED_STAGE)),
            stage_index: Some(0),
            fragment_index: Some(0),
            flags: None,
            script: "StageFragment".to_owned(),
            function: "Fragment_Stage_0000".to_owned(),
        }]);
        let mut linked = closed(link);
        install_with_scene(&mut linked.sim);
        linked.sim.set_quest_script_events(true);
        linked
    }

    fn stage_done(sim: &SimWorld, quest: &str, stage: u16) -> bool {
        sim.quest_is_stage_done(&QuestKey::new(quest), i32::from(stage)) == Ok(true)
    }

    #[test]
    fn a_trigger_served_before_the_new_game_cannot_start_a_scene_of_a_start_game_quest_too_early() {
        let mut link = triggered_scene_link();
        let stage_trigger = AttachedScript {
            name: "StageTrigger".to_owned(),
            properties: vec![object_property("TheQuest", TRIGGERED_QUEST, None)],
        };
        load(
            &mut link,
            &trigger_cell(&[("T", Vec3::ZERO, stage_trigger)]),
        );
        link.tick_with_budget(0.0, &mut AttachesOnly);
        assert!(
            !link.quests_ready(),
            "the event must come before the quests are ready"
        );
        link.detect_triggers(&player_at(Vec3::ZERO));

        assert!(
            tick_until(&mut link, TICK, 200, |link| link.quests_ready()),
            "the quests never got ready"
        );
        begin(&mut link);
        let scene_ran = tick_until(&mut link, TICK, 200, |link| {
            stage_done(&link.sim, START_GAME_QUEST, START_GAME_STAGE)
        });

        assert!(
            scene_ran,
            "the scene of the start-game quest never ran to its end stage"
        );
    }

    #[test]
    fn held_crossings_are_served_after_the_begin_in_the_order_they_were_raised() {
        let mut link = closed_link(
            base_types()
                .add(crossing_script("A", "ObjectReference"))
                .add(crossing_script("B", "ObjectReference")),
            Vec::new(),
            Vec::new(),
        );
        let b_center = Vec3::new(100.0, 0.0, 0.0);
        load(
            &mut link,
            &trigger_cell(&[
                ("A", Vec3::ZERO, attached("A")),
                ("B", b_center, attached("B")),
            ]),
        );
        let mut held = Vec::new();
        for at in [Vec3::ZERO, FAR, b_center, FAR, Vec3::ZERO] {
            link.detect_triggers(&player_at(at));
            held.extend(messages_of_ticks(&mut link, TICK, 2));
        }

        let released = begin_and_release(&mut link);
        let served = [released, messages_of_ticks(&mut link, 0.0, 2)].concat();

        assert_eq!(held, []);
        assert_eq!(
            texts_of(&served),
            ["A enter", "A leave", "B enter", "B leave", "A enter"]
        );
    }

    /// Enough aliases that the begin's events take more than one frame to translate.
    const ALIASES: u32 = 20;
    const WATCHED: &str = "R0";

    fn start_game_quest_with_aliases() -> Quest {
        (0..ALIASES).fold(start_game_quest(), |quest, alias| {
            let mut quest = with_alias(quest, alias, AliasKind::Reference);
            quest.aliases.get_mut(&alias).unwrap().fill = AliasFill::Forced {
                reference: format!("R{alias}"),
            };
            quest
        })
    }

    fn timer_script() -> ObjectBuilder {
        script("StartTimerQuest")
            .parent("Quest")
            .function(func("OnInit").method(
                "StartTimer",
                id("self"),
                "::nonevar",
                vec![float(0.0), int(1)],
            ))
            .function(notify(func("OnTimer").param("aiTimerID", "Int"), "timer"))
    }

    #[test]
    fn an_alias_the_new_game_filled_hears_the_events_held_for_its_reference_and_late_world_events_queue_behind()
     {
        let alias_listener = QuestAttachment {
            alias_id: Some(0),
            ..quest_attachment(START_GAME_QUEST, "alias", "Listener")
        };
        let mut link = closed_link_of(
            base_types()
                .add(timer_script())
                .add(crossing_script("Listener", "ReferenceAlias"))
                .add(crossing_script("Volume", "ObjectReference")),
            vec![
                quest_attachment(START_GAME_QUEST, "quest", "StartTimerQuest"),
                alias_listener,
            ],
            vec![start_game_quest_with_aliases()],
        );
        load(
            &mut link,
            &trigger_cell(&[(WATCHED, Vec3::ZERO, attached("Volume"))]),
        );
        assert!(
            tick_until(&mut link, TICK, 40, |link| link.quests_ready()),
            "the quests never got ready"
        );
        link.detect_triggers(&player_at(Vec3::ZERO));

        begin(&mut link);
        let mut between = Vec::new();
        for _ in 0..2 {
            between.extend(link.tick_with_budget(TICK, &mut StepLimit { steps: 2 }));
        }
        let spans_frames = !link.is_released();
        link.detect_triggers(&player_at(FAR));
        between.extend(link.tick_with_budget(TICK, &mut StepLimit { steps: 2 }));
        let mut after = Vec::new();
        for _ in 0..20 {
            after.extend(link.tick_with_budget(TICK, &mut InstructionBudget::new(100_000)));
        }
        let after = texts_of(&after);
        let heard_by = |name: &str| -> Vec<String> {
            after
                .iter()
                .filter(|text| text.starts_with(name))
                .cloned()
                .collect()
        };

        assert!(
            spans_frames,
            "the begin's events were translated in one frame"
        );
        assert!(link.is_released());
        assert_eq!(texts_of(&between), Vec::<String>::new());
        assert_eq!(heard_by("Listener"), ["Listener enter", "Listener leave"]);
        assert_eq!(heard_by("Volume"), ["Volume enter", "Volume leave"]);
        assert_eq!(heard_by("timer"), ["timer"]);
    }
}

mod cell_events {
    //! A cell attached, loaded or unloaded before the release is held, in the order it happened.

    use super::*;
    use crate::papyrus::ScriptEffect;
    use crate::rendering::script_link::{identity, player_form};

    const REFERENCE: &str = "R";
    const TICK: f32 = 0.25;

    fn watcher() -> ObjectBuilder {
        ["OnCellAttach", "OnLoad", "OnUnload", "OnCellDetach"]
            .into_iter()
            .fold(
                script("Watcher").parent("ObjectReference"),
                |builder, event| builder.function(notify(func(event), event)),
            )
            .function(notify(
                func("OnTriggerEnter").param("akActionRef", "ObjectReference"),
                "OnTriggerEnter",
            ))
            .function(notify(
                func("OnContainerChanged")
                    .param("akNewContainer", "ObjectReference")
                    .param("akOldContainer", "ObjectReference"),
                "OnContainerChanged",
            ))
    }

    fn watching() -> Linked {
        let mut link = closed_link(base_types().add(watcher()), Vec::new(), Vec::new());
        load(&mut link, &cell(&[REFERENCE], &[(REFERENCE, "Watcher")]));
        link
    }

    #[test]
    fn a_reference_the_engine_cannot_draw_hears_its_unload_only_with_the_release() {
        let mut link = watching();

        link.engine_cannot_draw(REFERENCE);
        let before = messages_of_ticks(&mut link, TICK, 4);
        let released = begin_and_release(&mut link);
        let after = [released, messages_of_ticks(&mut link, 0.0, 2)].concat();

        assert_eq!(before, []);
        assert_eq!(texts_of(&after), ["OnCellAttach", "OnLoad", "OnUnload"]);
    }

    #[test]
    fn a_reference_the_player_takes_hears_its_unload_and_its_container_change_before_the_release() {
        let mut link = watching();

        link.taken(REFERENCE, &player_form().identity);
        let before = messages_of_ticks(&mut link, TICK, 4);
        let released = begin_and_release(&mut link);
        let after = [released, messages_of_ticks(&mut link, 0.0, 2)].concat();

        assert_eq!(texts_of(&before), ["OnUnload", "OnContainerChanged"]);
        assert_eq!(texts_of(&after), ["OnCellAttach", "OnLoad"]);
    }

    #[test]
    fn a_reference_a_script_disables_hears_its_unload_before_the_release() {
        let mut link = watching();

        link.apply(vec![ScriptEffect::SetEnabled {
            target: identity(REFERENCE),
            enabled: false,
        }]);
        let before = messages_of_ticks(&mut link, TICK, 4);

        assert_eq!(texts_of(&before), ["OnUnload"]);
    }

    #[test]
    fn held_events_are_served_after_the_begin_in_the_order_they_were_raised_and_none_is_lost() {
        let mut link = closed_link(base_types().add(watcher()), Vec::new(), Vec::new());
        let cell = trigger_cell(&[(REFERENCE, Vec3::ZERO, attached("Watcher"))]);

        load(&mut link, &cell);
        let mut held = messages_of_ticks(&mut link, TICK, 2);
        link.detect_triggers(&player_at(Vec3::ZERO));
        held.extend(messages_of_ticks(&mut link, TICK, 2));
        link.apply_cell_events(vec![ScriptCellEvent::Unloaded(Arc::clone(&cell))]);
        held.extend(messages_of_ticks(&mut link, TICK, 2));
        load(&mut link, &cell);
        held.extend(messages_of_ticks(&mut link, TICK, 2));
        let released = begin_and_release(&mut link);
        let served = [released, messages_of_ticks(&mut link, 0.0, 2)].concat();

        assert_eq!(held, []);
        assert_eq!(
            texts_of(&served),
            [
                "OnCellAttach",
                "OnLoad",
                "OnTriggerEnter",
                "OnUnload",
                "OnCellDetach",
                "OnCellAttach",
                "OnLoad",
            ]
        );
        assert_eq!(link.stats().unwrap().instances, 1, "one attach");
    }

    #[test]
    fn the_release_moves_every_held_event_out_of_the_hold() {
        let mut link = watching();
        let held_before_the_release = link.link.held.len();

        begin_and_release(&mut link);

        assert!(held_before_the_release > 0, "nothing was held to release");
        assert_eq!(link.link.held.len(), 0);
    }

    #[test]
    fn the_begins_own_work_is_served_before_the_held_world_events() {
        const SET: i32 = 7;
        let quest_script = script("StartQuest")
            .parent("Quest")
            .variable("::Value_var", "Int", int(0))
            .auto_property("Value", "Int", "::Value_var")
            .function(func("OnQuestInit").op(Opcode::Assign, [id("::Value_var"), int(SET)]));
        let reader = script("Reader")
            .parent("ObjectReference")
            .variable("::TheQuest_var", "StartQuest", none())
            .auto_property("TheQuest", "StartQuest", "::TheQuest_var")
            .function(
                func("OnLoad")
                    .local("value", "Int")
                    .local("text", "String")
                    .op(
                        Opcode::PropGet,
                        [id("Value"), id("::TheQuest_var"), id("value")],
                    )
                    .op(Opcode::Cast, [id("text"), id("value")])
                    .global_call("Debug", "Notification", "::nonevar", vec![id("text")]),
            );
        let mut link = closed_link(
            base_types().add(quest_script).add(reader),
            vec![quest_attachment(START_GAME_QUEST, "quest", "StartQuest")],
            Vec::new(),
        );
        let reader_cell = Arc::new(CellScripts {
            placements: vec![placement(REFERENCE, true)],
            scripts: HashMap::from([(
                REFERENCE.to_owned(),
                vec![AttachedScript {
                    name: "Reader".to_owned(),
                    properties: vec![object_property("TheQuest", START_GAME_QUEST, None)],
                }],
            )]),
            ..CellScripts::default()
        });

        load(&mut link, &reader_cell);
        let held = messages_of_ticks(&mut link, TICK, 4);
        let released = begin_and_release(&mut link);
        let served = [released, messages_of_ticks(&mut link, 0.0, 2)].concat();

        assert_eq!(held, []);
        assert_eq!(texts_of(&served), [SET.to_string()]);
    }
}

mod animation_events {
    //! A marker a clip passes before the release reaches the scripts registered for it after.

    use super::*;

    const REFERENCE: &str = "R";
    const MARKER: &str = "Stage2";

    /// Registers in `OnInit` for its own marker and says what it hears.
    fn clip() -> ObjectBuilder {
        script("Clip")
            .parent("ObjectReference")
            .function(func("OnInit").method(
                "RegisterForAnimationEvent",
                id("self"),
                "::nonevar",
                vec![id("self"), string(MARKER)],
            ))
            .function(notify(func("OnLoad"), "OnLoad"))
            .function(notify(
                func("OnAnimationEvent")
                    .param("akSource", "ObjectReference")
                    .param("asEventName", "String"),
                "marker",
            ))
    }

    #[test]
    fn a_marker_before_the_release_is_held_behind_the_events_raised_before_it() {
        let mut link = closed_link(base_types().add(clip()), Vec::new(), Vec::new());
        load(&mut link, &cell(&[REFERENCE], &[(REFERENCE, "Clip")]));
        let mut held = messages_of_ticks(&mut link, 0.25, 2);

        link.animation_event(REFERENCE, MARKER.to_owned());
        held.extend(messages_of_ticks(&mut link, 0.25, 2));
        let released = begin_and_release(&mut link);
        let served = [released, messages_of_ticks(&mut link, 0.0, 2)].concat();

        assert_eq!(held, []);
        assert_eq!(texts_of(&served), ["OnLoad", "marker"]);
    }
}

mod latent_answers {
    //! An engine answer to a script's wait before the release is held and resumes the stack after
    //! it; the waits do not time out and the sounds' lengths do not count until then.

    use super::super::animation_wait::log_while;
    use super::*;
    use crate::papyrus::{LatentToken, ScriptEffect};
    use crate::rendering::animated_objects::{AnimationLost, LostKind};
    use crate::rendering::script_link::sound_fixture::SOUND;
    use crate::rendering::script_link::{Work, identity};

    const WAITER: &str = "W";
    const OTHER: &str = "O";
    const TICK: f32 = 0.1;

    /// Tells how the wait ended as a HUD line, `True` or `False`.
    fn reports(f: FunctionBuilder) -> FunctionBuilder {
        f.local("text", "String")
            .op(Opcode::Cast, [id("text"), id("ok")])
            .global_call("Debug", "Notification", "::nonevar", vec![id("text")])
    }

    fn animation_waiter() -> ObjectBuilder {
        script("AnimationWaiter")
            .parent("ObjectReference")
            .function(reports(func("OnInit").local("ok", "Bool").method(
                "PlayAnimationAndWait",
                id("self"),
                "ok",
                vec![string("Stage2"), string("TransitionComplete")],
            )))
    }

    fn sound_waiter() -> ObjectBuilder {
        script("SoundWaiter")
            .parent("ObjectReference")
            .variable("::TheSound_var", "Sound", none())
            .auto_property("TheSound", "Sound", "::TheSound_var")
            .function(reports(func("OnInit").local("ok", "Bool").method(
                "PlayAndWait",
                id("::TheSound_var"),
                "ok",
                vec![id("self")],
            )))
    }

    /// The engine's answers to a wait, one per path that completes it.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Answer {
        Refused,
        Marker,
        Unload,
        Disable,
        Lost,
        Replaced,
        Timeout,
        SoundEnds,
        SoundsCut,
        SoundStopped,
    }

    impl Answer {
        fn waits_on_a_sound(self) -> bool {
            matches!(self, Self::SoundEnds | Self::SoundsCut | Self::SoundStopped)
        }

        /// Whether the answer comes from the passing of time, which stands still until the
        /// release.
        fn is_timed(self) -> bool {
            matches!(self, Self::Timeout | Self::SoundEnds)
        }

        fn resumes_with(self) -> &'static str {
            match self {
                Self::Marker | Self::SoundEnds => "True",
                _ => "False",
            }
        }
    }

    struct Waiting {
        link: Linked,
        cell: Arc<CellScripts>,
        token: Option<LatentToken>,
    }

    /// The waiter's `OnInit` waits for the kind of wait `answer` ends, next to a reference whose
    /// `OnLoad` is held; nothing is released yet.
    fn waiting(answer: Answer) -> Waiting {
        let other = script("Other")
            .parent("ObjectReference")
            .function(notify(func("OnLoad"), "other OnLoad"));
        let mut link = closed_link(
            base_types()
                .add(animation_waiter())
                .add(sound_waiter())
                .add(other),
            Vec::new(),
            Vec::new(),
        );
        match answer {
            Answer::SoundEnds => {
                link.sounds.lengths.insert(SOUND.to_owned(), Some(2.0));
            }
            Answer::SoundsCut | Answer::SoundStopped => {
                link.sounds.lengths.insert(SOUND.to_owned(), None);
            }
            _ => {}
        }
        let waiter = if answer.waits_on_a_sound() {
            AttachedScript {
                name: "SoundWaiter".to_owned(),
                properties: vec![object_property("TheSound", SOUND, None)],
            }
        } else {
            attached("AnimationWaiter")
        };
        let cell = Arc::new(CellScripts {
            placements: vec![placement(WAITER, true), placement(OTHER, true)],
            scripts: HashMap::from([
                (WAITER.to_owned(), vec![waiter]),
                (OTHER.to_owned(), vec![attached("Other")]),
            ]),
            ..CellScripts::default()
        });
        load(&mut link, &cell);
        let token = (0..2)
            .flat_map(|_| link.tick_with_budget(0.0, &mut InstructionBudget::new(100_000)))
            .find_map(|action| match action {
                EngineAction::PlayAnimationAndWait { token, .. } => Some(token),
                _ => None,
            });
        assert_eq!(
            token.is_some(),
            !answer.waits_on_a_sound(),
            "the waiter asks for its clip"
        );
        Waiting { link, cell, token }
    }

    fn playing(seconds: f32) -> WaitStart {
        WaitStart::Playing {
            clip_length: Some(seconds),
        }
    }

    /// The engine gives `answer` to the wait.
    fn answer_with(waiting: &mut Waiting, answer: Answer) {
        let link = &mut waiting.link;
        if let Some(token) = waiting.token {
            let start = match answer {
                Answer::Refused => WaitStart::NotPlayed("the model has no clip".to_owned()),
                Answer::Timeout => playing(2.0),
                _ => playing(5.3),
            };
            link.animation_wait_started(token, start);
        }
        match answer {
            Answer::Refused | Answer::Timeout | Answer::SoundEnds => {}
            Answer::Marker => link.animation_event(WAITER, "TransitionComplete".to_owned()),
            Answer::Unload => {
                link.apply_cell_events(vec![ScriptCellEvent::Unloaded(Arc::clone(&waiting.cell))]);
            }
            Answer::Disable => {
                link.apply(vec![ScriptEffect::SetEnabled {
                    target: identity(WAITER),
                    enabled: false,
                }]);
            }
            Answer::Lost => link.animation_lost(&AnimationLost {
                key: WAITER.to_owned(),
                reason: "placed anew".to_owned(),
                kind: LostKind::Graph,
            }),
            Answer::Replaced => link.animation_replaced(WAITER),
            Answer::SoundsCut => link.sounds_cut(),
            Answer::SoundStopped => {
                link.apply(vec![ScriptEffect::SoundStopped { id: 1 }]);
            }
        }
    }

    fn held_completions(link: &Linked) -> usize {
        link.link
            .held
            .iter()
            .filter(|work| matches!(work, Work::LatentDone { .. }))
            .count()
    }

    fn texts_of_ticks(link: &mut Linked, dt: f32, count: u32) -> Vec<String> {
        texts_of(&messages_of_ticks(link, dt, count))
    }

    /// The engine answers while the scripts are not released: the stack keeps waiting, and it
    /// resumes once, after the release, with the engine's value; time counts from the release.
    fn held_until_the_release(answer: Answer) {
        let mut waiting = waiting(answer);
        answer_with(&mut waiting, answer);
        let link = &mut waiting.link;

        let before = texts_of_ticks(link, TICK, 40);
        let held = held_completions(link);
        let released = texts_of(&begin_and_release(link));
        let after = if answer == Answer::Timeout {
            let early = texts_of_ticks(link, TICK, 20);
            [early, texts_of_ticks(link, TICK, 12)].concat()
        } else if answer == Answer::SoundEnds {
            let early = texts_of_ticks(link, 0.0625, 31);
            [early, texts_of_ticks(link, 0.0625, 1)].concat()
        } else {
            texts_of_ticks(link, TICK, 2)
        };
        let late = texts_of_ticks(link, 1.0, 10);

        assert_eq!(before, Vec::<String>::new(), "{answer:?}");
        assert_eq!(
            held,
            usize::from(!answer.is_timed()),
            "{answer:?}: one completion held"
        );
        if answer.is_timed() {
            let (early, last) = after.split_at(after.len() - 1);
            assert_eq!(released, ["other OnLoad"], "{answer:?}");
            assert_eq!(
                early,
                Vec::<String>::new(),
                "{answer:?}: counted from the release"
            );
            assert_eq!(last, [answer.resumes_with()], "{answer:?}");
        } else {
            let served = [released, after].concat();
            assert_eq!(
                served,
                ["other OnLoad", answer.resumes_with()],
                "{answer:?}: after the events held before it"
            );
        }
        assert_eq!(late, Vec::<String>::new(), "{answer:?}: it resumes once");
    }

    #[test]
    fn an_engine_answer_to_a_script_wait_is_held_until_the_release_refused() {
        held_until_the_release(Answer::Refused);
    }

    #[test]
    fn an_engine_answer_to_a_script_wait_is_held_until_the_release_marker() {
        held_until_the_release(Answer::Marker);
    }

    #[test]
    fn an_engine_answer_to_a_script_wait_is_held_until_the_release_unload() {
        held_until_the_release(Answer::Unload);
    }

    #[test]
    fn an_engine_answer_to_a_script_wait_is_held_until_the_release_disable() {
        held_until_the_release(Answer::Disable);
    }

    #[test]
    fn an_engine_answer_to_a_script_wait_is_held_until_the_release_lost() {
        held_until_the_release(Answer::Lost);
    }

    #[test]
    fn an_engine_answer_to_a_script_wait_is_held_until_the_release_replaced() {
        held_until_the_release(Answer::Replaced);
    }

    #[test]
    fn an_engine_answer_to_a_script_wait_is_held_until_the_release_timeout() {
        held_until_the_release(Answer::Timeout);
    }

    #[test]
    fn an_engine_answer_to_a_script_wait_is_held_until_the_release_sound_ends() {
        held_until_the_release(Answer::SoundEnds);
    }

    #[test]
    fn an_engine_answer_to_a_script_wait_is_held_until_the_release_sounds_cut() {
        held_until_the_release(Answer::SoundsCut);
    }

    #[test]
    fn an_engine_answer_to_a_script_wait_is_held_until_the_release_sound_stopped() {
        held_until_the_release(Answer::SoundStopped);
    }

    /// The engine answers, then the waiting stack ends before the release: its held completion
    /// is dropped with a debug line, and the rest is delivered.
    fn dropped_with_its_stack(answer: Answer) {
        let mut waiting = waiting(answer);
        answer_with(&mut waiting, answer);
        let link = &mut waiting.link;
        let held = {
            messages_of_ticks(link, TICK, 1);
            held_completions(link)
        };
        link.vm.as_mut().unwrap().detach(&identity(WAITER));

        let (served, log) = log_while(|| {
            let mut served = texts_of_ticks(link, TICK, 2);
            served.extend(texts_of(&begin_and_release(link)));
            served.extend(texts_of_ticks(link, TICK, 2));
            served
        });

        assert_eq!(held, 1, "{answer:?}");
        assert_eq!(held_completions(link), 0, "{answer:?}");
        assert_eq!(served, ["other OnLoad"], "{answer:?}");
        assert_eq!(log.lines_at(tracing::Level::ERROR), Vec::<String>::new());
        assert_eq!(log.lines_at(tracing::Level::WARN), Vec::<String>::new());
        let dropped: Vec<String> = log
            .lines_at(tracing::Level::DEBUG)
            .into_iter()
            .filter(|line| line.starts_with("the held completion of LatentToken("))
            .collect();
        assert_eq!(dropped.len(), 1, "{answer:?}: {dropped:?}");
    }

    #[test]
    fn a_held_completion_of_a_stack_that_ended_before_the_release_is_dropped() {
        dropped_with_its_stack(Answer::Refused);
    }

    #[test]
    fn a_held_sound_completion_of_a_stack_that_ended_before_the_release_is_dropped() {
        dropped_with_its_stack(Answer::SoundsCut);
    }
}

mod real_install {
    //! The hold on the converted install, as the engine builds the link for a new game.

    use super::super::quest_read_ahead::{InstalledQuests, installed_quests_reading};
    use super::*;
    use crate::audio::test_support::SharedBuffer;
    use crate::rendering::script_link::quest_scripts::INIT_PATIENCE;
    use crate::sim::QuestKey;

    const FRAME: f32 = 0.016;
    const DIALOGUE_VAULT_111: &str = "DialogueVault111";

    #[test]
    #[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
    fn real_install_the_attach_pass_runs_every_quest_and_alias_oninit_to_its_end_without_the_patience_limit()
     {
        let InstalledQuests { mut link, .. } = installed_quests_reading(true);
        let logs = SharedBuffer::default();
        let capture = logs.capture("openfo4::papyrus=error");
        let (mut ticked, mut frames) = (0.0_f32, 0_u32);
        while !link.quests_ready() {
            link.tick(FRAME);
            ticked += FRAME;
            frames += 1;
            assert!(frames < 200_000, "the quests never get ready");
        }
        drop(capture);
        let logs = logs.drain();
        let not_released: Vec<&str> = logs
            .lines()
            .filter(|line| line.contains("the scripts are not released"))
            .collect();
        let pass = &link.link.quest_pass;
        let with_scripts = link
            .sim
            .quest_script_objects()
            .filter(|entry| !pass.scripts().of(&entry.object.host_key()).is_empty())
            .count();
        let vm = link.vm.as_ref().unwrap();
        let sleepers = vm.start_set_sleepers();
        println!(
            "attach pass: ready after {ticked:.3} s of engine time ({frames} frames), {} scripted objects, {} timers waiting, {sleepers} start-set stacks sleeping",
            pass.scripted().len(),
            vm.timer_count()
        );

        assert!(!pass.gave_up(), "the pass reached the patience limit");
        assert_eq!(not_released, Vec::<&str>::new());
        assert!(ticked < INIT_PATIENCE, "{ticked} s");
        assert_eq!(pass.scripted().len(), with_scripts);
        assert_eq!(sleepers, 0);
    }

    #[test]
    #[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
    fn real_install_a_player_spawned_in_the_cryo_trigger_starts_the_exit_scene() {
        let InstalledQuests {
            mut link,
            installed,
            ..
        } = installed_quests_reading(true);
        let cell = installed.interior(VAULT_111_CRYO);
        let volume = volumes_of(&cell, POD_TRIGGER)
            .next()
            .unwrap_or_else(|| panic!("{POD_TRIGGER} has no trigger volume"));
        let (mins, maxs) = volume.bounds();
        let player = player_at((mins + maxs) / 2.0);
        load(&mut link, &cell);
        link.tick_with_budget(0.0, &mut AttachesOnly);
        link.detect_triggers(&player);

        let mut frames = 0_u32;
        while !link.quests_ready() {
            link.tick(FRAME);
            frames += 1;
            assert!(frames < 200_000, "the quests never get ready");
        }
        begin(&mut link);
        let dialogue = link
            .sim
            .quest_key_by_editor_id(DIALOGUE_VAULT_111)
            .expect("the catalog has DialogueVault111");
        let stage_done = |link: &Linked, quest: &QuestKey, stage: i32| {
            link.sim.quest_is_stage_done(quest, stage) == Ok(true)
        };
        let scene_ended = tick_until(&mut link, 0.25, 400, |link| stage_done(link, &dialogue, 55));

        assert!(stage_done(&link, &dialogue, 40), "the exit scene never ran");
        assert!(scene_ended, "DialogueVault111 stage 55 was never set");
    }
}

mod world {
    //! Nothing the world raises runs, and no timer fires, before the release; what the game
    //! start does by script means runs.

    use super::*;
    use crate::assets::db::quests::{AliasFill, AliasKind};

    const WATCHED: &str = "W";
    const WAITER: &str = "R";
    const TICK: f32 = 0.25;
    const EVENT: &str = "StartQuest_Ping";
    const MARKER: &str = "Stage2";

    fn start_timer(f: FunctionBuilder) -> FunctionBuilder {
        f.method(
            "StartTimer",
            id("self"),
            "::nonevar",
            vec![float(2.0), int(1)],
        )
    }

    fn on_timer(text: &str) -> FunctionBuilder {
        notify(func("OnTimer").param("aiTimerID", "Int"), text)
    }

    /// Starts a timer in `OnInit`; `Fire` sends its custom event.
    fn start_quest() -> ObjectBuilder {
        script("StartQuest")
            .parent("Quest")
            .function(start_timer(func("OnInit")))
            .function(on_timer("quest timer"))
            .function(
                func("Fire")
                    .local("args", "Var[]")
                    .op(Opcode::ArrayCreate, [id("args"), int(0)])
                    .method(
                        "SendCustomEvent",
                        id("self"),
                        "::nonevar",
                        vec![string(EVENT), id("args")],
                    ),
            )
    }

    /// The quest's own alias: registers for the quest's custom event and asks it to send it.
    fn listener() -> ObjectBuilder {
        let variable = "::TheQuest_var";
        script("Listener")
            .parent("ReferenceAlias")
            .variable(variable, "StartQuest", none())
            .auto_property("TheQuest", "StartQuest", variable)
            .function(
                func("OnInit")
                    .method(
                        "RegisterForCustomEvent",
                        id("self"),
                        "::nonevar",
                        vec![id(variable), string(EVENT)],
                    )
                    .method("Fire", id(variable), "::nonevar", vec![]),
            )
            .function(notify(
                func(&format!("::remote_{EVENT}"))
                    .param("akSender", "StartQuest")
                    .param("akArgs", "Var[]"),
                "custom event heard",
            ))
    }

    /// Hears what the world raises for it.
    fn watched() -> ObjectBuilder {
        let with_action_ref =
            |event: &str| notify(func(event).param("akActionRef", "ObjectReference"), event);
        script("Watched")
            .parent("ObjectReference")
            .function(func("OnInit").method(
                "RegisterForAnimationEvent",
                id("self"),
                "::nonevar",
                vec![id("self"), string(MARKER)],
            ))
            .function(notify(func("OnLoad"), "OnLoad"))
            .function(with_action_ref("OnTriggerEnter"))
            .function(with_action_ref("OnOpen"))
            .function(notify(
                func("OnAnimationEvent")
                    .param("akSource", "ObjectReference")
                    .param("asEventName", "String"),
                "OnAnimationEvent",
            ))
    }

    /// Starts a timer in `OnInit`, then waits a second.
    fn waiter() -> ObjectBuilder {
        script("Waiter")
            .parent("ObjectReference")
            .function(notify(
                wait(start_timer(func("OnInit")), 1.0),
                "reference waited",
            ))
            .function(on_timer("reference timer"))
    }

    #[test]
    fn nothing_the_world_raises_runs_and_no_timer_fires_before_the_new_game_began() {
        let mut start_game = with_alias(start_game_quest(), 0, AliasKind::Reference);
        start_game.aliases.get_mut(&0).unwrap().fill = AliasFill::Forced {
            reference: WATCHED.to_owned(),
        };
        let mut link = closed_link_of(
            base_types()
                .add(start_quest())
                .add(listener())
                .add(watched())
                .add(waiter()),
            vec![
                quest_attachment(START_GAME_QUEST, "quest", "StartQuest"),
                QuestAttachment {
                    alias_id: Some(0),
                    properties: vec![object_property("TheQuest", START_GAME_QUEST, None)],
                    ..quest_attachment(START_GAME_QUEST, "alias", "Listener")
                },
            ],
            vec![start_game],
        );
        let cell = Arc::new(CellScripts {
            placements: vec![placement(WATCHED, true), placement(WAITER, true)],
            scripts: HashMap::from([
                (WATCHED.to_owned(), vec![attached("Watched")]),
                (WAITER.to_owned(), vec![attached("Waiter")]),
            ]),
            triggers: vec![volume(WATCHED, Vec3::ZERO)],
            ..CellScripts::default()
        });

        load(&mut link, &cell);
        let mut held = messages_of_ticks(&mut link, TICK, 1);
        link.detect_triggers(&player_at(Vec3::ZERO));
        link.door_settled(WATCHED, DoorState::Open, None);
        link.animation_event(WATCHED, MARKER.to_owned());
        held.extend(messages_of_ticks(&mut link, TICK, 40));
        let released = begin_and_release(&mut link);
        let after: Vec<Vec<String>> = (0..8)
            .map(|_| texts_of(&messages_of_ticks(&mut link, TICK, 1)))
            .collect();
        let mut at_two = after[7].clone();
        at_two.sort();

        assert_eq!(texts_of(&held), ["custom event heard"]);
        assert_eq!(
            texts_of(&released),
            ["OnLoad", "OnTriggerEnter", "OnOpen", "OnAnimationEvent"]
        );
        assert_eq!(after[3], ["reference waited"], "a second after the release");
        assert!(
            after[..7]
                .iter()
                .all(|texts| !texts.iter().any(|text| text.ends_with("timer"))),
            "a timer fired before 2 s after the release: {after:?}"
        );
        assert_eq!(at_two, ["quest timer", "reference timer"]);
    }
}

mod watchdog {
    //! A new game that is not released is named in the log at every multiple of the patience.

    use super::clock::{quest_and_reference, timed};
    use super::*;
    use crate::assets::db::quests::{AliasFill, AliasKind};
    use crate::audio::test_support::SharedBuffer;
    use crate::game_flow::NO_PROGRESS_TIMEOUT_SECONDS;
    use crate::papyrus::ScriptEffect;
    use crate::platform::logging::DEFAULT_LOG_FILTER;
    use crate::rendering::script_link::quest_scripts::{INIT_PATIENCE, NAMED_WAITERS};
    use crate::rendering::script_link::{Work, identity, player_form};
    use crate::rendering::world_streamer::QuestScriptsRead;
    use crate::sim::QuestKey;
    use crate::sim::quests::ScriptContext;

    const TICK: f32 = 0.25;

    fn not_released_reports<'a>(logs: &'a str, level: &str) -> Vec<&'a str> {
        logs.lines()
            .filter(|line| line.contains(level) && line.contains("the scripts are not released"))
            .collect()
    }

    const CELL_LOAD_AND_CROSSING: [&str; 3] = ["OnCellAttach", "OnLoad", "OnTriggerEnter"];

    fn held_events(link: &Linked) -> Vec<&'static str> {
        link.link
            .held
            .iter()
            .map(|work| match work {
                Work::Post { event, .. } => *event,
                _ => "not an event",
            })
            .collect()
    }

    #[test]
    fn a_pass_that_never_ends_reports_by_name_and_keeps_holding() {
        let link = ScriptLink::new(
            base_types()
                .add(script("StartScript").parent("Quest"))
                .add(crossing_script("A", "ObjectReference"))
                .source(),
            Box::new(ScriptedRandom::silent()),
            enables(),
            Duration::from_millis(1),
        )
        .with_quest_scripts(QuestScripts::from_attachments(vec![quest_attachment(
            START_GAME_QUEST,
            "quest",
            "StartScript",
        )]))
        .with_quest_scripts_read(QuestScriptsRead::default());
        let mut link = closed(link);
        super::super::quest_seam::install(&mut link.sim, vec![start_game_quest()]);
        load(
            &mut link,
            &trigger_cell(&[("A", Vec3::ZERO, attached("A"))]),
        );
        let logs = SharedBuffer::default();
        let guard = logs.capture("openfo4::papyrus=warn");

        let mut served = messages_of_ticks(&mut link, TICK, 1);
        link.detect_triggers(&player_at(Vec3::ZERO));
        let ticks = (2.0 * INIT_PATIENCE / TICK) as u32;
        served.extend(messages_of_ticks(&mut link, TICK, ticks));
        drop(guard);
        let logs = logs.drain();
        let reports = not_released_reports(&logs, "WARN");

        let held = held_events(&link);
        let held_in_the_log = format!("events held: {}", held.len());

        assert_eq!(reports.len(), 2, "{logs}");
        assert!(
            reports
                .iter()
                .all(|line| line.contains("the quest scripts are not read yet")
                    && line.contains(&held_in_the_log)),
            "{reports:?}"
        );
        assert_eq!(served, []);
        assert_eq!(held, CELL_LOAD_AND_CROSSING);
        assert!(!link.quests_ready());
    }
    /// The quest's `OnInit` polls for a flag only a trigger handler sets, and the trigger is held.
    /// A quest whose `OnInit` polls for a flag nobody sets.
    fn poller() -> ObjectBuilder {
        script("Poller")
            .parent("Quest")
            .variable("::Done_var", "Bool", boolean(false))
            .auto_property("Done", "Bool", "::Done_var")
            .function(
                func("OnInit")
                    .global_call("Utility", "Wait", "::nonevar", vec![float(TICK)])
                    .op(Opcode::JmpF, [id("::Done_var"), int(-1)]),
            )
    }

    /// A link whose quest system holds `count` polling quests besides the start-game quest, and
    /// their keys.
    fn polling_quests(count: usize) -> (Linked, Vec<String>) {
        let keys: Vec<String> = (0..count)
            .map(|index| format!("0A01{index:02X}:Test.esm"))
            .collect();
        let link = closed_link(
            base_types().add(poller()),
            keys.iter()
                .map(|key| quest_attachment(key, "quest", "Poller"))
                .collect(),
            keys.iter().map(|key| quest(key)).collect(),
        );
        (link, keys)
    }

    /// The report lines and the per-waiter lines the first report of a start with `waiters`
    /// polling quests writes under `filter`.
    fn first_report_under(filter: &str, waiters: usize) -> (usize, usize) {
        let (mut link, _) = polling_quests(waiters);
        let logs = SharedBuffer::default();
        let guard = logs.capture(filter);

        messages_of_ticks(&mut link, TICK, (INIT_PATIENCE / TICK) as u32);
        drop(guard);
        let logs = logs.drain();

        let reports = not_released_reports(&logs, "WARN").len();
        let waiter_lines = logs
            .lines()
            .filter(|line| line.contains("still waiting for the OnInit of"))
            .count();
        (reports, waiter_lines)
    }

    #[test]
    fn the_waiter_lines_are_off_under_the_default_log_filter_and_come_back_when_asked_for() {
        let waiters = NAMED_WAITERS + 2;
        let asked_for = format!("{DEFAULT_LOG_FILTER},openfo4::papyrus::stall_waiters=debug");

        let by_default = first_report_under(DEFAULT_LOG_FILTER, waiters);
        let on_request = first_report_under(&asked_for, waiters);

        assert_eq!(by_default, (1, 0));
        assert_eq!(on_request, (1, waiters));
    }

    /// The give-up warnings and the per-waiter lines of the pass's give-up under `filter`.
    fn give_up_under(filter: &str, waiters: usize) -> (usize, usize) {
        let (mut link, _) = polling_quests(waiters);
        let logs = SharedBuffer::default();
        let guard = logs.capture(filter);

        let gave_up = tick_until(&mut link, TICK, 400, |link| link.link.quest_pass.gave_up());
        drop(guard);
        let logs = logs.drain();

        assert!(gave_up, "{logs}");
        let warnings = logs
            .lines()
            .filter(|line| line.contains("WARN") && line.contains("still run their OnInit"))
            .count();
        let waiter_lines = logs
            .lines()
            .filter(|line| line.contains("still runs its OnInit"))
            .count();
        (warnings, waiter_lines)
    }

    #[test]
    fn the_give_up_waiter_lines_are_off_under_the_default_log_filter_too() {
        let waiters = NAMED_WAITERS + 2;
        let asked_for = format!("{DEFAULT_LOG_FILTER},openfo4::papyrus::stall_waiters=debug");

        assert_eq!(give_up_under(DEFAULT_LOG_FILTER, waiters), (1, 0));
        assert_eq!(give_up_under(&asked_for, waiters), (1, waiters));
    }

    #[test]
    fn the_pass_that_gives_up_names_the_first_waiters_and_counts_the_rest() {
        let waiters = NAMED_WAITERS + 2;
        let (mut link, keys) = polling_quests(waiters);
        let logs = SharedBuffer::default();
        let guard = logs.capture("openfo4::papyrus=debug");

        let gave_up = tick_until(&mut link, TICK, 400, |link| link.link.quest_pass.gave_up());
        drop(guard);
        let logs = logs.drain();

        let gave_up_lines: Vec<&str> = logs
            .lines()
            .filter(|line| line.contains("WARN") && line.contains("still run their OnInit"))
            .collect();
        let listed: Vec<&str> = logs
            .lines()
            .filter(|line| line.contains("still runs its OnInit"))
            .collect();
        assert!(gave_up, "{logs}");
        assert_eq!(gave_up_lines.len(), 1, "{logs}");
        assert!(
            gave_up_lines[0].contains(&format!("{waiters} still run")),
            "{}",
            gave_up_lines[0]
        );
        assert!(
            gave_up_lines[0].contains("and 2 more"),
            "{}",
            gave_up_lines[0]
        );
        assert_eq!(
            keys.iter()
                .filter(|key| gave_up_lines[0].contains(key.as_str()))
                .count(),
            NAMED_WAITERS
        );
        assert_eq!(listed.len(), waiters, "{logs}");
    }

    #[test]
    fn a_report_is_a_warning_while_the_start_is_slow_and_an_error_from_the_stall_age_on() {
        let link = ScriptLink::new(
            base_types()
                .add(script("StartScript").parent("Quest"))
                .source(),
            Box::new(ScriptedRandom::silent()),
            enables(),
            Duration::from_millis(1),
        )
        .with_quest_scripts(QuestScripts::from_attachments(vec![quest_attachment(
            START_GAME_QUEST,
            "quest",
            "StartScript",
        )]))
        .with_quest_scripts_read(QuestScriptsRead::default());
        let mut link = closed(link);
        super::super::quest_seam::install(&mut link.sim, vec![start_game_quest()]);
        let logs = SharedBuffer::default();
        let guard = logs.capture("openfo4::papyrus=warn");

        messages_of_ticks(&mut link, TICK, (NO_PROGRESS_TIMEOUT_SECONDS / TICK) as u32);
        drop(guard);
        let logs = logs.drain();

        let warnings = not_released_reports(&logs, "WARN");
        let errors = not_released_reports(&logs, "ERROR");
        assert_eq!(warnings.len(), 3, "{logs}");
        assert_eq!(errors.len(), 1, "{logs}");
        assert!(errors[0].contains("after 120 s"), "{}", errors[0]);
    }

    #[test]
    fn a_report_names_the_first_waiters_and_counts_the_rest_and_the_debug_log_lists_every_one() {
        let waiters = NAMED_WAITERS + 2;
        let (mut link, keys) = polling_quests(waiters);
        let logs = SharedBuffer::default();
        let guard = logs.capture("openfo4::papyrus=debug");

        messages_of_ticks(&mut link, TICK, (INIT_PATIENCE / TICK) as u32);
        drop(guard);
        let logs = logs.drain();

        let reports = not_released_reports(&logs, "WARN");
        assert_eq!(reports.len(), 1, "{logs}");
        assert!(
            reports[0].contains(&format!("the OnInit of {waiters} objects")),
            "{}",
            reports[0]
        );
        assert!(reports[0].contains("and 2 more"), "{}", reports[0]);
        assert_eq!(reports[0].matches("Poller:").count(), NAMED_WAITERS);
        let listed: Vec<&str> = logs
            .lines()
            .filter(|line| line.contains("still waiting for the OnInit of"))
            .collect();
        assert_eq!(listed.len(), waiters, "{logs}");
        assert!(
            keys.iter()
                .all(|key| listed.iter().filter(|line| line.contains(key)).count() == 1),
            "{listed:?}"
        );
    }

    #[test]
    fn a_stack_that_polls_for_an_engine_raised_effect_is_reported_by_name() {
        let poller = poller();
        let setter = script("Setter")
            .parent("ObjectReference")
            .variable("::TheQuest_var", "Poller", none())
            .auto_property("TheQuest", "Poller", "::TheQuest_var")
            .function(
                func("OnTriggerEnter")
                    .param("akActionRef", "ObjectReference")
                    .op(
                        Opcode::PropSet,
                        [id("Done"), id("::TheQuest_var"), boolean(true)],
                    ),
            );
        let mut link = closed_link(
            base_types().add(poller).add(setter),
            vec![quest_attachment(START_GAME_QUEST, "quest", "Poller")],
            Vec::new(),
        );
        let setter_script = AttachedScript {
            name: "Setter".to_owned(),
            properties: vec![object_property("TheQuest", START_GAME_QUEST, None)],
        };
        load(
            &mut link,
            &trigger_cell(&[("T", Vec3::ZERO, setter_script)]),
        );
        let logs = SharedBuffer::default();
        let guard = logs.capture("openfo4::papyrus=warn");

        let mut served = messages_of_ticks(&mut link, TICK, 1);
        link.detect_triggers(&player_at(Vec3::ZERO));
        let ticks = (2.0 * INIT_PATIENCE / TICK) as u32;
        served.extend(messages_of_ticks(&mut link, TICK, ticks));
        drop(guard);
        let logs = logs.drain();
        let reports = not_released_reports(&logs, "WARN");

        let held = held_events(&link);
        let held_in_the_log = format!("events held: {}", held.len());

        assert_eq!(reports.len(), 2, "{logs}");
        assert!(
            reports[0].contains(START_GAME_QUEST)
                && reports[0].contains("Poller")
                && reports[0].contains("sleeping")
                && reports[0].contains("in the start set by its instance")
                && reports[0].contains(&held_in_the_log),
            "{}",
            reports[0]
        );
        assert!(reports[1].contains("gave up"), "{}", reports[1]);
        assert!(
            link.link.quest_pass.gave_up(),
            "the forced begin at the patience limit"
        );
        assert_eq!(served, []);
        assert_eq!(held, CELL_LOAD_AND_CROSSING);
    }

    #[test]
    fn the_report_of_an_unreleased_hold_counts_the_timers_waiting() {
        let mut link = quest_and_reference(
            timed("QuestTimer", "Quest", 2.0),
            timed("ReferenceTimer", "ObjectReference", 2.0),
        );
        let logs = SharedBuffer::default();
        let guard = logs.capture("openfo4::papyrus=warn");

        messages_of_ticks(&mut link, TICK, (INIT_PATIENCE / TICK) as u32 + 1);
        drop(guard);
        let logs = logs.drain();

        let reports = not_released_reports(&logs, "WARN");
        assert_eq!(reports.len(), 1, "{logs}");
        assert!(reports[0].contains("timers waiting: 2"), "{}", reports[0]);
    }

    const SITE_WAIT: f32 = 1000.0;
    const PASS_WAIT: f32 = 2.0;

    /// Keeps the attach pass waiting for a moment, so that a stack started meanwhile is one the
    /// pass waits for.
    fn pass_holder() -> ObjectBuilder {
        script("PassHolder")
            .parent("Quest")
            .function(wait(func("OnInit"), PASS_WAIT))
    }

    fn pass_is_waiting(link: &Linked) -> bool {
        link.vm
            .as_ref()
            .is_some_and(|vm| !link.link.quest_pass.busy_entries(vm).is_empty())
    }

    /// How the first report of the hold says that the stack of `script` keeps the clock, when
    /// `start` started it while the attach pass waited.
    fn clock_of_the_stack_in_the_first_report(
        link: &mut Linked,
        script: &str,
        start: impl FnOnce(&mut Linked),
    ) -> String {
        let logs = SharedBuffer::default();
        let guard = logs.capture("openfo4::papyrus=warn");
        assert!(
            tick_until(link, TICK, 40, pass_is_waiting),
            "the pass never waited"
        );
        start(link);
        messages_of_ticks(link, TICK, (2.0 * INIT_PATIENCE / TICK) as u32);
        drop(guard);
        let logs = logs.drain();

        let reports = not_released_reports(&logs, "WARN");
        let report = reports
            .first()
            .unwrap_or_else(|| panic!("no report: {logs}"));
        let from_the_stack = report
            .split(&format!("{script}: "))
            .nth(1)
            .unwrap_or_else(|| panic!("{script} is not in the report: {report}"));
        let line = from_the_stack.split([';', ')']).next().unwrap_or_default();
        line.rsplit(", ").next().unwrap_or_default().to_owned()
    }

    fn start_the_start_game_quest(link: &mut Linked) {
        link.sim
            .quest_start(
                &QuestKey::new(START_GAME_QUEST),
                &ScriptContext::without_scripts(),
            )
            .expect("the start-game quest starts");
    }

    #[test]
    fn a_stack_a_quest_event_starts_is_reported_in_the_start_set_by_its_mark() {
        let handler = script("Handler")
            .parent("Quest")
            .function(wait(func("OnQuestInit"), SITE_WAIT));
        let mut link = closed_link(
            base_types().add(pass_holder()).add(handler),
            vec![
                quest_attachment(START_GAME_QUEST, "quest", "PassHolder"),
                quest_attachment(START_GAME_QUEST, "quest", "Handler"),
            ],
            Vec::new(),
        );

        let clock = clock_of_the_stack_in_the_first_report(
            &mut link,
            "Handler",
            start_the_start_game_quest,
        );

        assert_eq!(clock, "in the start set by its mark");
    }

    #[test]
    fn a_stack_a_stage_fragment_starts_is_reported_in_the_start_set_by_its_mark() {
        const FRAGMENT: &str = "Fragment_Stage_0050";
        let handler = script("Handler")
            .parent("Quest")
            .function(wait(func(FRAGMENT), SITE_WAIT));
        let mut start = start_game_quest();
        start
            .stages
            .get_mut(&START_GAME_STAGE)
            .expect("the start-game quest has its stage")
            .log_entries
            .push(open_entry());
        let fragment = ScriptFragment {
            owner: START_GAME_QUEST.to_owned(),
            kind: "quest_stage".to_owned(),
            stage: Some(i64::from(START_GAME_STAGE)),
            stage_index: Some(0),
            fragment_index: Some(0),
            flags: None,
            script: "Handler".to_owned(),
            function: FRAGMENT.to_owned(),
        };
        let mut link = closed_link_with_fragments(
            base_types().add(pass_holder()).add(handler),
            vec![
                quest_attachment(START_GAME_QUEST, "quest", "PassHolder"),
                quest_attachment(START_GAME_QUEST, "fragment", "Handler"),
            ],
            vec![start],
            vec![fragment],
        );

        let clock = clock_of_the_stack_in_the_first_report(&mut link, "Handler", |link| {
            link.sim
                .quest_set_current_stage_id(
                    &QuestKey::new(START_GAME_QUEST),
                    i32::from(START_GAME_STAGE),
                    &ScriptContext::without_scripts(),
                )
                .expect("the start-game quest takes its stage");
        });

        assert_eq!(clock, "in the start set by its mark");
    }

    #[test]
    fn a_stack_an_event_forwarded_to_an_alias_starts_is_reported_in_the_start_set_by_its_mark() {
        const HELD: &str = "R0";
        const ALIAS: u32 = 0;
        let handler = script("Handler").parent("ReferenceAlias").function(wait(
            func("OnActivate").param("akActivator", "ObjectReference"),
            SITE_WAIT,
        ));
        let mut quest = with_alias(start_game_quest(), ALIAS, AliasKind::Reference);
        quest
            .aliases
            .get_mut(&ALIAS)
            .expect("the quest has its alias")
            .fill = AliasFill::Forced {
            reference: HELD.to_owned(),
        };
        let mut link = closed_link_of(
            base_types().add(pass_holder()).add(handler),
            vec![
                quest_attachment(START_GAME_QUEST, "quest", "PassHolder"),
                QuestAttachment {
                    alias_id: Some(i64::from(ALIAS)),
                    ..quest_attachment(START_GAME_QUEST, "alias", "Handler")
                },
            ],
            vec![quest],
        );

        let clock = clock_of_the_stack_in_the_first_report(&mut link, "Handler", |link| {
            start_the_start_game_quest(link);
            messages_of_ticks(link, TICK, 2);
            link.apply(vec![ScriptEffect::Activate {
                target: identity(HELD),
                activator: Some(player_form().identity),
                default_processing_only: false,
            }]);
        });

        assert_eq!(clock, "in the start set by its mark");
    }
}

mod causes {
    //! Work a script or the engine causes is served as it comes before the release, and what was
    //! held follows it.

    use super::*;
    use crate::papyrus::ScriptEffect;
    use crate::rendering::script_link::{identity, player_form};

    const REFERENCE: &str = "R";
    const TICK: f32 = 0.25;

    fn listener() -> ObjectBuilder {
        script("Listener")
            .parent("ObjectReference")
            .function(notify(func("OnLoad"), "loaded"))
            .function(notify(
                func("OnActivate").param("akActionRef", "ObjectReference"),
                "activated",
            ))
    }

    fn listening() -> Linked {
        let mut link = closed_link(base_types().add(listener()), Vec::new(), Vec::new());
        load(&mut link, &cell(&[REFERENCE], &[(REFERENCE, "Listener")]));
        link
    }

    #[test]
    fn a_script_activation_is_served_before_the_release_while_the_load_waits_for_it() {
        let mut link = listening();
        let mut before = messages_of_ticks(&mut link, TICK, 2);

        link.apply(vec![ScriptEffect::Activate {
            target: identity(REFERENCE),
            activator: Some(player_form().identity),
            default_processing_only: false,
        }]);
        before.extend(messages_of_ticks(&mut link, TICK, 2));
        let released = begin_and_release(&mut link);
        let after = [released, messages_of_ticks(&mut link, 0.0, 2)].concat();

        assert_eq!(texts_of(&before), ["activated"]);
        assert_eq!(texts_of(&after), ["loaded"]);
    }

    #[test]
    fn a_scripts_activation_runs_on_the_game_starts_clock_and_the_engines_stands_still_until_the_release()
     {
        const BY_SCRIPT: &str = "S";
        const BY_ENGINE: &str = "E";
        let waiting_on_activation = |name: &str| {
            script(name).parent("ObjectReference").function(notify(
                wait(
                    func("OnActivate").param("akActionRef", "ObjectReference"),
                    0.0,
                ),
                name,
            ))
        };
        let mut link = closed_link(
            base_types()
                .add(waiting_on_activation("ByScript"))
                .add(waiting_on_activation("ByEngine")),
            Vec::new(),
            Vec::new(),
        );
        load(
            &mut link,
            &cell(
                &[BY_SCRIPT, BY_ENGINE],
                &[(BY_SCRIPT, "ByScript"), (BY_ENGINE, "ByEngine")],
            ),
        );
        let player = player_form().identity;

        link.apply(vec![ScriptEffect::Activate {
            target: identity(BY_SCRIPT),
            activator: Some(player.clone()),
            default_processing_only: false,
        }]);
        link.activate(BY_ENGINE, Some(&player));
        let before = messages_of_ticks(&mut link, TICK, 4);
        let released = begin_and_release(&mut link);
        let after = [released, messages_of_ticks(&mut link, 0.0, 2)].concat();

        assert_eq!(texts_of(&before), ["ByScript"]);
        assert_eq!(texts_of(&after), ["ByEngine"]);
    }

    #[test]
    fn what_the_engine_raised_during_the_begin_is_served_before_what_was_held() {
        let mut link = listening();
        assert!(
            tick_until(&mut link, 0.0, 10, |link| link.quests_ready()),
            "the quests never got ready"
        );
        begin(&mut link);

        let player = player_form().identity;
        let mut served = Vec::new();
        let mut activations = 0;
        while !link.is_released() {
            assert!(activations < 10, "the scripts were never released");
            link.activate(REFERENCE, Some(&player));
            activations += 1;
            served.extend(messages_of_ticks(&mut link, 0.0, 1));
        }
        served.extend(messages_of_ticks(&mut link, 0.0, 2));

        let mut expected = vec!["activated"; activations];
        expected.push("loaded");
        assert_eq!(texts_of(&served), expected);
    }
}

/// Ticks the link in a frame whose script budget is spent before any of its work: the frame
/// started at the moment the link's budget has passed, however fast the machine is.
fn tick_in_a_spent_frame(link: &mut Linked, dt: f32) {
    let started = std::time::Instant::now();
    while started.elapsed() <= link.link.budget {}
    link.tick_from(dt, started);
}

mod starved_frame {
    //! A frame whose script budget is spent before the machine tests its first ready stack still
    //! runs the scripts; a frame that is not spent then keeps every run of the tick on its budget,
    //! and a frame that was spent at the first step keeps every run of the tick on the one slice it
    //! took, the attach pass included.

    use super::*;
    use crate::rendering::script_link::player_form;

    const TICK: f32 = 0.25;
    const QUESTS: usize = 6;
    /// Long enough that no machine load ends a frame's own run budget before it ran a stack.
    const OWN_RUN_BUDGET: Duration = Duration::from_secs(60);

    /// A closed link of `count` quests that each carry `script_name`, none attached yet.
    fn closed_quests_of(script: ObjectBuilder, script_name: &str, count: usize) -> Linked {
        let keys: Vec<String> = (0..count)
            .map(|index| format!("0A01{index:02X}:Test.esm"))
            .collect();
        let mut link = closed_link(
            base_types().add(script),
            keys.iter()
                .map(|key| quest_attachment(key, "quest", script_name))
                .collect(),
            keys.iter().map(|key| quest(key)).collect(),
        );
        link.link.budget = OWN_RUN_BUDGET;
        link
    }

    /// A link whose quests each wait a moment in `OnInit`, with the stacks attached and asleep.
    fn sleeping_quests() -> Linked {
        let mut link = closed_quests_of(waiting_quest(), "Sleeper", QUESTS);
        for _ in 0..10 {
            link.tick_with_budget(0.0, &mut InstructionBudget::new(100_000));
        }
        assert!(!link.quests_ready(), "the stacks were not asleep yet");
        link
    }

    fn waiting_quest() -> ObjectBuilder {
        script("Sleeper")
            .parent("Quest")
            .function(wait(func("OnInit"), TICK))
    }

    #[test]
    fn frames_whose_deadline_passed_before_the_run_still_end_the_scripts_that_woke() {
        let mut link = sleeping_quests();
        for _ in 0..40 {
            link.tick_with_own_run_budget(
                TICK,
                &mut InstructionBudget::new(0),
                Some(OWN_RUN_BUDGET),
            );
        }

        assert!(link.quests_ready(), "the starved frames ran no script");
        assert!(!link.quest_pass.gave_up());
    }

    #[test]
    fn the_production_tick_gives_the_stacks_of_a_spent_frame_a_budget_of_their_own() {
        let mut link = sleeping_quests();
        link.link.budget = Duration::from_millis(1);

        for _ in 0..400 {
            if link.quests_ready() {
                break;
            }
            tick_in_a_spent_frame(&mut link, TICK);
        }

        assert!(
            link.quests_ready(),
            "no frame spent before the run ended the scripts that woke"
        );
        assert!(
            !link.quest_pass.gave_up(),
            "the pass gave up instead of the stacks running"
        );
    }

    const FRAME_INSTRUCTIONS: u64 = 3;
    const BURST: usize = 10;
    /// A run budget that grants no step: it is spent when it is first read.
    const NO_SLICE_LEFT: Duration = Duration::ZERO;

    /// An activation handler of more instructions than the frame's budget allows.
    fn bursting(mut handler: FunctionBuilder) -> FunctionBuilder {
        for _ in 0..BURST {
            handler = notify(handler, "burst");
        }
        handler
    }

    fn burst() -> ObjectBuilder {
        script("Burst").parent("ObjectReference").function(bursting(
            func("OnActivate").param("akActionRef", "ObjectReference"),
        ))
    }

    /// A quest script whose `OnInit` runs for more instructions than a spent frame allows.
    fn bursting_quest() -> ObjectBuilder {
        script("Burster")
            .parent("Quest")
            .function(bursting(func("OnInit")))
    }

    /// A released link with a `Burst` handler on "R" and one activation of it queued.
    fn link_with_a_burst_activation_queued() -> Linked {
        let mut link = link_with(base_types().add(burst()));
        load(&mut link, &cell(&["R"], &[("R", "Burst")]));
        run(&mut link);
        link.activate("R", Some(&player_form().identity));
        link
    }

    const FRAME_LENGTH: Duration = Duration::from_secs(60);

    /// The queued activation of a released link of frames `FRAME_LENGTH` long, served by one frame
    /// that began `ago` before now: how many instructions the frame ran.
    fn instructions_of_a_frame_that_began_ago(ago: Duration) -> (Linked, u64) {
        let mut link = link_with_a_burst_activation_queued();
        link.link.budget = FRAME_LENGTH;
        assert_eq!(link.queued(), 1, "the activation was not queued");
        let began = std::time::Instant::now()
            .checked_sub(ago)
            .expect("the clock does not reach back that far");
        let before = instructions_executed(&link);

        link.tick_from(0.0, began);

        let ran = instructions_executed(&link) - before;
        (link, ran)
    }

    #[test]
    fn a_frame_that_began_longer_ago_than_the_links_budget_serves_no_work() {
        let (link, ran) = instructions_of_a_frame_that_began_ago(Duration::from_secs(90));

        assert_eq!(link.queued(), 1, "the frame served work past its budget");
        assert_eq!(ran, 0, "the frame ran scripts past its budget");
    }

    #[test]
    fn a_frame_that_began_less_ago_than_the_links_budget_serves_its_work() {
        let (link, ran) = instructions_of_a_frame_that_began_ago(Duration::from_secs(45));

        assert_eq!(
            link.queued(),
            0,
            "the frame served no work within its budget"
        );
        assert!(ran > 0, "the frame ran no script within its budget");
    }
    #[test]
    fn the_runs_of_a_frame_that_was_not_spent_at_the_first_step_all_stay_on_its_budget() {
        let mut link = link_with_a_burst_activation_queued();
        let before = instructions_executed(&link);

        link.tick_with_own_run_budget(
            0.0,
            &mut InstructionBudget::new(FRAME_INSTRUCTIONS),
            Some(OWN_RUN_BUDGET),
        );

        assert_eq!(
            instructions_executed(&link) - before,
            FRAME_INSTRUCTIONS,
            "a later run of the frame took a budget of its own"
        );
    }

    /// A frame budget that refuses exactly one step, the one after `grants` granted ones, and
    /// grants every other step and every instruction: a frame that comes back after being spent.
    struct RefusesOneStep {
        grants: usize,
        refused: bool,
        asks_after_the_refusal: usize,
    }

    impl RefusesOneStep {
        fn after(grants: usize) -> Self {
            Self {
                grants,
                refused: false,
                asks_after_the_refusal: 0,
            }
        }
    }

    impl Budget for RefusesOneStep {
        fn take(&mut self) -> bool {
            true
        }

        fn take_step(&mut self) -> bool {
            if self.grants > 0 {
                self.grants -= 1;
                return true;
            }
            if self.refused {
                self.asks_after_the_refusal += 1;
                return true;
            }
            self.refused = true;
            false
        }
    }

    #[test]
    fn the_runs_of_a_frame_spent_at_the_first_step_all_stay_on_the_one_slice_it_took() {
        let mut link = link_with_a_burst_activation_queued();
        let mut frame = RefusesOneStep::after(link.queued());
        let before = instructions_executed(&link);

        link.tick_with_own_run_budget(0.0, &mut frame, Some(NO_SLICE_LEFT));

        assert_eq!(link.queued(), 0, "the activation never reached the machine");
        assert!(
            frame.asks_after_the_refusal >= 1,
            "the frame did not come back after its refusal"
        );
        assert_eq!(
            instructions_executed(&link),
            before,
            "a later run of the frame took a budget of its own"
        );
        link.tick_with_budget(0.0, &mut InstructionBudget::new(100_000));
        assert!(
            instructions_executed(&link) > before,
            "no stack waited for its run"
        );
    }
    fn stacks_alive(link: &Linked) -> usize {
        link.vm
            .as_ref()
            .expect("the link has a machine")
            .stats()
            .stacks_alive
    }

    /// Two quests of `Burster`; a frame of one step attached the first and ran nothing, so its
    /// `OnInit` stack is ready and the second quest waits for the attach pass.
    fn link_with_one_burst_quest_attached_and_one_waiting() -> Linked {
        let mut link = closed_quests_of(bursting_quest(), "Burster", 2);
        let before = instructions_executed(&link);

        link.tick_with_budget(0.0, &mut StepLimit { steps: 1 });

        assert_eq!(stacks_alive(&link), 1, "the frame did not attach one quest");
        assert_eq!(
            instructions_executed(&link),
            before,
            "the frame ran a stack"
        );
        assert!(!link.quests_ready(), "the second quest was attached too");
        link
    }

    /// A frame that refuses the attach pass's first step and grants every other one.
    fn frame_that_refuses_the_first_step(
        link: &mut Linked,
        own_run_budget: Option<Duration>,
    ) -> u64 {
        let before = instructions_executed(link);
        link.tick_with_own_run_budget(0.0, &mut RefusesOneStep::after(0), own_run_budget);
        instructions_executed(link) - before
    }

    #[test]
    fn the_attach_pass_and_the_runs_of_a_frame_spent_at_the_first_step_stay_on_the_one_slice_it_took()
     {
        let mut without_slice = link_with_one_burst_quest_attached_and_one_waiting();
        assert!(
            frame_that_refuses_the_first_step(&mut without_slice, None) > 0,
            "the ready stack does not run in a frame that comes back, so nothing is pinned"
        );
        let mut link = link_with_one_burst_quest_attached_and_one_waiting();

        let run_by_the_frame = frame_that_refuses_the_first_step(&mut link, Some(NO_SLICE_LEFT));

        assert_eq!(
            run_by_the_frame, 0,
            "a later run of the frame took a budget of its own"
        );
        assert_eq!(
            stacks_alive(&link),
            1,
            "the first quest's ready stack did not stay alive and unrun"
        );
    }
    const MOST_STEPS_AN_ATTACH_TAKES: usize = 16;

    /// One frame of `steps` steps over `link`.
    fn frame_over(
        mut link: Linked,
        steps: usize,
        own_run_budget: Option<Duration>,
    ) -> (Linked, Vec<EngineAction>) {
        let actions = link.tick_with_own_run_budget(0.0, &mut StepLimit { steps }, own_run_budget);
        (link, actions)
    }

    /// One frame of `steps` steps over a link whose start-up attaches for `tags` wait.
    fn frame_over_waiting_start_up_attaches(
        tags: &[&str],
        steps: usize,
        own_run_budget: Option<Duration>,
    ) -> (Linked, Vec<EngineAction>) {
        frame_over(waiting_persistent(tags, tags), steps, own_run_budget)
    }

    /// The fewest steps a frame needs before `done` holds for the link it leaves, over links
    /// made by `build`.
    fn fewest_steps_over(
        build: impl Fn() -> Linked,
        own_run_budget: Option<Duration>,
        done: impl Fn(&Linked) -> bool,
    ) -> usize {
        (0..=MOST_STEPS_AN_ATTACH_TAKES)
            .find(|&steps| {
                let (link, _) = frame_over(build(), steps, own_run_budget);
                done(&link)
            })
            .expect("no frame of a few steps reached that state")
    }

    /// The fewest steps a frame needs before `done` holds for the link it leaves, over links
    /// whose start-up attaches for `tags` wait.
    fn fewest_steps_that(
        tags: &[&str],
        own_run_budget: Option<Duration>,
        done: impl Fn(&Linked) -> bool,
    ) -> usize {
        fewest_steps_over(|| waiting_persistent(tags, tags), own_run_budget, done)
    }

    #[test]
    fn a_start_up_attach_that_takes_the_last_step_of_the_frame_still_runs_its_oninit_on_a_slice_of_its_own()
     {
        let steps = fewest_steps_that(&["P"], Some(OWN_RUN_BUDGET), |link| link.queued() == 0);

        let (_, frame_alone) = frame_over_waiting_start_up_attaches(&["P"], steps, None);
        let (_, with_slice) =
            frame_over_waiting_start_up_attaches(&["P"], steps, Some(OWN_RUN_BUDGET));

        assert!(
            heard_by(&frame_alone, "P").is_empty(),
            "the frame was not spent by the attach: {frame_alone:?}"
        );
        assert_eq!(heard_by(&with_slice, "P"), ["OnInit"]);
    }

    /// Two start-up attaches wait; a frame of the fewest steps that serve the first ran no
    /// script, so its `OnInit` stack is ready and the second attach still waits.
    fn link_with_one_start_up_attach_served_and_one_waiting() -> Linked {
        let tags = ["P1", "P2"];
        let steps = fewest_steps_that(&tags, None, |link| stacks_alive(link) == 1);
        let (link, _) = frame_over_waiting_start_up_attaches(&tags, steps, None);

        assert_eq!(stacks_alive(&link), 1, "the frame did not serve one attach");
        assert!(link.queued() > 0, "the second attach was served too");
        link
    }

    #[test]
    fn a_start_up_run_after_a_run_that_took_the_frames_slice_stays_on_that_slice() {
        let mut without_slice = link_with_one_start_up_attach_served_and_one_waiting();
        assert!(
            frame_that_refuses_the_first_step(&mut without_slice, None) > 0,
            "the ready stacks do not run in a frame that comes back, so nothing is pinned"
        );
        let mut link = link_with_one_start_up_attach_served_and_one_waiting();

        let run_by_the_frame = frame_that_refuses_the_first_step(&mut link, Some(NO_SLICE_LEFT));

        assert_eq!(
            run_by_the_frame, 0,
            "a later run of the frame took a budget of its own"
        );
        assert_eq!(
            link.queued(),
            0,
            "the start-up feed did not serve the second attach"
        );
        assert_eq!(
            stacks_alive(&link),
            2,
            "the two ready stacks did not stay alive and unrun"
        );
    }
    /// `S`'s `OnInit` waits a second, then reports `S woke`.
    fn sleeping_reference() -> ObjectBuilder {
        script("TaggedS")
            .parent("ObjectReference")
            .function(notify(wait(func("OnInit"), 1.0), "S woke"))
    }

    fn waiting_sleeper_and_tagged() -> Linked {
        let scripts = base_types().add(sleeping_reference()).add(tagged("P"));
        let (_, references) = tagged_scripts(&["S", "P"]);
        let mut link = persistent_link(scripts, references);
        queue_the_persistent_attaches(&mut link);
        link
    }

    /// `S`'s `OnInit` ran up to its wait and `P`'s start-up attach still waits.
    fn link_with_a_sleeper_started_and_a_start_up_attach_waiting() -> Linked {
        let steps = fewest_steps_over(waiting_sleeper_and_tagged, None, |link| {
            stacks_alive(link) == 1
        });
        let (mut link, _) = frame_over(waiting_sleeper_and_tagged(), steps, None);
        let before = instructions_executed(&link);

        link.tick_with_budget(0.0, &mut StepLimit { steps: 1 });

        assert!(
            instructions_executed(&link) > before,
            "the sleeper's OnInit did not run"
        );
        assert_eq!(stacks_alive(&link), 1, "the sleeper's stack is not alive");
        assert!(link.queued() > 0, "the second attach was served too");
        link
    }

    #[test]
    fn a_sleeper_wakes_by_the_frames_time_once_though_the_start_up_lane_ran_the_machine_again() {
        let mut link = link_with_a_sleeper_started_and_a_start_up_attach_waiting();

        let frame = link.tick_with_budget(0.6, &mut InstructionBudget::new(100_000));

        assert_eq!(link.queued(), 0, "the start-up attach was not served");
        assert_eq!(heard_by(&frame, "P"), ["OnInit"]);
        assert_eq!(heard_by(&frame, "S"), Vec::<&str>::new());
        let later = link.tick_with_budget(0.5, &mut InstructionBudget::new(100_000));
        assert_eq!(heard_by(&later, "S"), ["woke"]);
    }
    #[test]
    fn a_frame_that_is_not_spent_at_the_first_step_ends_no_more_scripts_than_its_budget_allows() {
        let mut link = sleeping_quests();

        link.tick_with_own_run_budget(TICK, &mut InstructionBudget::new(3), Some(OWN_RUN_BUDGET));

        assert!(!link.quests_ready(), "the frame ran past its budget");
    }
}

mod release_limit {
    //! The release waits for the events of the begin only for the patience after the begin,
    //! whether the attach pass gave up or ended.

    use super::*;
    use crate::audio::test_support::SharedBuffer;
    use crate::rendering::script_link::quest_scripts::INIT_PATIENCE;
    use crate::sim::QuestKey;
    use crate::sim::quests::ScriptContext;

    const TICK: f32 = 0.25;
    const QUEST: &str = "0A0100:Test.esm";
    const FIRST_STAGE: u16 = 10;
    const STAGES: u16 = 400;
    const NEVER_ENDS: f32 = 1000.0;

    /// A link whose start-game quest has a stage for every tick and whose quest `QUEST` runs
    /// `script` as its only script.
    fn linked_with(script: ObjectBuilder) -> Linked {
        linked_over(base_types().add(script))
    }

    /// The link of `linked_with` over these scripts, which hold `Initialiser`.
    fn linked_over(scripts: Scripts) -> Linked {
        let mut start = start_game_quest();
        for stage in FIRST_STAGE..FIRST_STAGE + STAGES {
            start = with_stage(start, stage);
        }
        closed_link_of(
            scripts,
            vec![quest_attachment(QUEST, "quest", "Initialiser")],
            vec![start, quest(QUEST)],
        )
    }

    fn initialiser(wait_seconds: f32) -> ObjectBuilder {
        script("Initialiser")
            .parent("Quest")
            .function(wait(func("OnInit"), wait_seconds))
    }

    fn arriving(link: &Linked) -> usize {
        link.link.quest_events.pending_count() + link.sim.queued_quest_script_event_count()
    }

    fn raise_an_event(link: &mut Linked, stage: &mut u16) {
        link.sim
            .quest_set_current_stage_id(
                &QuestKey::new(START_GAME_QUEST),
                i32::from(*stage),
                &ScriptContext::without_scripts(),
            )
            .expect("the start-game quest takes the stage");
        *stage += 1;
    }

    struct Outcome {
        released_at_tick: Option<u32>,
        arriving_at_the_release: usize,
        limit_warnings: Vec<String>,
    }

    /// Ends the attach pass, begins the new game, then raises a quest event before every tick:
    /// the tick the scripts are released at, how many events were arriving then, and the
    /// warnings about the limit up to eight ticks after it.
    fn begin_and_keep_raising_events(mut link: Linked, pass_gave_up: bool) -> Outcome {
        assert!(
            tick_until(&mut link, TICK, 400, |link| link.quests_ready()),
            "the pass never ended"
        );
        assert_eq!(link.quest_pass.gave_up(), pass_gave_up);
        begin(&mut link);
        let logs = SharedBuffer::default();
        let guard = logs.capture("openfo4::papyrus=warn");

        let mut stage = FIRST_STAGE;
        let mut released_at_tick = None;
        let mut arriving_at_the_release = 0;
        for tick in 1..=(3.0 * INIT_PATIENCE / TICK) as u32 {
            raise_an_event(&mut link, &mut stage);
            arriving_at_the_release = arriving(&link);
            link.tick_with_budget(TICK, &mut InstructionBudget::new(100_000));
            if link.link.is_released() {
                released_at_tick = Some(tick);
                break;
            }
        }
        for _ in 0..8 {
            raise_an_event(&mut link, &mut stage);
            link.tick_with_budget(TICK, &mut InstructionBudget::new(100_000));
        }
        drop(guard);
        Outcome {
            released_at_tick,
            arriving_at_the_release,
            limit_warnings: logs
                .drain()
                .lines()
                .filter(|line| line.contains("still arriving"))
                .map(str::to_owned)
                .collect(),
        }
    }

    fn assert_released_at_the_limit_with_one_warning(outcome: &Outcome) {
        assert_eq!(
            outcome.released_at_tick,
            Some((INIT_PATIENCE / TICK) as u32),
            "the release did not come at the patience after the begin"
        );
        assert!(outcome.arriving_at_the_release > 0);
        assert_eq!(
            outcome.limit_warnings.len(),
            1,
            "{:?}",
            outcome.limit_warnings
        );
        let counted = format!(
            "{} quest events were still arriving",
            outcome.arriving_at_the_release
        );
        assert!(
            outcome.limit_warnings[0].contains(&counted),
            "{}",
            outcome.limit_warnings[0]
        );
    }

    #[test]
    fn events_that_keep_arriving_after_a_give_up_do_not_hold_the_release_past_the_patience() {
        let link = linked_with(initialiser(NEVER_ENDS));

        let outcome = begin_and_keep_raising_events(link, true);

        assert_released_at_the_limit_with_one_warning(&outcome);
    }

    #[test]
    fn events_that_keep_arriving_after_a_normal_end_do_not_hold_the_release_past_the_patience() {
        let link = linked_with(initialiser(TICK));

        let outcome = begin_and_keep_raising_events(link, false);

        assert_released_at_the_limit_with_one_warning(&outcome);
    }

    /// A quest script that sleeps for a hundred seconds in short waits, each wake needing a run.
    fn waking_often() -> ObjectBuilder {
        let mut on_init = func("OnInit");
        for _ in 0..400 {
            on_init = wait(on_init, TICK);
        }
        script("Initialiser").parent("Quest").function(on_init)
    }

    #[test]
    fn an_attach_pass_whose_frames_are_all_spent_before_it_still_ends_and_the_scripts_are_released()
    {
        let mut link = linked_with(initialiser(TICK));
        let mut pending = true;

        for _ in 0..(2.0 * INIT_PATIENCE / TICK) as u32 {
            tick_in_a_spent_frame(&mut link, TICK);
            begin_when_ready(
                &mut pending,
                &mut link.link,
                link.vm.as_ref(),
                &mut link.sim,
            );
        }

        assert!(
            link.quests_ready(),
            "the attach pass got no step in frames spent before it"
        );
        assert!(!pending, "the new game never began");
        assert!(link.link.is_released(), "the scripts were never released");
    }

    #[test]
    fn a_released_link_gives_a_frame_spent_before_the_run_no_budget_of_its_own() {
        let mut link = linked_with(waking_often());
        assert!(
            tick_until(&mut link, TICK, 400, |link| link.quests_ready()),
            "the pass never ended"
        );
        begin(&mut link);
        assert!(
            tick_until(&mut link, TICK, 400, |link| link.link.is_released()),
            "the scripts were never released"
        );
        let before = instructions_executed(&link);

        for _ in 0..40 {
            tick_in_a_spent_frame(&mut link, TICK);
        }

        assert_eq!(
            instructions_executed(&link),
            before,
            "a released link ran scripts in frames spent before the run"
        );
    }

    #[test]
    fn a_release_without_arriving_events_logs_no_warning_about_the_limit() {
        let mut link = linked_with(initialiser(TICK));
        assert!(
            tick_until(&mut link, TICK, 400, |link| link.quests_ready()),
            "the pass never ended"
        );
        begin(&mut link);
        let logs = SharedBuffer::default();
        let guard = logs.capture("openfo4::papyrus=warn");

        let released = tick_until(&mut link, TICK, 400, |link| link.link.is_released());
        drop(guard);

        assert!(released, "the scripts were never released");
        let logs = logs.drain();
        assert!(!logs.contains("still arriving"), "{logs}");
    }

    #[test]
    fn events_held_before_the_limit_are_served_after_the_release_at_the_limit() {
        let mut link = linked_over(
            base_types()
                .add(initialiser(TICK))
                .add(crossing_script("A", "ObjectReference")),
        );
        assert!(
            tick_until(&mut link, TICK, 400, |link| link.quests_ready()),
            "the pass never ended"
        );
        begin(&mut link);
        load(
            &mut link,
            &trigger_cell(&[("A", Vec3::ZERO, attached("A"))]),
        );
        let mut stage = FIRST_STAGE;
        let mut served = Vec::new();
        raise_an_event(&mut link, &mut stage);
        served.extend(link.tick_with_budget(TICK, &mut InstructionBudget::new(100_000)));
        link.detect_triggers(&player_at(Vec3::ZERO));

        for _ in 0..(3.0 * INIT_PATIENCE / TICK) as u32 {
            raise_an_event(&mut link, &mut stage);
            served.extend(link.tick_with_budget(TICK, &mut InstructionBudget::new(100_000)));
            if link.link.is_released() {
                break;
            }
        }
        served.extend(link.tick_with_budget(TICK, &mut InstructionBudget::new(100_000)));

        assert!(link.link.is_released(), "the scripts were never released");
        assert_eq!(texts_of(&served), ["A enter"]);
    }

    #[test]
    fn the_run_slice_is_the_links_budget_until_the_release_and_none_after() {
        let mut link = linked_with(initialiser(TICK));
        assert_eq!(link.link.run_slice(), Some(link.link.budget));
        assert!(
            tick_until(&mut link, TICK, 400, |link| link.quests_ready()),
            "the pass never ended"
        );
        begin(&mut link);
        assert!(
            tick_until(&mut link, TICK, 400, |link| link.link.is_released()),
            "the scripts were never released"
        );

        assert_eq!(link.link.run_slice(), None);
    }
}
