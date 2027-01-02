//! The script link with compiled test scripts and hand-built cells: what the engine is told to do
//! when scripted references stream, are activated and run.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use super::{Activation, EngineAction, ScriptLink, WaitStart, identity, player_form};
use crate::assets::db::scripts::{AttachedScript, EnableChild, EnableChildren, LinkedRef};
use crate::papyrus::opcode::Opcode;
use crate::papyrus::test_pex::{
    FunctionBuilder, ObjectBuilder, boolean, func, id, int, none, script, string,
};
use crate::papyrus::test_vm::{FunctionExt, Scripts};
use crate::papyrus::{Budget, HostIdentity, HostView, ScriptEffect, ScriptVm, SitState, VmStats};
use crate::papyrus::{InstructionBudget, PropertyInput};
use crate::random::test_support::ScriptedRandom;
use crate::rendering::animated_objects::{DoorState, MarkerReached};
use crate::rendering::world_streamer::{
    CellScripts, EnableIndex, EnableOverlay, ScriptCellEvent, ScriptPlacement,
};
use crate::sim::scenes::{SoundWaitEnd, SoundWaitToken};
use crate::sim::test_world::flat_world;
use crate::sim::{FrameTimes, FurniturePhase, PlayerFurniture, SimWorld};

#[test]
fn initial_load_script_link_preserves_pending() {
    use crate::rendering::voice_lines::tests::{OPEN, request};
    use crate::sim::scenes::LinePlayer;

    let mut link = ScriptLink::off(EnableOverlay::default());
    let token = link.line_waits_mut().play_line(request());
    link.sounds_cut();

    assert_eq!(
        link.line_waits_mut().take_line_ends(),
        [] as [(SoundWaitToken, SoundWaitEnd); 0]
    );
    let batch = link.line_waits_mut().take_batch(OPEN);
    assert_eq!(batch.starts.len(), 1);
    assert_eq!(batch.starts[0].token, token);
}

const SKELETON: &str = "0AB6AF:Fallout4.esm";
const FURNITURE: &str = "075039:Fallout4.esm";
const MARKER: &str = "0A77B4:Fallout4.esm";
const ROACH: &str = "09F3F1:Fallout4.esm";
const OPPOSITE: &str = "000AAA:Test.esm";
const LEVER: &str = "0A17A5:Fallout4.esm";

/// Prints what the scripts log under `filter` when dropped, so a run with `--nocapture` shows it.
/// The audio log capture owns the global tracing subscriber of the test process, so a test that
/// wants to see logs must not install one of its own.
#[must_use = "the logs are only captured while the value lives"]
struct PrintedLogs<Capture> {
    logs: crate::audio::test_support::SharedBuffer,
    _capture: Capture,
}

fn printed_logs(filter: &str) -> PrintedLogs<impl Sized> {
    let logs = crate::audio::test_support::SharedBuffer::default();
    let capture = logs.capture(filter);
    PrintedLogs {
        logs,
        _capture: capture,
    }
}

impl<Capture> Drop for PrintedLogs<Capture> {
    fn drop(&mut self) {
        print!("{}", self.logs.drain());
    }
}

/// A link with the machine the platform app would build from it.
struct Linked {
    link: ScriptLink,
    vm: Option<ScriptVm>,
    line_failure_log: crate::rendering::voice_lines::LineFailureLog,
    /// The sounds the scripts start.
    sounds: crate::papyrus::test_vm::FakeSounds,
    /// The simulation the scripts' quest natives reach; it knows no quest until a test installs
    /// some.
    sim: SimWorld,
}

/// A link whose new game has begun: everything the engine raises reaches the scripts.
fn started(link: ScriptLink) -> Linked {
    let mut linked = closed(link);
    linked.link.gate = super::Gate::Released;
    linked
}

/// A link whose new game has not begun, as the engine builds it.
fn closed(mut link: ScriptLink) -> Linked {
    let vm = link.take_setup().map(super::ScriptSetup::start);
    Linked {
        link,
        vm,
        line_failure_log: crate::rendering::voice_lines::LineFailureLog::default(),
        sounds: crate::papyrus::test_vm::FakeSounds::default(),
        sim: flat_world(),
    }
}

/// The quest system of the converted install after the new game began, built and begun as the
/// engine does: the catalog installed, the quest and alias scripts attached, their variables
/// read by the quest conditions.
pub(crate) fn installed_new_game_world() -> SimWorld {
    installed_new_game(false).link.sim
}

/// The session the game has once the new game began: the link of the quest scripts and stage
/// fragments with the quests ready and begun, and, with `persistent`, the persistent references
/// read and attached (the start-up queue has run empty).
fn installed_new_game(persistent: bool) -> quest_read_ahead::InstalledQuests {
    let mut session = quest_read_ahead::installed_quests_reading(persistent);
    let mut frames = 0_u32;
    while !session.link.quests_ready() {
        session.link.tick(0.016);
        frames += 1;
        assert!(frames < 200_000, "the quests never get ready");
    }
    let link = &mut session.link;
    link.sim.set_quest_script_events(true);
    let mut pending = true;
    crate::rendering::new_game::begin_when_ready(
        &mut pending,
        &mut link.link,
        link.vm.as_ref(),
        &mut link.sim,
    );
    assert!(!pending, "the new game did not begin");
    run_until_idle(&mut session.link);
    session
}

impl Linked {
    fn tick_with_budget(&mut self, dt: f32, budget: &mut dyn Budget) -> Vec<EngineAction> {
        self.tick_with_own_run_budget(dt, budget, None)
    }

    fn tick_with_own_run_budget(
        &mut self,
        dt: f32,
        budget: &mut dyn Budget,
        own_run_budget: Option<Duration>,
    ) -> Vec<EngineAction> {
        let actions = self.link.tick_with_budget(
            self.vm.as_mut(),
            dt,
            budget,
            own_run_budget,
            &mut self.sim,
            &mut self.sounds,
        );
        self.drive_lines(dt);
        actions
    }

    /// A frame whose script work began at `started`.
    fn tick_from(&mut self, dt: f32, started: std::time::Instant) -> Vec<EngineAction> {
        let actions = self.link.tick(
            self.vm.as_mut(),
            dt,
            started,
            &mut self.sim,
            &mut self.sounds,
        );
        self.drive_lines(dt);
        actions
    }

    fn tick(&mut self, dt: f32) -> Vec<EngineAction> {
        let actions = self.link.tick(
            self.vm.as_mut(),
            dt,
            std::time::Instant::now(),
            &mut self.sim,
            &mut self.sounds,
        );
        self.drive_lines(dt);
        actions
    }

    fn drive_lines(&mut self, dt: f32) {
        use crate::game_flow::Phase;
        use crate::rendering::voice_lines::{drive_line_frame, line_frame};

        let frame = line_frame(Phase::InGame, self.link.is_released(), false, dt);
        drive_line_frame::<kira::DefaultBackend>(
            self.link.line_waits_mut(),
            frame,
            None,
            None,
            None,
            &mut self.line_failure_log,
        );
    }

    fn stats(&self) -> Option<VmStats> {
        self.vm.as_ref().map(ScriptVm::stats)
    }
}

impl std::ops::Deref for Linked {
    type Target = ScriptLink;

    fn deref(&self) -> &ScriptLink {
        &self.link
    }
}

impl std::ops::DerefMut for Linked {
    fn deref_mut(&mut self) -> &mut ScriptLink {
        &mut self.link
    }
}

fn link_with(scripts: Scripts) -> Linked {
    started(ScriptLink::new(
        scripts.source(),
        Box::new(ScriptedRandom::silent()),
        enables(),
        Duration::from_millis(1),
    ))
}

fn run(link: &mut Linked) -> Vec<EngineAction> {
    link.tick_with_budget(0.0, &mut InstructionBudget::new(100_000))
}

fn message(text: &str) -> EngineAction {
    EngineAction::Message(text.to_owned())
}

/// `Debug.Notification(text)`, which comes back as a HUD line.
fn notify(f: FunctionBuilder, text: &str) -> FunctionBuilder {
    f.global_call("Debug", "Notification", "::nonevar", vec![string(text)])
}

fn base_types() -> Scripts {
    Scripts::with_base_types()
}

fn placement(key: &str, initially_enabled: bool) -> ScriptPlacement {
    ScriptPlacement {
        key: key.to_owned(),
        native_type: "ObjectReference",
        initially_enabled,
        activated: true,
        base: None,
    }
}

/// A reference the player takes or grabs rather than activates (an item, a movable static).
fn taken_placement(key: &str) -> ScriptPlacement {
    ScriptPlacement {
        activated: false,
        ..placement(key, true)
    }
}

fn attached(name: &str) -> AttachedScript {
    AttachedScript {
        name: name.to_owned(),
        properties: Vec::<PropertyInput>::new(),
    }
}

/// A cell of enabled references; `scripted` names the script each scripted reference carries.
fn cell(keys: &[&str], scripted: &[(&str, &str)]) -> Arc<CellScripts> {
    Arc::new(CellScripts {
        placements: keys.iter().map(|key| placement(key, true)).collect(),
        scripts: scripted
            .iter()
            .map(|(key, name)| ((*key).to_owned(), vec![attached(name)]))
            .collect(),
        ..CellScripts::default()
    })
}

/// The cell loads, built with the enable state scripts set by now, as a cell worker reads it.
fn load(link: &mut Linked, cell: &Arc<CellScripts>) -> Vec<String> {
    let read = Arc::new(CellScripts {
        placements: cell.placements.clone(),
        scripts: cell.scripts.clone(),
        linked: cell.linked.clone(),
        enable_state: link.world.enable_snapshot(),
        triggers: cell.triggers.clone(),
    });
    link.apply_cell_events(vec![ScriptCellEvent::Loaded(read)])
}

/// Reports every lifecycle event it gets as a HUD line.
fn lifecycle() -> ObjectBuilder {
    let mut builder = script("Lifecycle").parent("ObjectReference");
    for event in [
        "OnInit",
        "OnCellAttach",
        "OnLoad",
        "OnUnload",
        "OnCellDetach",
    ] {
        builder = builder.function(notify(func(event), event));
    }
    builder
}

#[test]
fn a_streamed_in_reference_runs_oninit_then_oncellattach_then_onload() {
    let mut link = link_with(base_types().add(lifecycle()));
    load(&mut link, &cell(&["R"], &[("R", "Lifecycle")]));

    assert_eq!(
        run(&mut link),
        [
            message("OnInit"),
            message("OnCellAttach"),
            message("OnLoad")
        ]
    );
}

#[test]
fn a_fade_and_a_forced_weather_come_back_as_engine_actions_in_the_order_of_the_calls() {
    use crate::papyrus::test_pex::float;
    use crate::papyrus::{FadeColour, PropertyValue, ScreenFadeRequest};
    const CLEAR: &str = "02B52A:Fallout4.esm";
    let sky = script("Sky")
        .parent("ObjectReference")
        .variable("::TheWeather_var", "Weather", none())
        .auto_property("TheWeather", "Weather", "::TheWeather_var")
        .function(
            func("OnInit")
                .global_call(
                    "Game",
                    "FadeOutGame",
                    "::nonevar",
                    vec![
                        boolean(true),
                        boolean(false),
                        float(1.0),
                        float(2.0),
                        boolean(true),
                    ],
                )
                .method(
                    "ForceActive",
                    id("::TheWeather_var"),
                    "::nonevar",
                    vec![boolean(true)],
                ),
        );
    let mut link = link_with(base_types().add(sky));
    let mut sky_cell = cell(&["R"], &[]);
    Arc::get_mut(&mut sky_cell).unwrap().scripts.insert(
        "R".to_owned(),
        vec![AttachedScript {
            name: "Sky".to_owned(),
            properties: vec![PropertyInput {
                name: "TheWeather".to_owned(),
                value: PropertyValue::Object {
                    form: CLEAR.to_owned(),
                    alias: None,
                },
            }],
        }],
    );
    load(&mut link, &sky_cell);

    let actions = run(&mut link);

    assert_eq!(
        actions,
        [
            EngineAction::FadeScreen(ScreenFadeRequest {
                fading_out: true,
                colour: FadeColour::White,
                delay_seconds: 1.0,
                duration_seconds: 2.0,
                stay_faded: true,
            }),
            EngineAction::ForceWeather {
                weather: CLEAR.to_owned(),
                hold: true
            },
        ]
    );
}

#[test]
fn a_reference_that_streams_out_and_back_keeps_its_scripts_without_a_second_oninit() {
    let mut link = link_with(base_types().add(lifecycle()));
    let cell = cell(&["R"], &[("R", "Lifecycle")]);
    load(&mut link, &cell);
    run(&mut link);

    link.apply_cell_events(vec![ScriptCellEvent::Unloaded(Arc::clone(&cell))]);
    let unloaded = run(&mut link);
    link.apply_cell_events(vec![ScriptCellEvent::Loaded(Arc::clone(&cell))]);
    let reloaded = run(&mut link);

    assert_eq!(unloaded, [message("OnUnload"), message("OnCellDetach")]);
    assert_eq!(reloaded, [message("OnCellAttach"), message("OnLoad")]);
    assert_eq!(link.stats().unwrap().instances, 1);
}

#[test]
fn a_teardown_of_every_cell_unloads_the_scripted_references() {
    let mut link = link_with(base_types().add(lifecycle()));
    load(&mut link, &cell(&["R"], &[("R", "Lifecycle")]));
    run(&mut link);

    link.apply_cell_events(vec![ScriptCellEvent::Cleared]);

    assert_eq!(
        run(&mut link),
        [message("OnUnload"), message("OnCellDetach")]
    );
}

#[test]
fn a_disabled_reference_gets_its_oninit_but_no_onload() {
    let mut link = link_with(base_types().add(lifecycle()));
    let cell = Arc::new(CellScripts {
        placements: vec![placement("R", false)],
        scripts: HashMap::from([("R".to_owned(), vec![attached("Lifecycle")])]),
        ..CellScripts::default()
    });
    load(&mut link, &cell);

    assert_eq!(run(&mut link), [message("OnInit")]);
}

#[test]
fn a_script_is_read_only_when_a_reference_carrying_it_is_first_attached_and_only_once() {
    let requests = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = Arc::clone(&requests);
    let files = base_types().add(lifecycle()).source();
    let mut link = started(ScriptLink::new(
        move |name: &str| {
            seen.lock().unwrap().push(name.to_owned());
            files(name)
        },
        Box::new(ScriptedRandom::silent()),
        enables(),
        Duration::from_millis(1),
    ));
    let lifecycle_reads = || {
        requests
            .lock()
            .unwrap()
            .iter()
            .filter(|name| name.eq_ignore_ascii_case("Lifecycle"))
            .count()
    };

    assert_eq!(lifecycle_reads(), 0);
    load(
        &mut link,
        &cell(&["A", "B"], &[("A", "Lifecycle"), ("B", "Lifecycle")]),
    );
    run(&mut link);
    assert_eq!(lifecycle_reads(), 1);
}

#[test]
fn a_missing_compiled_script_leaves_the_other_scripts_of_the_reference_running() {
    let mut link = link_with(base_types().add(lifecycle()));
    let cell = Arc::new(CellScripts {
        placements: vec![placement("R", true)],
        scripts: HashMap::from([(
            "R".to_owned(),
            vec![attached("NoSuchScript"), attached("Lifecycle")],
        )]),
        ..CellScripts::default()
    });
    load(&mut link, &cell);

    assert_eq!(
        run(&mut link),
        [
            message("OnInit"),
            message("OnCellAttach"),
            message("OnLoad")
        ]
    );
    assert_eq!(link.stats().unwrap().instances, 1);
}

/// Says whether the player activated it.
fn activation_reporter() -> ObjectBuilder {
    script("Reporter").parent("ObjectReference").function(
        func("OnActivate")
            .param("akActionRef", "ObjectReference")
            .local("::player", "Actor")
            .local("::is_player", "Bool")
            .global_call("Game", "GetPlayer", "::player", vec![])
            .op(
                Opcode::CmpEq,
                [id("::is_player"), id("akActionRef"), id("::player")],
            )
            .op(Opcode::JmpF, [id("::is_player"), int(3)])
            .global_call(
                "Debug",
                "Notification",
                "::nonevar",
                vec![string("by the player")],
            )
            .op(Opcode::Jmp, [int(2)])
            .global_call(
                "Debug",
                "Notification",
                "::nonevar",
                vec![string("by someone else")],
            ),
    )
}

#[test]
fn activation_tells_the_scripts_with_the_player_as_the_activator() {
    let mut link = link_with(base_types().add(activation_reporter()));
    load(&mut link, &cell(&["R"], &[("R", "Reporter")]));
    run(&mut link);

    let outcome = link.activate("R", Some(&player_form().identity));

    assert_eq!(outcome, Activation::Default);
    assert_eq!(run(&mut link), [message("by the player")]);
}

/// The shape of `Vault111LeverScript`: blocks its own activation on init, reacts on activate.
fn lever() -> ObjectBuilder {
    script("Lever")
        .parent("ObjectReference")
        .function(func("OnInit").method(
            "BlockActivation",
            id("self"),
            "::nonevar",
            vec![boolean(true), boolean(false)],
        ))
        .function(notify(
            func("OnActivate").param("akActionRef", "ObjectReference"),
            "lever pulled",
        ))
}

#[test]
fn a_blocked_reference_skips_the_default_action_but_its_scripts_still_hear_of_it() {
    let mut link = link_with(base_types().add(lever()));
    load(&mut link, &cell(&[LEVER], &[(LEVER, "Lever")]));
    run(&mut link);

    let outcome = link.activate(LEVER, Some(&player_form().identity));

    assert_eq!(outcome, Activation::Blocked);
    assert_eq!(run(&mut link), [message("lever pulled")]);
    assert!(
        link.is_scripted_target(LEVER),
        "a blocked reference stays aimable"
    );
    assert!(link.shows_prompt(LEVER));
}

#[test]
fn a_script_activation_with_default_processing_only_ignores_the_block_and_tells_no_script() {
    let mut link = link_with(base_types().add(lever()));
    load(&mut link, &cell(&[LEVER], &[(LEVER, "Lever")]));
    run(&mut link);
    let activate = |default_processing_only| ScriptEffect::Activate {
        target: HostIdentity {
            host_id: None,
            key: LEVER.to_owned(),
        },
        activator: Some(player_form().identity),
        default_processing_only,
    };

    let default_only = link.apply(vec![activate(true)]);
    let default_only_heard = run(&mut link);
    let plain = link.apply(vec![activate(false)]);
    let plain_heard = run(&mut link);

    assert_eq!(
        default_only,
        [EngineAction::DefaultActivation {
            key: LEVER.to_owned(),
            activator: Some(player_form().identity.key),
        }]
    );
    assert_eq!(default_only_heard, []);
    assert_eq!(plain, []);
    assert_eq!(plain_heard, [message("lever pulled")]);
}

#[test]
fn a_destroyed_reference_is_no_target_and_hears_nothing() {
    let destroyer = script("Destroyer")
        .parent("ObjectReference")
        .function(func("OnInit").method(
            "SetDestroyed",
            id("self"),
            "::nonevar",
            vec![boolean(true)],
        ))
        .function(notify(
            func("OnActivate").param("akActionRef", "ObjectReference"),
            "activated",
        ));
    let mut link = link_with(base_types().add(destroyer));
    load(&mut link, &cell(&["R"], &[("R", "Destroyer")]));
    run(&mut link);

    assert!(!link.is_scripted_target("R"));
    assert_eq!(
        link.activate("R", Some(&player_form().identity)),
        Activation::Inert
    );
    assert_eq!(run(&mut link), []);
}

/// Says who opened the door (the player or not) and whether anyone closed it.
fn door_reporter() -> ObjectBuilder {
    script("DoorReporter")
        .parent("ObjectReference")
        .function(
            func("OnOpen")
                .param("akActionRef", "ObjectReference")
                .local("::player", "Actor")
                .local("::is_player", "Bool")
                .global_call("Game", "GetPlayer", "::player", vec![])
                .op(
                    Opcode::CmpEq,
                    [id("::is_player"), id("akActionRef"), id("::player")],
                )
                .op(Opcode::JmpF, [id("::is_player"), int(3)])
                .global_call(
                    "Debug",
                    "Notification",
                    "::nonevar",
                    vec![string("opened by the player")],
                )
                .op(Opcode::Jmp, [int(2)])
                .global_call(
                    "Debug",
                    "Notification",
                    "::nonevar",
                    vec![string("opened by someone else")],
                ),
        )
        .function(
            func("OnClose")
                .param("akActionRef", "ObjectReference")
                .local("::nobody", "Bool")
                .op(Opcode::CmpEq, [id("::nobody"), id("akActionRef"), none()])
                .op(Opcode::JmpF, [id("::nobody"), int(3)])
                .global_call(
                    "Debug",
                    "Notification",
                    "::nonevar",
                    vec![string("closed by nobody")],
                )
                .op(Opcode::Jmp, [int(2)])
                .global_call(
                    "Debug",
                    "Notification",
                    "::nonevar",
                    vec![string("closed by someone")],
                ),
        )
}

fn door_link() -> Linked {
    let mut link = link_with(base_types().add(door_reporter()));
    load(&mut link, &cell(&["D"], &[("D", "DoorReporter")]));
    run(&mut link);
    link
}

#[test]
fn a_door_that_finished_opening_tells_its_scripts_who_opened_it_and_closing_tells_them_too() {
    let mut link = door_link();
    let player = player_form().identity.key.clone();

    link.door_settled("D", DoorState::Open, Some(player.clone()));
    let opened = run(&mut link);
    link.door_settled("D", DoorState::Closed, None);
    let closed_by_nobody = run(&mut link);
    link.door_settled("D", DoorState::Closed, Some(player));
    let closed_by_someone = run(&mut link);

    assert_eq!(opened, [message("opened by the player")]);
    assert_eq!(closed_by_nobody, [message("closed by nobody")]);
    assert_eq!(closed_by_someone, [message("closed by someone")]);
}

#[test]
fn a_door_still_in_motion_sends_no_event() {
    let mut link = door_link();

    link.door_settled("D", DoorState::Opening, None);
    link.door_settled("D", DoorState::Closing, None);

    assert_eq!(run(&mut link), []);
}

#[test]
fn a_door_disabled_while_it_moved_hears_nothing_when_it_settles() {
    let mut link = door_link();

    link.world.set_enabled("D", false);
    link.door_settled("D", DoorState::Open, None);

    assert_eq!(run(&mut link), []);
}

#[test]
fn a_door_without_a_handler_for_the_event_and_a_reference_without_scripts_get_none() {
    let mut link = link_with(base_types().add(lever()));
    load(&mut link, &cell(&["D", "PLAIN"], &[("D", "Lever")]));
    run(&mut link);

    link.door_settled("D", DoorState::Open, None);
    link.door_settled("PLAIN", DoorState::Closed, None);

    assert_eq!(run(&mut link), []);
}

#[test]
fn a_destroyed_door_hears_nothing_when_it_settles() {
    let destroyed_door = script("DestroyedDoor")
        .parent("ObjectReference")
        .function(func("OnInit").method(
            "SetDestroyed",
            id("self"),
            "::nonevar",
            vec![boolean(true)],
        ))
        .function(notify(
            func("OnOpen").param("akActionRef", "ObjectReference"),
            "opened",
        ));
    let mut link = link_with(base_types().add(destroyed_door));
    load(&mut link, &cell(&["D"], &[("D", "DestroyedDoor")]));
    run(&mut link);

    link.door_settled("D", DoorState::Open, None);

    assert_eq!(run(&mut link), []);
}

#[test]
fn a_reference_that_is_not_loaded_hears_nothing_when_it_settles() {
    let mut link = door_link();

    link.door_settled("GONE", DoorState::Open, None);

    assert_eq!(run(&mut link), []);
}

#[test]
fn a_link_with_scripts_off_queues_no_event_when_a_door_settles() {
    let mut link = ScriptLink::off(EnableOverlay::default());

    link.door_settled("D", DoorState::Open, Some("player".to_owned()));

    assert!(link.queue.is_empty());
}

#[test]
#[ignore = "pins an assumption: the scripts of a reference whose cell unloaded still take the queued event; the game's behaviour is not documented"]
fn a_door_whose_cell_unloaded_before_the_event_was_served_hears_nothing() {
    let cell = cell(&["D"], &[("D", "DoorReporter")]);
    let mut link = link_with(base_types().add(door_reporter()));
    load(&mut link, &cell);
    run(&mut link);

    link.door_settled("D", DoorState::Open, None);
    link.apply_cell_events(vec![ScriptCellEvent::Unloaded(Arc::clone(&cell))]);

    assert_eq!(run(&mut link), []);
}

#[test]
fn every_script_attached_to_a_door_hears_it_open() {
    let second_reporter = script("SecondDoorReporter")
        .parent("ObjectReference")
        .function(notify(
            func("OnOpen").param("akActionRef", "ObjectReference"),
            "second heard open",
        ));
    let mut link = link_with(base_types().add(door_reporter()).add(second_reporter));
    let cell = Arc::new(CellScripts {
        placements: vec![placement("D", true)],
        scripts: HashMap::from([(
            "D".to_owned(),
            vec![attached("DoorReporter"), attached("SecondDoorReporter")],
        )]),
        ..CellScripts::default()
    });
    load(&mut link, &cell);
    run(&mut link);

    link.door_settled("D", DoorState::Open, None);

    assert_eq!(
        run(&mut link),
        [
            message("opened by someone else"),
            message("second heard open")
        ]
    );
}

/// The shape of `V111PipboySkeletonScript`: the player, out of combat, activates the linked
/// reference as the player, and the skeleton enters a state that ignores activation and is
/// destroyed.
fn skeleton() -> ObjectBuilder {
    script("V111PipboySkeletonScript")
        .parent("ObjectReference")
        .function(
            func("OnActivate")
                .param("akActionRef", "ObjectReference")
                .local("::player", "Actor")
                .local("::ok", "Bool")
                .local("::fighting", "Bool")
                .local("::linked", "ObjectReference")
                .global_call("Game", "GetPlayer", "::player", vec![])
                .op(
                    Opcode::CmpEq,
                    [id("::ok"), id("akActionRef"), id("::player")],
                )
                .op(Opcode::JmpF, [id("::ok"), int(7)])
                .method("IsInCombat", id("::player"), "::fighting", vec![])
                .op(Opcode::JmpT, [id("::fighting"), int(5)])
                .method(
                    "GotoState",
                    id("self"),
                    "::nonevar",
                    vec![string("hasbeentriggered")],
                )
                .method("GetLinkedRef", id("self"), "::linked", vec![none()])
                .method(
                    "Activate",
                    id("::linked"),
                    "::nonevar",
                    vec![id("::player"), boolean(false)],
                )
                .method("SetDestroyed", id("self"), "::nonevar", vec![boolean(true)]),
        )
        .state(
            "hasbeentriggered",
            [func("OnActivate").param("akActionRef", "ObjectReference")],
        )
}

/// The shape of `MQ102PipboyTakeFurnitureScript`: the player, out of combat, disables the
/// linked reference.
fn pipboy_furniture() -> ObjectBuilder {
    script("MQ102PipboyTakeFurnitureScript")
        .parent("ObjectReference")
        .function(
            func("OnActivate")
                .param("akActionRef", "ObjectReference")
                .local("::player", "Actor")
                .local("::ok", "Bool")
                .local("::fighting", "Bool")
                .local("::linked", "ObjectReference")
                .global_call("Game", "GetPlayer", "::player", vec![])
                .op(
                    Opcode::CmpEq,
                    [id("::ok"), id("akActionRef"), id("::player")],
                )
                .op(Opcode::JmpF, [id("::ok"), int(5)])
                .method("IsInCombat", id("::player"), "::fighting", vec![])
                .op(Opcode::JmpT, [id("::fighting"), int(3)])
                .method("GetLinkedRef", id("self"), "::linked", vec![none()])
                .method("Disable", id("::linked"), "::nonevar", vec![boolean(false)]),
        )
}

fn link(target: &str) -> Vec<LinkedRef> {
    vec![LinkedRef {
        keyword: None,
        target: target.to_owned(),
        target_object_type: Some("PlacedObjectBinaryOverlay".to_owned()),
    }]
}

/// The Pip-Boy corner of `Vault111Cryo`: the skeleton linked to the furniture, the furniture linked to
/// the enable marker, which is the enable parent of a roach and of an opposite child.
fn pipboy_corner() -> Arc<CellScripts> {
    Arc::new(CellScripts {
        placements: vec![
            placement(SKELETON, true),
            placement(FURNITURE, true),
            placement(MARKER, true),
            placement(ROACH, true),
            placement(OPPOSITE, false),
        ],
        scripts: HashMap::from([
            (
                SKELETON.to_owned(),
                vec![attached("V111PipboySkeletonScript")],
            ),
            (
                FURNITURE.to_owned(),
                vec![attached("MQ102PipboyTakeFurnitureScript")],
            ),
        ]),
        linked: HashMap::from([
            (SKELETON.to_owned(), link(FURNITURE)),
            (FURNITURE.to_owned(), link(MARKER)),
        ]),
        ..CellScripts::default()
    })
}

/// The enable-parent index of the Pip-Boy corner, read: the marker is the enable parent of a
/// roach and of an opposite child.
fn corner_index() -> EnableIndex {
    let children = EnableChildren::from_iter([
        (
            MARKER.to_owned(),
            EnableChild {
                child: ROACH.to_owned(),
                opposite: false,
            },
        ),
        (
            MARKER.to_owned(),
            EnableChild {
                child: OPPOSITE.to_owned(),
                opposite: true,
            },
        ),
    ]);
    Arc::new(OnceLock::from(children))
}

/// A fresh enable overlay and the corner's enable-parent index.
fn enables() -> (EnableOverlay, EnableIndex) {
    (EnableOverlay::default(), corner_index())
}

fn corner_link() -> Linked {
    let mut link = link_with(base_types().add(skeleton()).add(pipboy_furniture()));
    load(&mut link, &pipboy_corner());
    run(&mut link);
    link
}

#[test]
fn activating_the_skeleton_activates_the_furniture_which_disables_the_marker_and_its_children() {
    let mut link = corner_link();

    let first = link.activate(SKELETON, Some(&player_form().identity));
    let skeleton_ran = run(&mut link);
    let furniture_ran = run(&mut link);

    assert_eq!(first, Activation::Default);
    assert_eq!(
        skeleton_ran,
        [EngineAction::DefaultActivation {
            key: FURNITURE.to_owned(),
            activator: Some(player_form().identity.key.clone()),
        }]
    );
    assert_eq!(
        furniture_ran,
        [
            EngineAction::Hide(MARKER.to_owned()),
            EngineAction::Hide(ROACH.to_owned()),
            EngineAction::Show(OPPOSITE.to_owned()),
        ]
    );
    assert_eq!(link.stats().unwrap().errors, 0);
}

#[test]
fn a_disable_made_before_the_enable_parent_index_is_read_reaches_the_children_once_it_is() {
    let index = EnableIndex::default();
    let mut link = started(ScriptLink::new(
        base_types()
            .add(skeleton())
            .add(pipboy_furniture())
            .source(),
        Box::new(ScriptedRandom::silent()),
        (EnableOverlay::default(), Arc::clone(&index)),
        Duration::from_millis(1),
    ));
    load(&mut link, &pipboy_corner());
    run(&mut link);
    link.activate(SKELETON, Some(&player_form().identity));
    run(&mut link);

    let before = run(&mut link);
    let filled = corner_index().get().cloned().unwrap();
    index.set(filled).unwrap();
    let after = run(&mut link);

    assert_eq!(before, [EngineAction::Hide(MARKER.to_owned())]);
    assert_eq!(
        after,
        [
            EngineAction::Hide(ROACH.to_owned()),
            EngineAction::Show(OPPOSITE.to_owned()),
        ]
    );
}

#[test]
fn a_destroyed_or_disabled_reference_shows_no_prompt() {
    let mut link = corner_link();
    link.activate(SKELETON, Some(&player_form().identity));
    run(&mut link);
    run(&mut link);

    assert!(!link.shows_prompt(SKELETON), "destroyed");
    assert!(!link.shows_prompt(MARKER), "disabled");
    assert!(link.shows_prompt(FURNITURE));
}

#[test]
fn the_second_activation_of_the_skeleton_does_nothing() {
    let mut link = corner_link();
    link.activate(SKELETON, Some(&player_form().identity));
    run(&mut link);
    run(&mut link);

    assert!(!link.is_scripted_target(SKELETON));
    assert_eq!(
        link.activate(SKELETON, Some(&player_form().identity)),
        Activation::Inert
    );
    assert_eq!(run(&mut link), []);
}

#[test]
fn someone_other_than_the_player_activating_the_skeleton_changes_nothing() {
    let mut link = corner_link();
    let npc = super::identity("NPC");

    link.activate(SKELETON, Some(&npc));

    assert_eq!(run(&mut link), []);
    assert!(link.is_scripted_target(SKELETON));
}

#[test]
fn a_disable_lasts_the_session_and_a_cell_loaded_before_it_comes_back_with_the_references_to_hide()
{
    let overlay = EnableOverlay::default();
    let mut link = started(ScriptLink::new(
        base_types()
            .add(skeleton())
            .add(pipboy_furniture())
            .source(),
        Box::new(ScriptedRandom::silent()),
        (overlay.clone(), corner_index()),
        Duration::from_millis(1),
    ));
    let corner = pipboy_corner();
    load(&mut link, &corner);
    run(&mut link);
    link.activate(SKELETON, Some(&player_form().identity));
    run(&mut link);
    run(&mut link);

    link.apply_cell_events(vec![ScriptCellEvent::Unloaded(Arc::clone(&corner))]);
    // The cell was read before the disable, so its load built them.
    let read_before_the_disable = Arc::clone(&corner);
    let stale = link.apply_cell_events(vec![ScriptCellEvent::Loaded(read_before_the_disable)]);

    let recorded = overlay.snapshot();
    assert_eq!(recorded.get(MARKER), Some(&false));
    assert_eq!(recorded.get(ROACH), Some(&false));
    assert_eq!(recorded.get(OPPOSITE), Some(&true));
    assert_eq!(stale, [MARKER.to_owned(), ROACH.to_owned()]);
    assert!(link.is_inert(MARKER) && link.is_inert(ROACH) && !link.is_inert(OPPOSITE));
}

#[test]
fn enabling_a_disabled_parent_enables_its_child_and_disables_its_opposite_child() {
    let enabler = script("Enabler")
        .parent("ObjectReference")
        .function(func("OnInit").method("Enable", id("self"), "::nonevar", vec![boolean(false)]));
    let mut link = link_with(base_types().add(enabler));
    let marker_cell = Arc::new(CellScripts {
        placements: vec![
            placement(MARKER, false),
            placement(ROACH, false),
            placement(OPPOSITE, true),
        ],
        scripts: HashMap::from([(MARKER.to_owned(), vec![attached("Enabler")])]),
        ..CellScripts::default()
    });
    load(&mut link, &marker_cell);

    assert_eq!(
        run(&mut link),
        [
            EngineAction::Show(MARKER.to_owned()),
            EngineAction::Show(ROACH.to_owned()),
            EngineAction::Hide(OPPOSITE.to_owned()),
        ]
    );
}

#[test]
fn without_script_data_nothing_attaches_and_activation_keeps_the_engine_default() {
    let mut link = started(ScriptLink::off(EnableOverlay::default()));
    load(&mut link, &cell(&["R"], &[("R", "Lifecycle")]));

    assert!(link.stats().is_none());
    assert!(!link.is_scripted_target("R"));
    assert_eq!(
        link.activate("R", Some(&player_form().identity)),
        Activation::Default
    );
    assert_eq!(run(&mut link), []);
}

/// The shape of `MQ102PistolTakeScript` on a placed item: reports its activation, and the move
/// into the player's inventory out of no container.
fn take_reporter() -> ObjectBuilder {
    script("TakeReporter")
        .parent("ObjectReference")
        .function(notify(
            func("OnActivate").param("akActionRef", "ObjectReference"),
            "activated",
        ))
        .function(
            func("OnContainerChanged")
                .param("akNewContainer", "ObjectReference")
                .param("akOldContainer", "ObjectReference")
                .local("::player", "Actor")
                .local("::to_player", "Bool")
                .local("::from_world", "Bool")
                .global_call("Game", "GetPlayer", "::player", vec![])
                .op(
                    Opcode::CmpEq,
                    [id("::to_player"), id("akNewContainer"), id("::player")],
                )
                .op(
                    Opcode::CmpEq,
                    [id("::from_world"), id("akOldContainer"), none()],
                )
                .op(Opcode::JmpF, [id("::to_player"), int(3)])
                .op(Opcode::JmpF, [id("::from_world"), int(2)])
                .global_call(
                    "Debug",
                    "Notification",
                    "::nonevar",
                    vec![string("taken by the player from the world")],
                ),
        )
}

fn item_link() -> Linked {
    let mut link = link_with(base_types().add(take_reporter()).add(lever()));
    let cell = Arc::new(CellScripts {
        placements: vec![taken_placement("PISTOL"), taken_placement("LOCKED")],
        scripts: HashMap::from([
            ("PISTOL".to_owned(), vec![attached("TakeReporter")]),
            ("LOCKED".to_owned(), vec![attached("Lever")]),
        ]),
        ..CellScripts::default()
    });
    load(&mut link, &cell);
    run(&mut link);
    link
}

#[test]
fn a_scripted_item_is_no_activation_target_but_a_scripted_activator_is() {
    let link = item_link();
    let corner = corner_link();

    assert!(!link.is_scripted_target("PISTOL"));
    assert!(corner.is_scripted_target(SKELETON));
}

#[test]
fn taking_a_scripted_item_sends_onactivate_then_oncontainerchanged_from_the_world_to_the_player() {
    let mut link = item_link();

    let outcome = link.activate("PISTOL", Some(&player_form().identity));
    link.taken("PISTOL", &player_form().identity);

    assert_eq!(outcome, Activation::Default);
    assert_eq!(
        run(&mut link),
        [
            message("activated"),
            message("taken by the player from the world")
        ]
    );
    assert_eq!(link.stats().unwrap().errors, 0);
}

#[test]
fn an_item_whose_scripts_block_activation_is_not_taken() {
    let mut link = item_link();

    assert_eq!(
        link.activate("LOCKED", Some(&player_form().identity)),
        Activation::Blocked
    );
}

#[test]
fn a_scripted_item_is_found_by_its_entity() {
    let link = item_link();

    assert_eq!(
        link.key_of(crate::sim::refr_entity_id("PISTOL")),
        Some("PISTOL")
    );
    assert_eq!(link.key_of(crate::sim::refr_entity_id("ELSEWHERE")), None);
}

const VAULT_111_CRYO: &str = "0016D8:Fallout4.esm";
/// The quest of `V111BedScript`'s `DialogueVault111` property.
const START_GAME_QUEST: &str = "01ED62:Fallout4.esm";
/// The stage `V111BedScript` asks `DialogueVault111` about.
const V111_BED_STAGE_ASKED: i32 = 200;

/// Every `ref` and `base` script of `Vault111Cryo` from the real database with the real compiled
/// scripts: `OnInit` and `OnLoad` run, then the player activates the Pip-Boy skeleton twice.
/// Prints the engine actions, the statistics, the unbound natives and the errors; asserts only
/// what the data predicts. Run with `OPENFO4_INSTALL_DIR=<install> cargo test --lib
/// real_install_pipboy_corner -- --ignored --nocapture`.
#[test]
#[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
fn real_install_pipboy_corner_runs_the_vault_111_cryo_scripts() {
    use crate::assets::db::test_support::installed_database;
    use crate::assets::{AssetRootEnv, resolve_asset_root};
    use crate::rendering::world_streamer::ScriptData;

    let _logs = printed_logs("openfo4::papyrus=info");
    let root = resolve_asset_root(
        &AssetRootEnv::from_process(),
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
    )
    .expect("set OPENFO4_INSTALL_DIR to a converted installation");
    let db = installed_database();
    let placed = db.get_placed_objects(VAULT_111_CRYO).unwrap();
    let data = ScriptData::new(&db, &root);
    data.load_enable_index(&db);
    let cell = data
        .cell(&db, placed.iter())
        .expect("the install has the script tables");
    let attachments: usize = cell.scripts.values().map(Vec::len).sum();
    println!(
        "cell {VAULT_111_CRYO}: {} references, {} scripted, {attachments} attachments",
        cell.placements.len(),
        cell.scripts.len()
    );
    let mut link = started(ScriptLink::new(
        Arc::clone(&data.prefetch),
        Box::new(crate::random::SplitMix64::new(1)),
        (EnableOverlay::default(), Arc::clone(&data.enable_index)),
        Duration::from_millis(1),
    ));
    link.sim = installed_new_game_world();
    let tick = |link: &mut Linked| {
        let mut actions = Vec::new();
        for _ in 0..4 {
            actions.extend(link.tick_with_budget(0.1, &mut InstructionBudget::new(1_000_000)));
        }
        actions
    };

    load(&mut link, &cell);
    let startup = tick(&mut link);
    println!("after OnInit and OnLoad: {} actions", startup.len());
    for action in &startup {
        println!("  {action:?}");
    }

    let first = link.activate(SKELETON, Some(&player_form().identity));
    let after_first = tick(&mut link);
    println!("first activation of {SKELETON}: {first:?}");
    for action in &after_first {
        println!("  {action:?}");
    }
    let second = link.activate(SKELETON, Some(&player_form().identity));
    let after_second = tick(&mut link);
    println!("second activation of {SKELETON}: {second:?}");
    for action in &after_second {
        println!("  {action:?}");
    }

    let stats = link.stats().unwrap();
    println!(
        "stats: {} instances, {} live stacks, {} instructions, {} errors",
        stats.instances, stats.stacks_alive, stats.instructions_executed, stats.errors
    );
    println!("unbound natives:");
    for (name, count) in &stats.unbound_natives {
        println!("  {name}: {count}");
    }

    assert!(after_first.contains(&EngineAction::DefaultActivation {
        key: FURNITURE.to_owned(),
        activator: Some(player_form().identity.key.clone()),
    }));
    assert!(after_first.contains(&EngineAction::Hide(MARKER.to_owned())));
    assert_eq!(second, Activation::Inert);
    assert_eq!(after_second, []);
    assert_eq!(stats.errors, 0, "{:?}", stats.errors_by_kind);
    let quest = crate::sim::QuestKey::new(START_GAME_QUEST);
    assert_eq!(
        link.sim.quest_is_running(&quest),
        Ok(true),
        "the quest the beds ask is a start-game quest"
    );
    assert_eq!(
        link.sim.quest_is_stage_done(&quest, V111_BED_STAGE_ASKED),
        Ok(false),
        "no stage is done at a new game, so the beds stay usable"
    );
}

fn quest_types() -> Scripts {
    base_types()
        .add(
            script("Quest")
                .parent("Form")
                .function(func("IsRunningUnbound").native().returns("Bool")),
        )
        .add(
            script("ReferenceAlias")
                .parent("ScriptObject")
                .function(func("GetReference").native().returns("ObjectReference")),
        )
}

fn object_property(name: &str, form: &str, alias: Option<i32>) -> PropertyInput {
    PropertyInput {
        name: name.to_owned(),
        value: crate::papyrus::PropertyValue::Object {
            form: form.to_owned(),
            alias,
        },
    }
}

/// An alias-typed property value (205 in the real data) carries the quest's form key and an alias
/// id. It must not make the quest an alias for a later `Quest` property of the same quest.
#[test]
fn an_alias_property_does_not_change_what_its_quest_is_to_other_scripts() {
    let holder = script("AliasHolder")
        .parent("ObjectReference")
        .variable("::Al_var", "ReferenceAlias", none())
        .auto_property("Al", "ReferenceAlias", "::Al_var");
    let user = script("QuestUser")
        .parent("ObjectReference")
        .variable("::Q_var", "Quest", none())
        .auto_property("Q", "Quest", "::Q_var")
        .function(func("OnInit").local("running", "Bool").method(
            "IsRunningUnbound",
            id("::Q_var"),
            "running",
            vec![],
        ));
    let mut link = link_with(quest_types().add(holder).add(user));
    let cell = Arc::new(CellScripts {
        placements: vec![placement("A", true), placement("B", true)],
        scripts: HashMap::from([
            (
                "A".to_owned(),
                vec![AttachedScript {
                    name: "AliasHolder".to_owned(),
                    properties: vec![object_property("Al", "QUEST", Some(3))],
                }],
            ),
            (
                "B".to_owned(),
                vec![AttachedScript {
                    name: "QuestUser".to_owned(),
                    properties: vec![object_property("Q", "QUEST", None)],
                }],
            ),
        ]),
        ..CellScripts::default()
    });
    load(&mut link, &cell);
    run(&mut link);

    let stats = link.stats().unwrap();
    assert_eq!(
        stats.unbound_natives.get("Quest.IsRunningUnbound"),
        Some(&1)
    );
    assert_eq!(stats.errors, 0);
}

// Attack tests of the engine wiring (review of 64374b8..ef6868b). The ignored ones demonstrate
// open defects and pass once those are fixed.

fn reporter_cell() -> Arc<CellScripts> {
    cell(&["R"], &[("R", "Reporter")])
}

#[test]
fn a_frame_without_budget_runs_none_of_ten_thousand_queued_activations() {
    let mut link = link_with(base_types().add(activation_reporter()));
    load(&mut link, &reporter_cell());
    run(&mut link);
    for _ in 0..10_000 {
        link.activate("R", Some(&player_form().identity));
    }

    let spent = link.tick_with_budget(0.0, &mut InstructionBudget::new(0));
    let next = link.tick_with_budget(0.0, &mut InstructionBudget::new(1_000));

    assert_eq!(spent, []);
    assert!(
        !next.is_empty() && next.len() < 10_000,
        "a small budget runs some, not all: {}",
        next.len()
    );
}

/// Every queued activation is one budget step: a frame whose budget has three steps left hands
/// three of them to the machine.
#[test]
fn queued_work_reaches_the_machine_one_budget_step_each() {
    let mut link = link_with(base_types().add(activation_reporter()));
    load(&mut link, &reporter_cell());
    run(&mut link);
    for _ in 0..10 {
        link.activate("R", Some(&player_form().identity));
    }

    link.tick_with_budget(0.0, &mut StepLimit { steps: 3 });

    assert_eq!(link.queued(), 7);
}

/// Unlimited instructions, `steps` steps.
struct StepLimit {
    steps: usize,
}

impl Budget for StepLimit {
    fn take(&mut self) -> bool {
        true
    }

    fn take_step(&mut self) -> bool {
        let left = self.steps > 0;
        self.steps = self.steps.saturating_sub(1);
        left
    }
}

/// Unlimited steps, no instructions: a frame attaches everything queued and runs no script.
struct AttachesOnly;

impl Budget for AttachesOnly {
    fn take(&mut self) -> bool {
        false
    }

    fn take_step(&mut self) -> bool {
        true
    }
}

/// Wall-clock measurement of one frame with 10,000 queued activations at the documented 1.2 ms.
#[test]
#[ignore = "wall-clock measurement, run by hand: timing depends on the machine and its load"]
fn one_frame_with_ten_thousand_queued_activations_stays_near_the_time_budget() {
    let mut link = started(ScriptLink::new(
        base_types().add(activation_reporter()).source(),
        Box::new(ScriptedRandom::silent()),
        enables(),
        Duration::from_micros(1200),
    ));
    load(&mut link, &reporter_cell());
    link.tick(0.0);
    let posting = std::time::Instant::now();
    for _ in 0..10_000 {
        link.activate("R", Some(&player_form().identity));
    }
    let posted_in = posting.elapsed();

    let started = std::time::Instant::now();
    let actions = link.tick(0.0);
    let took = started.elapsed();

    let mut handled = actions.len();
    let mut frames = 1;
    let mut slowest = took;
    while handled < 10_000 && frames < 10_000 {
        let frame = std::time::Instant::now();
        handled += link.tick(0.0).len();
        slowest = slowest.max(frame.elapsed());
        frames += 1;
    }
    println!(
        "posting 10,000 activations: {posted_in:?}; first frame: {took:?}, {} handlers ran; all {handled} handled after {frames} frames, slowest frame {slowest:?}",
        actions.len()
    );
    assert!(slowest < Duration::from_millis(5), "{slowest:?}");
}

/// Reports its lifecycle and disables itself when activated.
fn self_disabler() -> ObjectBuilder {
    let mut builder = script("SelfDisabler").parent("ObjectReference");
    for event in ["OnLoad", "OnUnload"] {
        builder = builder.function(notify(func(event), event));
    }
    builder.function(
        func("OnActivate")
            .param("akActionRef", "ObjectReference")
            .method("Disable", id("self"), "::nonevar", vec![boolean(false)]),
    )
}

/// The original unloads the 3D of a reference a script disables, so every `OnLoad` it got is
/// followed by one `OnUnload`, at the disable, and none more when the cell leaves.
#[test]
fn a_drawn_reference_a_script_disables_gets_its_onunload() {
    let mut link = link_with(base_types().add(self_disabler()));
    let cell = cell(&["R"], &[("R", "SelfDisabler")]);
    load(&mut link, &cell);
    run(&mut link);
    link.activate("R", Some(&player_form().identity));
    let mut heard = run(&mut link);
    heard.extend(run(&mut link));

    link.apply_cell_events(vec![ScriptCellEvent::Unloaded(Arc::clone(&cell))]);
    heard.extend(run(&mut link));

    assert_eq!(
        heard
            .iter()
            .filter(|action| **action == message("OnUnload"))
            .count(),
        1,
        "{heard:?}"
    );
}

/// Enables its linked reference when activated.
fn linked_enabler() -> ObjectBuilder {
    script("LinkedEnabler").parent("ObjectReference").function(
        func("OnActivate")
            .param("akActionRef", "ObjectReference")
            .local("::linked", "ObjectReference")
            .method("GetLinkedRef", id("self"), "::linked", vec![none()])
            .method("Enable", id("::linked"), "::nonevar", vec![boolean(false)]),
    )
}

/// The base form of a reference: the player's fixed record, a placed reference's own as its data
/// named and typed it, and none for a reference without one or one the scripts never heard of.
#[test]
fn the_base_object_of_a_reference_is_what_its_data_names_and_the_player_has_its_own() {
    use crate::papyrus::HostView;
    let mut link = link_with(base_types().add(lifecycle()));
    let cell = Arc::new(CellScripts {
        placements: vec![
            ScriptPlacement {
                base: Some(crate::rendering::world_streamer::BaseForm {
                    key: "0A0001:Fallout4.esm".to_owned(),
                    native_type: "Furniture",
                }),
                ..placement("WITH", true)
            },
            placement("WITHOUT", true),
        ],
        ..CellScripts::default()
    });
    load(&mut link, &cell);

    let base = |key: &str| link.world.base_object(&super::identity(key));

    let furniture = base("WITH").expect("the data names a base");
    assert_eq!(
        (
            furniture.identity.key.as_str(),
            furniture.native_type.as_str()
        ),
        ("0A0001:Fallout4.esm", "Furniture")
    );
    assert_eq!(base("WITHOUT"), None);
    assert_eq!(base("GONE"), None);
    let player = base(super::PLAYER_REF).expect("the player has a base");
    assert_eq!(
        (player.identity.key.as_str(), player.native_type.as_str()),
        ("000007:Fallout4.esm", "ActorBase")
    );
}

#[test]
fn the_base_key_of_a_loaded_reference_is_what_its_data_names() {
    let mut link = link_with(base_types());
    let cell = Arc::new(CellScripts {
        placements: vec![
            ScriptPlacement {
                base: Some(crate::rendering::world_streamer::BaseForm {
                    key: "0A0001:Fallout4.esm".to_owned(),
                    native_type: "Furniture",
                }),
                ..placement("WITH", true)
            },
            placement("WITHOUT", true),
        ],
        ..CellScripts::default()
    });
    load(&mut link, &cell);

    assert_eq!(link.base_of("WITH"), Some("0A0001:Fallout4.esm"));
    assert_eq!(link.base_of("WITHOUT"), None);
    assert_eq!(link.base_of("GONE"), None);
}

/// A script enables a reference after the cell worker read the enable state and before the cell
/// is drawn: the load did not build it, so it has no 3D to load.
#[test]
fn a_reference_a_script_enables_while_its_cell_is_loading_gets_no_onload() {
    use crate::papyrus::HostView;
    let mut link = link_with(base_types().add(lifecycle()));
    let read_before_the_enable = Arc::new(CellScripts {
        placements: vec![placement("R", false)],
        scripts: HashMap::from([("R".to_owned(), vec![attached("Lifecycle")])]),
        ..CellScripts::default()
    });
    link.world.set_enabled("R", true);

    link.apply_cell_events(vec![ScriptCellEvent::Loaded(read_before_the_enable)]);
    let heard = run(&mut link);

    assert_eq!(only_lifecycle(&heard), []);
    assert!(!link.world.is_3d_loaded(&super::identity("R")));
}

#[test]
fn a_reference_disabled_when_its_cell_loaded_is_shown_but_gets_no_onload_or_onunload() {
    let cell = Arc::new(CellScripts {
        placements: vec![placement("SWITCH", true), placement("R", false)],
        scripts: HashMap::from([
            ("SWITCH".to_owned(), vec![attached("LinkedEnabler")]),
            ("R".to_owned(), vec![attached("Lifecycle")]),
        ]),
        linked: HashMap::from([("SWITCH".to_owned(), link("R"))]),
        ..CellScripts::default()
    });
    let mut link = link_with(base_types().add(lifecycle()).add(linked_enabler()));
    load(&mut link, &cell);
    run(&mut link);

    link.activate("SWITCH", Some(&player_form().identity));
    let mut enabled = run(&mut link);
    enabled.extend(run(&mut link));
    link.apply_cell_events(vec![ScriptCellEvent::Unloaded(Arc::clone(&cell))]);
    let unloaded = run(&mut link);

    assert_eq!(enabled, [EngineAction::Show("R".to_owned())]);
    assert_eq!(unloaded, []);
}

/// What the engine reports back decides: a reference it cannot draw after all hears its 3D
/// leave and stays without it until its cell loads again.
#[test]
fn a_reference_the_engine_cannot_draw_hears_onunload_and_no_later_onload() {
    let mut link = link_with(base_types().add(flipper()));
    let cell = cell(&["R"], &[("R", "Flipper")]);
    load(&mut link, &cell);
    run(&mut link);

    link.engine_cannot_draw("R");
    let heard = run(&mut link);
    link.activate("R", Some(&player_form().identity));
    let mut flipped = run(&mut link);
    flipped.extend(run(&mut link));

    assert_eq!(only_lifecycle(&heard), [message("OnUnload")]);
    assert_eq!(only_lifecycle(&flipped), []);
}

#[test]
fn a_taken_item_is_not_3d_loaded() {
    use crate::papyrus::HostView;
    let mut link = item_link();

    link.taken("PISTOL", &player_form().identity);

    assert!(!link.world.is_3d_loaded(&super::identity("PISTOL")));
}

/// What entering a cell costs per frame: its scripted references attach over several frames,
/// each frame within the script budget (which also pays for following the cell in) plus the one
/// step under way when it ran out, and the scripts the cell worker did not read ahead are read on
/// the frame thread ("reads on demand", each a possible stall). `slowest_allowed` covers the
/// budget plus the costliest single step: linking one large script.
fn measure_entering(cell_form_key: &str, slowest_allowed: Duration) {
    use crate::assets::db::test_support::installed_database;
    use crate::assets::{AssetRootEnv, resolve_asset_root};
    use crate::rendering::world_streamer::ScriptData;

    let root = resolve_asset_root(
        &AssetRootEnv::from_process(),
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
    )
    .expect("set OPENFO4_INSTALL_DIR to a converted installation");
    let db = installed_database();
    let placed = db.get_placed_objects(cell_form_key).unwrap();
    let data = ScriptData::new(&db, &root);
    data.load_enable_index(&db);
    let cell = data
        .cell(&db, placed.iter())
        .expect("the install has the script tables");
    let mut link = started(ScriptLink::new(
        Arc::clone(&data.prefetch),
        Box::new(crate::random::SplitMix64::new(1)),
        (EnableOverlay::default(), Arc::clone(&data.enable_index)),
        Duration::from_micros(1200),
    ));

    let frame = std::time::Instant::now();
    load(&mut link, &cell);
    link.tick_from(0.016, frame);
    let mut slowest = frame.elapsed();
    let mut frames = 1;
    while (link.queued() > 0 || frames < 120) && frames < 2_000 {
        let frame = std::time::Instant::now();
        link.tick_from(0.016, frame);
        slowest = slowest.max(frame.elapsed());
        frames += 1;
    }

    let instances = link.stats().unwrap().instances;
    println!(
        "cell {cell_form_key}: {} scripted references, {instances} instances, attached in {frames} frames (at least 120 run), slowest frame {slowest:?}, {} reads on demand",
        cell.scripts.len(),
        data.prefetch.reads_on_demand()
    );
    assert_eq!(link.queued(), 0);
    assert_eq!(data.prefetch.reads_on_demand(), 0);
    assert!(slowest < slowest_allowed, "{slowest:?}");
}

#[test]
#[ignore = "wall-clock measurement, run by hand; needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
fn real_install_entering_the_start_cell_stays_within_one_frame_budget() {
    measure_entering(VAULT_111_CRYO, Duration::from_millis(5));
}

#[test]
#[ignore = "wall-clock measurement, run by hand; needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
fn real_install_entering_back_street_apparel_stays_within_one_frame_budget() {
    // Linking WorkshopParentScript alone takes 7 to 8 ms with the engine unoptimised (test
    // profile).
    measure_entering("04E4D6:Fallout4.esm", Duration::from_millis(12));
}

// Attack tests of the wiring fixes (review of 2a4ac4e..0863723). The ignored ones demonstrate
// open defects and pass once those are fixed.

fn only_lifecycle(heard: &[EngineAction]) -> Vec<EngineAction> {
    heard
        .iter()
        .filter(|action| [message("OnLoad"), message("OnUnload")].contains(action))
        .cloned()
        .collect()
}

/// Disables, enables and disables itself again when activated, and reports its 3D coming and
/// going.
fn flipper() -> ObjectBuilder {
    let mut builder = script("Flipper").parent("ObjectReference");
    for event in ["OnLoad", "OnUnload", "OnCellDetach"] {
        builder = builder.function(notify(func(event), event));
    }
    builder.function(
        func("OnActivate")
            .param("akActionRef", "ObjectReference")
            .method("Disable", id("self"), "::nonevar", vec![boolean(false)])
            .method("Enable", id("self"), "::nonevar", vec![boolean(false)])
            .method("Enable", id("self"), "::nonevar", vec![boolean(false)])
            .method("Disable", id("self"), "::nonevar", vec![boolean(false)]),
    )
}

#[test]
fn hide_show_hide_in_one_handler_pairs_every_onload_with_one_onunload() {
    let mut link = link_with(base_types().add(flipper()));
    let cell = cell(&["R"], &[("R", "Flipper")]);
    load(&mut link, &cell);
    let mut heard = run(&mut link);
    link.activate("R", Some(&player_form().identity));
    let flipped = run(&mut link);
    heard.extend(flipped.iter().cloned());
    heard.extend(run(&mut link));
    link.apply_cell_events(vec![ScriptCellEvent::Unloaded(Arc::clone(&cell))]);
    heard.extend(run(&mut link));

    assert_eq!(
        flipped,
        [
            EngineAction::Hide("R".to_owned()),
            EngineAction::Show("R".to_owned()),
            EngineAction::Hide("R".to_owned()),
        ]
    );
    assert_eq!(
        only_lifecycle(&heard),
        [
            message("OnLoad"),
            message("OnUnload"),
            message("OnLoad"),
            message("OnUnload"),
        ]
    );
    assert!(heard.contains(&message("OnCellDetach")));
}

/// A cell that leaves and comes back before any of its queued attaches reached the machine: the
/// reference is attached once and hears its stays in order.
#[test]
fn a_cell_that_unloads_and_reloads_while_its_attaches_are_queued_attaches_once_in_order() {
    let mut link = link_with(base_types().add(lifecycle()));
    let cell = cell(&["R"], &[("R", "Lifecycle")]);
    load(&mut link, &cell);
    link.apply_cell_events(vec![ScriptCellEvent::Unloaded(Arc::clone(&cell))]);
    load(&mut link, &cell);

    assert_eq!(
        run(&mut link),
        [
            message("OnInit"),
            message("OnCellAttach"),
            message("OnLoad"),
            message("OnUnload"),
            message("OnCellDetach"),
            message("OnCellAttach"),
            message("OnLoad"),
        ]
    );
    assert_eq!(link.stats().unwrap().instances, 1);
}

/// Many queued attaches: each is one step, so a frame with three steps attaches three references
/// and runs none of their handlers.
#[test]
fn queued_attaches_of_a_large_cell_take_one_budget_step_each() {
    let keys: Vec<String> = (0..10).map(|index| format!("R{index}")).collect();
    let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
    let scripted: Vec<(&str, &str)> = refs.iter().map(|key| (*key, "Lifecycle")).collect();
    let mut link = link_with(base_types().add(lifecycle()));
    load(&mut link, &cell(&refs, &scripted));
    let queued = link.queued();

    let actions = link.tick_with_budget(0.0, &mut StepLimit { steps: 3 });

    assert_eq!(
        queued, 30,
        "an attach, OnCellAttach and OnLoad per reference"
    );
    assert_eq!(link.queued(), 27);
    assert_eq!(actions, []);
    assert_eq!(link.stats().unwrap().instances, 3);
}

#[test]
fn a_spent_time_budget_feeds_nothing_to_the_machine() {
    let mut link = started(ScriptLink::new(
        base_types().add(lifecycle()).source(),
        Box::new(ScriptedRandom::silent()),
        enables(),
        Duration::ZERO,
    ));
    load(&mut link, &cell(&["R"], &[("R", "Lifecycle")]));

    let actions = link.tick(0.0);

    assert_eq!(actions, []);
    assert_eq!(link.queued(), 3);
}

/// Before the enable-parent index is read, a script disables the marker and then enables the
/// roach, its child. Read in time, the index makes the roach end enabled (the later call wins);
/// read late, the replayed marker change overrides the later explicit enable of the roach.
#[test]
fn a_child_enabled_after_its_parent_was_disabled_stays_enabled_when_the_index_arrives_late() {
    let index = EnableIndex::default();
    let mut link = started(ScriptLink::new(
        base_types().source(),
        Box::new(ScriptedRandom::silent()),
        (EnableOverlay::default(), Arc::clone(&index)),
        Duration::from_millis(1),
    ));
    load(&mut link, &pipboy_corner());
    link.world.set_enabled(MARKER, false);
    link.world.set_enabled(ROACH, true);

    index.set(corner_index().get().cloned().unwrap()).unwrap();
    run(&mut link);

    assert!(!link.is_inert(ROACH), "the later Enable of the roach wins");
}

/// The same calls with the index read from the start: the reference outcome for the test above.
#[test]
fn a_child_enabled_after_its_parent_was_disabled_stays_enabled_with_the_index_read() {
    let mut link = link_with(base_types());
    load(&mut link, &pipboy_corner());
    link.world.set_enabled(MARKER, false);
    link.world.set_enabled(ROACH, true);

    run(&mut link);

    assert!(!link.is_inert(ROACH));
    assert!(link.is_inert(MARKER));
}

/// Changes of one parent made and undone before the index is read: once it is, the parent itself
/// shows no change, only its children follow its last state.
#[test]
fn a_parent_disabled_and_enabled_again_before_the_index_is_read_sends_no_spurious_actions() {
    let index = EnableIndex::default();
    let mut link = started(ScriptLink::new(
        base_types().source(),
        Box::new(ScriptedRandom::silent()),
        (EnableOverlay::default(), Arc::clone(&index)),
        Duration::from_millis(1),
    ));
    load(&mut link, &pipboy_corner());
    link.world.set_enabled(MARKER, false);
    link.world.set_enabled(MARKER, true);

    index.set(corner_index().get().cloned().unwrap()).unwrap();
    let after = run(&mut link);

    assert!(
        !after.contains(&EngineAction::Hide(MARKER.to_owned()))
            && !after.contains(&EngineAction::Show(MARKER.to_owned())),
        "{after:?}"
    );
    assert!(!link.is_inert(MARKER) && !link.is_inert(ROACH));
}

/// Disables and enables itself once it is taken; reports its 3D coming.
fn taken_flipper() -> ObjectBuilder {
    script("TakenFlipper")
        .parent("ObjectReference")
        .function(notify(func("OnLoad"), "OnLoad"))
        .function(
            func("OnContainerChanged")
                .param("akNewContainer", "ObjectReference")
                .param("akOldContainer", "ObjectReference")
                .method("Disable", id("self"), "::nonevar", vec![boolean(false)])
                .method("Enable", id("self"), "::nonevar", vec![boolean(false)]),
        )
}

/// An item in the player's inventory has no 3D in the world, whatever its enable state does.
#[test]
fn a_taken_item_enabled_again_gets_no_onload() {
    let mut link = link_with(base_types().add(taken_flipper()));
    let cell = Arc::new(CellScripts {
        placements: vec![taken_placement("ITEM")],
        scripts: HashMap::from([("ITEM".to_owned(), vec![attached("TakenFlipper")])]),
        ..CellScripts::default()
    });
    load(&mut link, &cell);
    run(&mut link);

    link.activate("ITEM", Some(&player_form().identity));
    link.taken("ITEM", &player_form().identity);
    let mut heard = run(&mut link);
    heard.extend(run(&mut link));

    assert!(!heard.contains(&message("OnLoad")), "{heard:?}");
}

/// The stated limit: a reference disabled when its cell loaded is never drawn while the cell
/// stays. Its scripts must not be told its 3D loaded.
#[test]
fn a_reference_the_engine_cannot_draw_is_not_3d_loaded_after_enable() {
    use crate::papyrus::HostView;
    let cell = Arc::new(CellScripts {
        placements: vec![placement("SWITCH", true), placement("R", false)],
        scripts: HashMap::from([
            ("SWITCH".to_owned(), vec![attached("LinkedEnabler")]),
            ("R".to_owned(), vec![attached("Lifecycle")]),
        ]),
        linked: HashMap::from([("SWITCH".to_owned(), link("R"))]),
        ..CellScripts::default()
    });
    let mut link = link_with(base_types().add(lifecycle()).add(linked_enabler()));
    load(&mut link, &cell);
    run(&mut link);

    link.activate("SWITCH", Some(&player_form().identity));
    run(&mut link);
    run(&mut link);

    assert!(!link.world.is_3d_loaded(&super::identity("R")));
}

// Attack tests of fix round 2 (review of 93ab71f..d0c19e8). The ignored ones demonstrate open
// defects and pass once those are fixed.

/// A picked-up item has no 3D in the world; its scripts were told it loaded once. When its cell
/// leaves and comes back, the engine draws it again (a cell forgets what was taken from it), and
/// the scripts hear a second `OnLoad` without an `OnUnload` in between.
#[test]
fn a_taken_item_whose_cell_reloads_hears_onload_and_onunload_strictly_in_turn() {
    let mut link = link_with(base_types().add(lifecycle()));
    let cell = Arc::new(CellScripts {
        placements: vec![taken_placement("ITEM")],
        scripts: HashMap::from([("ITEM".to_owned(), vec![attached("Lifecycle")])]),
        ..CellScripts::default()
    });
    load(&mut link, &cell);
    let mut heard = run(&mut link);

    link.taken("ITEM", &player_form().identity);
    heard.extend(run(&mut link));
    link.apply_cell_events(vec![ScriptCellEvent::Unloaded(Arc::clone(&cell))]);
    heard.extend(run(&mut link));
    load(&mut link, &cell);
    heard.extend(run(&mut link));

    let lifecycle = only_lifecycle(&heard);
    assert!(
        lifecycle.windows(2).all(|pair| pair[0] != pair[1]),
        "{lifecycle:?}"
    );
}

/// The enable-parent tree of the property tests: three levels, with opposite children.
const TREE_KEYS: [&str; 7] = ["A", "B", "C", "D", "E", "F", "G"];

fn tree_index() -> EnableChildren {
    let child = |parent: &str, child: &str, opposite: bool| {
        (
            parent.to_owned(),
            EnableChild {
                child: child.to_owned(),
                opposite,
            },
        )
    };
    EnableChildren::from_iter([
        child("A", "B", false),
        child("A", "C", true),
        child("B", "D", false),
        child("B", "E", true),
        child("C", "F", false),
        child("D", "G", true),
    ])
}

fn tree_cell(initially_enabled: &[bool]) -> Arc<CellScripts> {
    Arc::new(CellScripts {
        placements: TREE_KEYS
            .iter()
            .zip(initially_enabled)
            .map(|(key, enabled)| placement(key, *enabled))
            .collect(),
        ..CellScripts::default()
    })
}

/// Replays the enable changes the world reports onto the states before them: every change must
/// be a real change, and the replay must end where the world says it is.
fn replayed(shown: &mut HashMap<String, bool>, changes: &[(String, bool)]) {
    for (key, enabled) in changes {
        let before = shown.insert(key.clone(), *enabled);
        assert_ne!(
            before,
            Some(*enabled),
            "a change of {key} that changes nothing"
        );
    }
}

fn enable_states(world: &super::host::ScriptWorld) -> Vec<bool> {
    TREE_KEYS.iter().map(|key| world.is_enabled(key)).collect()
}

proptest::proptest! {
    /// Enable changes made before the enable-parent index is read end, once it is, exactly where
    /// the same calls end with the index read from the start, and the changes reported on the way
    /// are each a real change that together lead there.
    #[test]
    fn a_late_enable_parent_index_ends_where_an_index_read_in_time_ends(
        initially_enabled in proptest::collection::vec(proptest::bool::ANY, 7),
        calls in proptest::collection::vec((0_usize..7, proptest::bool::ANY), 1..10),
    ) {
        let cell = tree_cell(&initially_enabled);
        let read_index: EnableIndex = Arc::new(OnceLock::from(tree_index()));
        let mut in_time = super::host::ScriptWorld::new(EnableOverlay::default(), read_index);
        in_time.cell_loaded(&cell);
        for (key, enabled) in &calls {
            in_time.set_enabled(TREE_KEYS[*key], *enabled);
        }

        let late_index = EnableIndex::default();
        let mut late = super::host::ScriptWorld::new(EnableOverlay::default(), Arc::clone(&late_index));
        late.cell_loaded(&cell);
        let mut shown: HashMap<String, bool> = TREE_KEYS
            .iter()
            .map(|key| ((*key).to_owned(), late.is_enabled(key)))
            .collect();
        for (key, enabled) in &calls {
            let changes = late.set_enabled(TREE_KEYS[*key], *enabled);
            replayed(&mut shown, &changes);
        }
        late_index.set(tree_index()).unwrap();
        let changes = late.propagate_waiting();
        replayed(&mut shown, &changes);

        proptest::prop_assert_eq!(enable_states(&late), enable_states(&in_time), "calls {:?}", calls);
        let shown_states: Vec<bool> = TREE_KEYS.iter().map(|key| shown[*key]).collect();
        proptest::prop_assert_eq!(shown_states, enable_states(&late));
    }
}

/// What the engine holds of one reference in the pairing property test.
#[derive(Debug, Default)]
struct EngineRef {
    cell_drawn: bool,
    built: bool,
    hidden: bool,
}

#[derive(Debug, Clone, Copy)]
enum Step {
    Load,
    Unload,
    SetEnabled(bool),
    Run,
}

fn step_strategy() -> impl proptest::strategy::Strategy<Value = Step> {
    use proptest::prelude::*;
    prop_oneof![
        Just(Step::Load),
        Just(Step::Unload),
        any::<bool>().prop_map(Step::SetEnabled),
        Just(Step::Run),
    ]
}

/// Carries out a hide or show as the streamer does: a reference it did not build, or one whose
/// cell is not drawn, is `NotDrawn`.
fn engine_applies(link: &mut Linked, engine: &mut EngineRef, actions: Vec<EngineAction>) {
    for action in actions {
        let hide = match action {
            EngineAction::Hide(_) => true,
            EngineAction::Show(_) => false,
            _ => continue,
        };
        if engine.cell_drawn && engine.built {
            engine.hidden = hide;
        } else {
            link.engine_cannot_draw("R");
        }
    }
}

proptest::proptest! {
    /// Whatever the order of loads, unloads, enables and disables: `OnLoad` and `OnUnload`
    /// alternate starting with `OnLoad`, and `Is3DLoaded` is true exactly while the engine has the
    /// reference's 3D in the world.
    #[test]
    fn onload_and_onunload_alternate_and_is_3d_loaded_follows_the_engine(
        initially_enabled in proptest::bool::ANY,
        steps in proptest::collection::vec(step_strategy(), 1..25),
    ) {
        use crate::papyrus::HostView;
        let mut link = link_with(base_types().add(lifecycle()));
        let cell = Arc::new(CellScripts {
            placements: vec![placement("R", initially_enabled)],
            scripts: HashMap::from([("R".to_owned(), vec![attached("Lifecycle")])]),
            ..CellScripts::default()
        });
        let mut engine = EngineRef::default();
        let mut set_by_script = None;
        let mut heard = Vec::new();
        for step in steps.iter().copied().chain([Step::Unload, Step::Run]) {
            match step {
                Step::Load if !engine.cell_drawn => {
                    engine = EngineRef {
                        cell_drawn: true,
                        built: set_by_script.unwrap_or(initially_enabled),
                        hidden: false,
                    };
                    let stale = load(&mut link, &cell);
                    let hides = stale.into_iter().map(EngineAction::Hide).collect();
                    engine_applies(&mut link, &mut engine, hides);
                }
                Step::Unload if engine.cell_drawn => {
                    engine.cell_drawn = false;
                    link.apply_cell_events(vec![ScriptCellEvent::Unloaded(Arc::clone(&cell))]);
                }
                Step::SetEnabled(enabled) => {
                    set_by_script = Some(enabled);
                    let actions = link.apply(vec![crate::papyrus::ScriptEffect::SetEnabled {
                        target: super::identity("R"),
                        enabled,
                    }]);
                    engine_applies(&mut link, &mut engine, actions);
                }
                Step::Run => heard.extend(run(&mut link)),
                Step::Load | Step::Unload => {}
            }
            let engine_has_3d = engine.cell_drawn && engine.built && !engine.hidden;
            proptest::prop_assert_eq!(
                link.world.is_3d_loaded(&super::identity("R")),
                engine_has_3d,
                "after {:?} in {:?}", step, steps
            );
        }
        let lifecycle = only_lifecycle(&heard);
        let alternates = lifecycle
            .iter()
            .enumerate()
            .all(|(index, event)| *event == message(if index % 2 == 0 { "OnLoad" } else { "OnUnload" }));
        proptest::prop_assert!(alternates && lifecycle.len().is_multiple_of(2), "{:?} from {:?}", lifecycle, steps);
    }
}

/// `Known` stands for a script the machine loaded before any read-ahead reached it
/// (`ObjectReference` and `Actor` when it starts, or a script a running script reached deeper than
/// the read-ahead goes). The read-ahead reads it again with what it reaches, and no preload step
/// takes those, since the machine knows `Known`: they wait for the rest of the session. Once they
/// fill the waiting bytes, no later cell's scripts are read ahead.
#[test]
fn scripts_read_ahead_behind_a_script_the_machine_knew_never_stop_later_read_ahead() {
    use crate::assets::script_files::{SCRIPT_REACH, ScriptPrefetch};
    use crate::papyrus::test_pex::func;
    let files = base_types()
        .add(
            script("Known")
                .parent("ObjectReference")
                .function(func("F").local("x", "Big")),
        )
        .add(
            script("Child")
                .parent("ObjectReference")
                .function(func("F").local("x", "Known")),
        )
        .add(lifecycle())
        .source();
    let big = vec![0_u8; 17 * 1024 * 1024];
    let source = move |name: &str| {
        if name.eq_ignore_ascii_case("Big") {
            Some(big.clone())
        } else {
            files(name)
        }
    };
    let prefetch = Arc::new(ScriptPrefetch::new(source));
    let mut link = started(ScriptLink::new(
        Arc::clone(&prefetch),
        Box::new(ScriptedRandom::silent()),
        enables(),
        Duration::from_millis(1),
    ));
    link.vm.as_mut().unwrap().preload("Known").unwrap();
    prefetch.read_ahead(["Child"], SCRIPT_REACH);
    load(&mut link, &cell(&["C"], &[("C", "Child")]));
    while link.queued() > 0 {
        run(&mut link);
    }
    let before = prefetch.reads_on_demand();

    prefetch.read_ahead(["Lifecycle"], SCRIPT_REACH);
    load(&mut link, &cell(&["L"], &[("L", "Lifecycle")]));
    while link.queued() > 0 {
        run(&mut link);
    }

    assert_eq!(
        prefetch.reads_on_demand(),
        before,
        "Lifecycle was read on the frame thread"
    );
}

/// What the script data thread reads at start-up is all the machine reads when it starts.
#[test]
fn the_reference_base_types_read_ahead_at_start_up_leave_the_machine_start_nothing_to_read() {
    use crate::assets::script_files::{QUEST_SCRIPTS, REFERENCE_SCRIPTS, ScriptPrefetch};
    let prefetch = Arc::new(ScriptPrefetch::new(base_types().source()));
    prefetch.read_ahead(REFERENCE_SCRIPTS.into_iter().chain(QUEST_SCRIPTS), 0);

    let _link = started(ScriptLink::new(
        Arc::clone(&prefetch),
        Box::new(ScriptedRandom::silent()),
        enables(),
        Duration::from_millis(1),
    ));

    assert_eq!(prefetch.reads_on_demand(), 0);
}

// Attack tests of fix round 3 (review of 0d7f156..0aecc4d).

/// A step of the split-load property test: a cell worker reads the enable state (`Read`) and the
/// cell is drawn later with what it read (`Promote`), scripts and the player acting in between.
#[derive(Debug, Clone, Copy)]
enum SplitStep {
    Read,
    Promote,
    Unload,
    SetEnabled(bool),
    Take,
    Run,
}

fn split_step_strategy() -> impl proptest::strategy::Strategy<Value = SplitStep> {
    use proptest::prelude::*;
    prop_oneof![
        Just(SplitStep::Read),
        Just(SplitStep::Promote),
        Just(SplitStep::Unload),
        any::<bool>().prop_map(SplitStep::SetEnabled),
        Just(SplitStep::Take),
        Just(SplitStep::Run),
    ]
}

proptest::proptest! {
    /// The load split as the streamer runs it: the worker reads the enable state, then the cell
    /// is drawn from that read, or dropped unseen when it unloads first. Whatever scripts enable
    /// or disable around both, and whether the player takes the reference: `OnLoad` and
    /// `OnUnload` alternate starting with `OnLoad`, and `Is3DLoaded` is true exactly while the
    /// engine has the reference's 3D in the world.
    #[test]
    fn onload_and_onunload_pair_whatever_happens_between_the_worker_read_and_the_draw(
        initially_enabled in proptest::bool::ANY,
        steps in proptest::collection::vec(split_step_strategy(), 1..30),
    ) {
        use crate::papyrus::HostView;
        let mut link = link_with(base_types().add(lifecycle()));
        let placements = vec![placement("R", initially_enabled)];
        let scripts = HashMap::from([("R".to_owned(), vec![attached("Lifecycle")])]);
        let mut engine = EngineRef::default();
        let mut read: Option<Arc<HashMap<String, bool>>> = None;
        let mut drawn_cell: Option<Arc<CellScripts>> = None;
        let mut heard = Vec::new();
        for step in steps.iter().copied().chain([SplitStep::Unload, SplitStep::Run]) {
            match step {
                SplitStep::Read if drawn_cell.is_none() && read.is_none() => {
                    read = Some(link.world.enable_snapshot());
                }
                SplitStep::Promote => {
                    if let Some(enable_state) = read.take() {
                        let cell = Arc::new(CellScripts {
                            placements: placements.clone(),
                            scripts: scripts.clone(),
                            linked: HashMap::new(),
                            enable_state,
                            triggers: Vec::new(),
                        });
                        engine = EngineRef {
                            cell_drawn: true,
                            built: cell.built(&cell.placements[0]),
                            hidden: false,
                        };
                        let stale = link.apply_cell_events(vec![ScriptCellEvent::Loaded(Arc::clone(&cell))]);
                        let hides = stale.into_iter().map(EngineAction::Hide).collect();
                        engine_applies(&mut link, &mut engine, hides);
                        drawn_cell = Some(cell);
                    }
                }
                SplitStep::Unload => {
                    read = None;
                    if let Some(cell) = drawn_cell.take() {
                        engine.cell_drawn = false;
                        link.apply_cell_events(vec![ScriptCellEvent::Unloaded(cell)]);
                    }
                }
                SplitStep::SetEnabled(enabled) => {
                    let actions = link.apply(vec![crate::papyrus::ScriptEffect::SetEnabled {
                        target: super::identity("R"),
                        enabled,
                    }]);
                    engine_applies(&mut link, &mut engine, actions);
                }
                SplitStep::Take if engine.cell_drawn && engine.built && !engine.hidden => {
                    engine.built = false;
                    link.taken("R", &player_form().identity);
                }
                SplitStep::Run => heard.extend(run(&mut link)),
                SplitStep::Read | SplitStep::Take => {}
            }
            let engine_has_3d = engine.cell_drawn && engine.built && !engine.hidden;
            proptest::prop_assert_eq!(
                link.world.is_3d_loaded(&super::identity("R")),
                engine_has_3d,
                "after {:?} in {:?}", step, steps
            );
        }
        let lifecycle = only_lifecycle(&heard);
        let alternates = lifecycle
            .iter()
            .enumerate()
            .all(|(index, event)| *event == message(if index % 2 == 0 { "OnLoad" } else { "OnUnload" }));
        proptest::prop_assert!(alternates && lifecycle.len().is_multiple_of(2), "{:?} from {:?}", lifecycle, steps);
    }
}

/// The work queued ahead of the first attach: preloads by name, then `ATTACH`.
fn queued_until_the_attach(link: &Linked) -> Vec<String> {
    let mut queued = Vec::new();
    for work in &link.link.queue {
        match work {
            super::Work::Preload(name) => queued.push(name.clone()),
            super::Work::Attach { .. } => {
                queued.push("ATTACH".to_owned());
                break;
            }
            super::Work::Post { .. }
            | super::Work::AnimationEvent { .. }
            | super::Work::Call { .. }
            | super::Work::Reset { .. }
            | super::Work::LatentDone { .. } => {}
        }
    }
    queued
}

/// `Chained` names `Second` in its code, `Second` names `Third`, and so on; another cell read
/// the chain ahead further than an attach of `Chained` reaches.
#[test]
fn an_attach_preloads_the_scripts_its_code_reaches_before_it_runs_and_no_further_than_its_reach() {
    use crate::assets::script_files::{SCRIPT_REACH, ScriptPrefetch};
    use crate::papyrus::test_pex::func;
    let reaching = |name: &str, reached: &str| {
        script(name)
            .parent("ObjectReference")
            .function(func("F").local("x", reached))
    };
    let prefetch = Arc::new(ScriptPrefetch::new(
        base_types()
            .add(reaching("Chained", "Second"))
            .add(reaching("Second", "Third"))
            .add(reaching("Third", "Fourth"))
            .add(reaching("Fourth", "Fifth"))
            .add(script("Fifth").parent("ObjectReference"))
            .source(),
    ));
    let mut link = started(ScriptLink::new(
        Arc::clone(&prefetch),
        Box::new(ScriptedRandom::silent()),
        enables(),
        Duration::from_millis(1),
    ));
    prefetch.read_ahead(["Chained"], SCRIPT_REACH + 2);
    load(&mut link, &cell(&["R"], &[("R", "Chained")]));

    link.tick_with_budget(0.0, &mut InstructionBudget::new(0));

    assert_eq!(
        queued_until_the_attach(&link),
        ["Third", "Second", "Chained", "ATTACH"]
    );
}

/// `Chained` names `Alpha` and `Beta`; `Alpha` names `Beta`; `Beta` names `Leaf`. `Leaf` is two
/// steps from `Chained` through `Beta`, within the reach, however `Beta` was met first.
#[test]
fn an_attach_preloads_a_script_within_reach_by_a_short_path_although_a_long_one_met_its_carrier_first()
 {
    use crate::assets::script_files::{SCRIPT_REACH, ScriptPrefetch};
    use crate::papyrus::test_pex::func;
    let prefetch = Arc::new(ScriptPrefetch::new(
        base_types()
            .add(
                script("Chained")
                    .parent("ObjectReference")
                    .function(func("F").local("x", "Alpha").local("y", "Beta")),
            )
            .add(
                script("Alpha")
                    .parent("ObjectReference")
                    .function(func("F").local("x", "Beta")),
            )
            .add(
                script("Beta")
                    .parent("ObjectReference")
                    .function(func("F").local("x", "Leaf")),
            )
            .add(script("Leaf").parent("ObjectReference"))
            .source(),
    ));
    let mut link = started(ScriptLink::new(
        Arc::clone(&prefetch),
        Box::new(ScriptedRandom::silent()),
        enables(),
        Duration::from_millis(1),
    ));
    prefetch.read_ahead(["Chained"], SCRIPT_REACH);
    load(&mut link, &cell(&["R"], &[("R", "Chained")]));

    link.tick_with_budget(0.0, &mut InstructionBudget::new(0));

    let queued = queued_until_the_attach(&link);
    assert!(queued.contains(&"Leaf".to_owned()), "{queued:?}");
}

/// Reports its trigger events and keeps the reference that set off the last enter.
fn tripwire() -> ObjectBuilder {
    script("Tripwire")
        .parent("ObjectReference")
        .variable("::who", "ObjectReference", none())
        .function(notify(
            func("OnTriggerEnter")
                .param("akActionRef", "ObjectReference")
                .op(Opcode::Assign, [id("::who"), id("akActionRef")]),
            "OnTriggerEnter",
        ))
        .function(notify(
            func("OnTriggerLeave").param("akActionRef", "ObjectReference"),
            "OnTriggerLeave",
        ))
}

/// Scripted reference `T` with a cube trigger of half-extent 10 at the origin, and `PLAIN`, a
/// scripted reference without a volume.
fn trigger_cell() -> Arc<CellScripts> {
    use crate::rendering::trigger_volumes::{TriggerVolume, VolumeSource};
    use rapier3d::prelude::{Pose, SharedShape};
    let scripted = cell(&["T", "PLAIN"], &[("T", "Tripwire"), ("PLAIN", "Tripwire")]);
    Arc::new(CellScripts {
        placements: scripted.placements.clone(),
        scripts: scripted.scripts.clone(),
        triggers: vec![TriggerVolume::new(
            "T".to_owned(),
            VolumeSource::Primitive,
            Pose::IDENTITY,
            SharedShape::cuboid(10.0, 10.0, 10.0),
        )],
        ..CellScripts::default()
    })
}

fn player_at(x: f32) -> crate::rendering::trigger_volumes::PlayerCapsule {
    crate::rendering::trigger_volumes::PlayerCapsule::new(&crate::sim::PlayerCapsuleSpec {
        center: glam::Vec3::new(x, 0.0, 0.0),
        half_cylinder: 3.8,
        radius: 2.5,
    })
}

const INSIDE: f32 = 0.0;
const OUTSIDE: f32 = 50.0;

fn trigger_link() -> Linked {
    let mut link = link_with(base_types().add(tripwire()));
    load(&mut link, &trigger_cell());
    run(&mut link);
    link
}

#[test]
fn the_player_walking_through_a_trigger_sends_one_enter_with_the_player_then_one_leave() {
    use crate::papyrus::{ScriptVariable, VariableValue};
    let mut link = trigger_link();

    link.detect_triggers(&player_at(OUTSIDE));
    let before = run(&mut link);
    link.detect_triggers(&player_at(INSIDE));
    let entering = run(&mut link);
    link.detect_triggers(&player_at(1.0));
    let standing = run(&mut link);
    link.detect_triggers(&player_at(OUTSIDE));
    let leaving = run(&mut link);

    assert_eq!(before, []);
    assert_eq!(entering, [message("OnTriggerEnter")]);
    assert_eq!(standing, []);
    assert_eq!(leaving, [message("OnTriggerLeave")]);
    let who = link.vm.as_mut().unwrap().script_variable(
        &super::identity("T"),
        Some(&[]),
        "Tripwire",
        "::who",
    );
    assert_eq!(
        who,
        ScriptVariable::Value(VariableValue::Form(super::PLAYER_REF.to_owned()))
    );
}

#[test]
fn a_cell_unloading_with_the_player_inside_a_trigger_sends_its_leave() {
    let mut link = link_with(base_types().add(tripwire()).add(lifecycle()));
    let cell = trigger_cell();
    load(&mut link, &cell);
    run(&mut link);
    link.detect_triggers(&player_at(INSIDE));
    run(&mut link);

    link.apply_cell_events(vec![ScriptCellEvent::Unloaded(Arc::clone(&cell))]);
    let unloaded = run(&mut link);
    link.detect_triggers(&player_at(INSIDE));
    let after = run(&mut link);

    assert_eq!(unloaded, [message("OnTriggerLeave")]);
    assert_eq!(after, []);
}

#[test]
fn a_teardown_of_every_cell_with_the_player_inside_a_trigger_sends_its_leave() {
    let mut link = trigger_link();
    link.detect_triggers(&player_at(INSIDE));
    run(&mut link);

    link.apply_cell_events(vec![ScriptCellEvent::Cleared]);

    assert_eq!(run(&mut link), [message("OnTriggerLeave")]);
}

#[test]
fn a_disabled_trigger_is_not_set_off() {
    let mut link = trigger_link();
    link.world.set_enabled("T", false);

    link.detect_triggers(&player_at(INSIDE));

    assert_eq!(run(&mut link), []);
}

/// The cell unload says a trigger leaving the world with the player inside is left (ASSUMED: its
/// 3D is gone); a trigger disabled with the player inside leaves the world the same way, so
/// enabling it again enters it after a leave, not a second time in a row.
#[test]
fn a_trigger_disabled_with_the_player_inside_and_enabled_again_alternates_enter_and_leave() {
    let mut link = trigger_link();
    let mut events = Vec::new();

    link.detect_triggers(&player_at(INSIDE));
    events.extend(run(&mut link));
    link.world.set_enabled("T", false);
    link.detect_triggers(&player_at(INSIDE));
    events.extend(run(&mut link));
    link.world.set_enabled("T", true);
    link.detect_triggers(&player_at(INSIDE));
    events.extend(run(&mut link));

    assert_eq!(
        events,
        [
            message("OnTriggerEnter"),
            message("OnTriggerLeave"),
            message("OnTriggerEnter")
        ]
    );
}

/// Every crossing is queued work: a frame without budget runs none and drops none.
#[test]
fn trigger_events_wait_in_the_queue_when_the_frame_has_no_budget() {
    let mut link = trigger_link();
    link.detect_triggers(&player_at(INSIDE));

    let starved = link.tick_with_budget(0.0, &mut InstructionBudget::new(0));
    let next = run(&mut link);

    assert_eq!(starved, []);
    assert_eq!(next, [message("OnTriggerEnter")]);
}

#[test]
fn with_scripts_off_no_trigger_is_followed() {
    let mut link = ScriptLink::off(EnableOverlay::default());
    link.apply_cell_events(vec![ScriptCellEvent::Loaded(trigger_cell())]);

    link.detect_triggers(&player_at(INSIDE));

    assert_eq!(link.trigger_volume_count(), 0);
    assert_eq!(link.queued(), 0);
}

/// The real script data of the full-detail cells, read as the cell worker reads them, with the
/// asset root.
struct InstalledCells {
    db: crate::assets::db::DbClient,
    data: crate::rendering::world_streamer::ScriptData,
}

impl InstalledCells {
    /// The data the game has once a session started: the persistent references' scripts are read too.
    fn open() -> Self {
        let installed = Self::open_without_persistent();
        installed.data.load_persistent(&installed.db);
        installed
    }

    fn open_without_persistent() -> Self {
        use crate::assets::db::test_support::installed_database;
        use crate::assets::{AssetRootEnv, resolve_asset_root};
        use crate::rendering::world_streamer::ScriptData;
        let root = resolve_asset_root(
            &AssetRootEnv::from_process(),
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
        )
        .expect("set OPENFO4_INSTALL_DIR to a converted installation");
        let db = installed_database();
        let data = ScriptData::new(&db, &root);
        data.load_enable_index(&db);
        Self { db, data }
    }

    fn cell<'a>(
        &self,
        placed: impl Iterator<Item = &'a crate::assets::db::placed_objects::PlacedObject>,
    ) -> Arc<CellScripts> {
        self.data
            .cell(&self.db, placed)
            .expect("the install has the script tables")
    }

    fn interior(&self, cell_form_key: &str) -> Arc<CellScripts> {
        let placed = self.db.get_placed_objects(cell_form_key).unwrap();
        self.cell(placed.iter())
    }

    /// A link as the engine builds it: it attaches the persistent references once
    /// `ScriptData::load_persistent` read them.
    fn link(&self) -> Linked {
        started(
            ScriptLink::new(
                Arc::clone(&self.data.prefetch),
                Box::new(crate::random::SplitMix64::new(1)),
                (
                    EnableOverlay::default(),
                    Arc::clone(&self.data.enable_index),
                ),
                Duration::from_micros(1200),
            )
            .with_persistent_scripts(Arc::clone(&self.data.persistent)),
        )
    }
}

/// How many scripted references of `cell` got a volume, from which source.
fn print_volumes(name: &str, cell: &CellScripts) {
    use crate::rendering::trigger_volumes::VolumeSource;
    use std::collections::HashSet;
    let refs_from = |source: VolumeSource| {
        cell.triggers
            .iter()
            .filter(|volume| volume.source == source)
            .map(|volume| volume.key.as_str())
            .collect::<HashSet<_>>()
    };
    let primitive = refs_from(VolumeSource::Primitive);
    let sidecar = refs_from(VolumeSource::Sidecar);
    println!(
        "{name}: {} scripted references, {} with a volume ({} from a primitive, {} from a model trigger shape), {} volumes",
        cell.scripts.len(),
        primitive.union(&sidecar).count(),
        primitive.len(),
        sidecar.len(),
        cell.triggers.len()
    );
}

/// Frames with the player capsule (soles at each point of `path`, engine space) tested against
/// the drawn volumes, then the frame's script work within the 1.2 ms budget. Returns the slowest
/// frame, the mean and longest detection, and the engine actions of every frame.
fn walk(link: &mut Linked, path: &[glam::Vec3]) -> Walked {
    use crate::rendering::trigger_volumes::PlayerCapsule;
    let mut slowest = Duration::ZERO;
    let mut detecting = Duration::ZERO;
    let mut longest_detection = Duration::ZERO;
    let mut actions = Vec::new();
    for feet in path {
        let player = PlayerCapsule::new(&crate::sim::PlayerCapsuleSpec {
            center: *feet + glam::Vec3::Y * crate::sim::CENTER_ABOVE_FEET,
            half_cylinder: 3.8,
            radius: 2.5,
        });
        let frame = std::time::Instant::now();
        link.detect_triggers(&player);
        let detection = frame.elapsed();
        actions.extend(link.tick_from(0.016, frame));
        slowest = slowest.max(frame.elapsed());
        detecting += detection;
        longest_detection = longest_detection.max(detection);
    }
    let frames = u32::try_from(path.len().max(1)).unwrap();
    Walked {
        slowest,
        mean_detection: detecting / frames,
        longest_detection,
        actions,
    }
}

struct Walked {
    slowest: Duration,
    mean_detection: Duration,
    longest_detection: Duration,
    actions: Vec<EngineAction>,
}

/// Runs every queued attach and its events, outside any measured frame; returns their actions.
/// The first tick runs before the queues are looked at: it is the one that takes the read
/// persistent references over into the start-up queue.
fn run_until_idle(link: &mut Linked) -> Vec<EngineAction> {
    let tick =
        |link: &mut Linked| link.tick_with_budget(0.016, &mut InstructionBudget::new(1_000_000));
    let mut actions = tick(link);
    for _ in 0..2_000 {
        if link.queued() == 0 {
            break;
        }
        actions.extend(tick(link));
    }
    actions.extend(tick(link));
    actions
}

const BACK_STREET_APPAREL: &str = "04E4D6:Fallout4.esm";
const TRIPWIRE: &str = "21A157:Fallout4.esm";

/// The tripwire `21A157` in `BackStreetApparel01`: the player walks across its wire (x 792 to
/// 928 at y 639, z 2 to 8 game units) and its scripts hear `OnTriggerEnter`. What its `Active`
/// state's handler does on the way out of that state shows in the engine: it plays the trip
/// animation and destroys the trap. The state itself has no host reader; with
/// `openfo4::papyrus=debug` the log shows `event OnTriggerEnter -> 21A157:Fallout4.esm`. Prints the
/// volumes of that cell and of the start cell, and the cost. Run with
/// `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_the_player -- --ignored
/// --nocapture`.
#[test]
#[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
fn real_install_the_player_walking_across_the_tripwire_sets_it_off() {
    use crate::bethesda_space::position_to_engine;
    let _logs = printed_logs("openfo4::papyrus=info");
    let installed = InstalledCells::open();
    print_volumes(VAULT_111_CRYO, &installed.interior(VAULT_111_CRYO));
    let cell = installed.interior(BACK_STREET_APPAREL);
    print_volumes(BACK_STREET_APPAREL, &cell);
    assert!(
        cell.triggers.iter().any(|volume| volume.key == TRIPWIRE),
        "the tripwire has a volume"
    );
    let mut link = installed.link();
    load(&mut link, &cell);
    let mut actions = run_until_idle(&mut link);
    let destroyed_before = link.world.is_destroyed(TRIPWIRE);

    let path: Vec<glam::Vec3> = (0..=70)
        .map(|step| position_to_engine(860.0, 500.0 + 4.0 * step as f32, 0.0))
        .collect();
    let walked = walk(&mut link, &path);
    actions.extend(walked.actions.iter().cloned());
    actions.extend(run_until_idle(&mut link));

    println!(
        "{} frames across the wire: slowest frame {:?}, detection {:?} per frame (longest {:?}) over {} volumes",
        path.len(),
        walked.slowest,
        walked.mean_detection,
        walked.longest_detection,
        link.trigger_volume_count()
    );
    let tripped = EngineAction::PlayAnimation {
        reference: TRIPWIRE.to_owned(),
        clip: "Trip".to_owned(),
    };
    assert!(!destroyed_before);
    assert!(actions.contains(&tripped), "{actions:?}");
    assert!(link.world.is_destroyed(TRIPWIRE));
}

/// The trigger references of the first quest, MQ102 "Out of Time", with the cell each stands in
/// (`placed_objects`): `defaultrefontriggerenter` at stages 0, 3, 20, 55 (four), 60 and 70, and
/// the `vaultExitCommonWealthSCRIPT` volume that sets stage 10.
const MQ102_TRIGGERS: [(&str, &str); 10] = [
    ("01ED87:Fallout4.esm", VAULT_111_CRYO),
    ("01EE87:Fallout4.esm", VAULT_111_CRYO),
    ("051877:Fallout4.esm", "00DD41:Fallout4.esm"),
    ("06F0F0:Fallout4.esm", "00DD3F:Fallout4.esm"),
    ("01D2C0:Fallout4.esm", "018AA2:Fallout4.esm"),
    ("01D2C2:Fallout4.esm", "018AA2:Fallout4.esm"),
    ("01D2C3:Fallout4.esm", "018AA2:Fallout4.esm"),
    ("01D2C4:Fallout4.esm", "018AA2:Fallout4.esm"),
    ("01D279:Fallout4.esm", "00DDDF:Fallout4.esm"),
    ("01D315:Fallout4.esm", "017DF7:Fallout4.esm"),
];

/// The stage 0 trigger beside the player's pod in Vault 111.
const POD_TRIGGER: &str = "01ED87:Fallout4.esm";

/// A second stage 10 trigger of MQ102 (`defaultrefontriggerenter`) that the data places
/// initially disabled, with the cell it stands in.
const DISABLED_STAGE_10_TRIGGER: (&str, &str) = ("01D15D:Fallout4.esm", "00DD41:Fallout4.esm");

/// Where the player stands, free, after leaving the pod: game units, soles. Measured in vanilla,
/// job `20261217-1744-bg_q13v2_makestate` (642.24, -411.20, -59.61).
const FREE_AFTER_POD_GAME: [f32; 3] = [642.24, -411.20, -59.61];

/// The player's capsule standing with its soles at `feet` (engine space).
fn player_standing_at(feet: glam::Vec3) -> crate::rendering::trigger_volumes::PlayerCapsule {
    crate::rendering::trigger_volumes::PlayerCapsule::new(&crate::sim::PlayerCapsuleSpec {
        center: feet + glam::Vec3::Y * crate::sim::CENTER_ABOVE_FEET,
        half_cylinder: 3.8,
        radius: 2.5,
    })
}

fn volumes_of<'a>(
    cell: &'a CellScripts,
    key: &'a str,
) -> impl Iterator<Item = &'a crate::rendering::trigger_volumes::TriggerVolume> {
    cell.triggers.iter().filter(move |volume| volume.key == key)
}

fn entered_key(crossings: &[crate::rendering::trigger_volumes::Crossing], key: &str) -> bool {
    crossings
        .iter()
        .any(|crossing| crossing.entered && crossing.key == key)
}

#[test]
#[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
fn real_install_every_mq102_trigger_has_a_volume_and_starts_enabled() {
    let installed = InstalledCells::open();
    for (reference, cell_key) in MQ102_TRIGGERS {
        let cell = installed.interior(cell_key);

        let placement = cell
            .placements
            .iter()
            .find(|placement| placement.key == reference)
            .unwrap_or_else(|| panic!("{reference} is not placed in {cell_key}"));

        assert!(
            volumes_of(&cell, reference).next().is_some(),
            "{reference} in {cell_key} has no trigger volume"
        );
        assert!(
            placement.initially_enabled,
            "{reference} in {cell_key} starts disabled, so its volume is dead until a script enables it"
        );
    }
}

#[test]
#[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
fn real_install_the_initially_disabled_trigger_is_not_entered_while_disabled() {
    use crate::rendering::trigger_volumes::TriggerOccupancy;
    let (reference, cell_key) = DISABLED_STAGE_10_TRIGGER;
    let installed = InstalledCells::open();
    let cell = installed.interior(cell_key);
    let mut link = installed.link();
    load(&mut link, &cell);
    run_until_idle(&mut link);
    hold_the_clock_as_the_intro_does(&mut link);
    let volume = volumes_of(&cell, reference)
        .next()
        .unwrap_or_else(|| panic!("{reference} has no trigger volume"));
    let (mins, maxs) = volume.bounds();
    let middle = (mins + maxs) / 2.0;
    let player = player_standing_at(glam::Vec3::new(middle.x, mins.y, middle.z));
    let mut occupancy = TriggerOccupancy::default();
    occupancy.add(&cell.triggers);
    assert!(link.world.is_inert(reference), "{reference} is not inert");

    let while_disabled = occupancy.detect(&player, |key| !link.world.is_inert(key));
    let if_it_were_enabled = occupancy.detect(&player, |_| true);

    assert!(
        !entered_key(&while_disabled, reference),
        "the disabled {reference} was entered: {while_disabled:?}"
    );
    assert!(
        entered_key(&if_it_were_enabled, reference),
        "the player is not inside the volume of {reference}, so this test proves nothing: {if_it_were_enabled:?}"
    );
}

/// The soles stand below the stage 0 trigger's box, so a point test would miss it; the capsule
/// reaches into it, which is what the game's character controller does too.
#[test]
#[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
fn real_install_the_player_free_after_the_pod_is_inside_the_stage_0_trigger() {
    use crate::bethesda_space::position_to_engine;
    use crate::rendering::trigger_volumes::TriggerOccupancy;
    let installed = InstalledCells::open();
    let cell = installed.interior(VAULT_111_CRYO);
    let [x, y, z] = FREE_AFTER_POD_GAME;
    let feet = position_to_engine(x, y, z);
    let volume = volumes_of(&cell, POD_TRIGGER)
        .next()
        .unwrap_or_else(|| panic!("{POD_TRIGGER} has no trigger volume"));
    let (mins, maxs) = volume.bounds();
    println!("{POD_TRIGGER} box {mins} to {maxs}, soles at {feet}");
    let mut occupancy = TriggerOccupancy::default();
    occupancy.add(&cell.triggers);

    let crossings = occupancy.detect(&player_standing_at(feet), |_| true);

    assert!(
        mins.y > feet.y,
        "the soles are no longer below the box (box bottom {}, soles {}); the capsule test is not what decides this any more",
        mins.y,
        feet.y
    );
    assert!(
        entered_key(&crossings, POD_TRIGGER),
        "the player free after the pod does not touch {POD_TRIGGER}: {crossings:?}"
    );
}

/// What the player standing in the stage 10 trigger `051877` of MQ102 in `Vault111Ext` makes
/// happen: the actions the engine is told, the quest, and the link after the script ran.
struct VaultExitRun {
    link: Linked,
    quest: crate::sim::QuestKey,
    actions: Vec<EngineAction>,
    /// Every script error counted up to the moment before the trigger event is delivered: the
    /// persistent references, the new game's quests and the load of the cell.
    errors_before_the_trigger: ScriptErrors,
}

/// Script errors counted where they happen (not once per message like the log), by script, function
/// and kind.
type ScriptErrors = std::collections::BTreeMap<(String, String, String), u64>;

fn script_errors(link: &Linked) -> ScriptErrors {
    let diagnostics = &link
        .vm
        .as_ref()
        .expect("the link has a machine")
        .machine()
        .diagnostics;
    diagnostics
        .occurrences
        .iter()
        .map(|((script, function, kind), count)| {
            (
                (
                    script.to_string(),
                    function.to_string(),
                    format!("{kind:?}"),
                ),
                *count,
            )
        })
        .collect()
}

fn errors_since(now: &ScriptErrors, before: &ScriptErrors) -> ScriptErrors {
    now.iter()
        .filter_map(|(key, count)| {
            let new = count - before.get(key).copied().unwrap_or(0);
            (new > 0).then(|| (key.clone(), new))
        })
        .collect()
}

/// The errors grouped by kind: how many distinct script and function pairs, how many occurrences,
/// and the pairs with most of them.
fn print_error_table(title: &str, errors: &ScriptErrors) {
    let mut kinds = std::collections::BTreeMap::<&str, Vec<(&str, &str, u64)>>::default();
    for ((script, function, kind), count) in errors {
        kinds
            .entry(kind)
            .or_default()
            .push((script, function, *count));
    }
    println!(
        "{title}: {} occurrences in {} script and function pairs",
        errors.values().sum::<u64>(),
        errors.len()
    );
    for (kind, mut rows) in kinds {
        rows.sort_by_key(|row| std::cmp::Reverse(row.2));
        let top: Vec<String> = rows
            .iter()
            .take(3)
            .map(|(script, function, count)| format!("{script}.{function} x{count}"))
            .collect();
        println!(
            "  {kind}: {} distinct, {} occurrences; top: {}",
            rows.len(),
            rows.iter().map(|row| row.2).sum::<u64>(),
            top.join(", ")
        );
    }
}

/// The player standing on the floor of the trigger's volume, in the middle of it.
fn player_in_the_trigger(
    cell: &CellScripts,
    key: &str,
) -> crate::rendering::trigger_volumes::PlayerCapsule {
    let volume = volumes_of(cell, key)
        .next()
        .unwrap_or_else(|| panic!("{key} has no trigger volume"));
    let (mins, maxs) = volume.bounds();
    let middle = (mins + maxs) / 2.0;
    player_standing_at(glam::Vec3::new(middle.x, mins.y, middle.z))
}

/// MQ102's stage 0 fragment waits three seconds and then sets the `TimeScale` global to 0, holding the clock
/// through the intro; the player reaches the exit trigger long after that. Plays the world until it did, so
/// the trigger fires in the order of the game.
fn hold_the_clock_as_the_intro_does(link: &mut Linked) {
    for _ in 0..200 {
        if link.sim.world_clock().time_scale() == 0.0 {
            return;
        }
        link.tick_with_budget(0.25, &mut InstructionBudget::new(1_000_000));
    }
    panic!("the stage 0 fragment never held the clock");
}

/// The trigger `051877` runs `vaultExitCommonWealthSCRIPT`: the script takes the player's controls
/// through an `InputEnableLayer`, forces the weather, fades in, waits, and only then sets stage 10.
fn run_the_vault_exit_trigger() -> VaultExitRun {
    use crate::sim::quests::ScriptContext;
    const VAULT_EXIT_TRIGGER: &str = "051877:Fallout4.esm";
    const VAULT_111_EXT: &str = "00DD41:Fallout4.esm";
    let quest_read_ahead::InstalledQuests {
        mut link,
        installed,
        ..
    } = installed_new_game(true);
    let cell = installed.interior(VAULT_111_EXT);
    let quest = link
        .sim
        .quest_key_by_editor_id("MQ102")
        .expect("the catalog has MQ102");
    link.sim
        .quest_set_current_stage_id(&quest, 0, &ScriptContext::without_scripts())
        .expect("SetStage(0) on MQ102");
    load(&mut link, &cell);
    run_until_idle(&mut link);
    hold_the_clock_as_the_intro_does(&mut link);
    let player = player_in_the_trigger(&cell, VAULT_EXIT_TRIGGER);
    assert!(!link.sim.quest_is_stage_done(&quest, 10).unwrap());
    assert!(
        link.vm
            .as_ref()
            .unwrap()
            .handles_event(&super::identity(RESPEC_TRIGGER), "OnTriggerEnter"),
        "{RESPEC_TRIGGER} has no vaultExitElevatorSCRIPT instance, so it is not a known reference"
    );
    assert!(
        link.link.world.is_enabled(RESPEC_TRIGGER),
        "{RESPEC_TRIGGER} is disabled before the trigger, so its being disabled afterwards proves nothing"
    );

    let errors_before_the_trigger = script_errors(&link);
    link.detect_triggers(&player);
    let mut actions = Vec::new();
    for _ in 0..200 {
        actions.extend(link.tick_with_budget(0.25, &mut InstructionBudget::new(1_000_000)));
        if link.sim.quest_is_stage_done(&quest, 10).unwrap() {
            break;
        }
    }
    actions.extend(run_until_idle(&mut link));
    assert!(
        link.sim.quest_is_stage_done(&quest, 10).unwrap(),
        "the trigger did not take the quest to stage 10: nothing of the route ran"
    );
    VaultExitRun {
        link,
        quest,
        actions,
        errors_before_the_trigger,
    }
}

/// The elevator's trigger reference. MQ102's stage 10 fragment calls
/// `(RespecTriggerREF as vaultExitElevatorSCRIPT).DeleteMyInputLayer()` and disables it. With the
/// elevator's own layer `RespecEnableLayer` unset (only the elevator's `OnTriggerEnter` makes it) that
/// call raises no error and deletes no layer (checked by a direct call that counted the
/// `InputEnableLayer.Delete` natives), so the layer of `vaultExitCommonWealthSCRIPT` is released by the
/// sweep for layers nothing names.
const RESPEC_TRIGGER: &str = "08C94A:Fallout4.esm";

/// What each version of this test supported: v1 (no persistent references, no quest scripts): stage 10
/// reached, the controls locked and released, the release only by the sweep for layers nothing names. v2
/// (persistent references attached): the elevator instance exists, the release still only by the sweep, the
/// stage 10 fragment never ran. v3 (the quest link, as the game): the fragment runs and disables the
/// elevator trigger, the release is still the sweep (the fragment's `DeleteMyInputLayer` has no layer of
/// the elevator to delete).
///
/// The outcomes of the route: the controls go off and come back, the screen fades in from black
/// after two seconds, `CommonwealthClear` becomes the weather, and MQ102 reaches stage 10. Run with
/// `OPENFO4_INSTALL_DIR=<install> cargo test --lib
/// real_install_the_vault_exit_trigger_has_its_outcomes -- --ignored --nocapture`.
#[test]
#[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
fn real_install_the_vault_exit_trigger_has_its_outcomes() {
    use crate::papyrus::{ControlSet, FadeColour, ScreenFadeRequest};
    let VaultExitRun {
        link,
        quest,
        actions,
        ..
    } = run_the_vault_exit_trigger();

    let told: Vec<ControlSet> = actions
        .iter()
        .filter_map(|action| match action {
            EngineAction::SetDisabledControls(disabled) => Some(*disabled),
            _ => None,
        })
        .collect();
    println!("controls told to the engine: {told:?}");
    assert!(
        told.iter().any(|disabled| !disabled.is_empty()),
        "the script switched no control off: {told:?}"
    );
    assert_eq!(
        told.last(),
        Some(&ControlSet::NONE),
        "the layer was not released"
    );
    assert!(link.sim.quest_is_stage_done(&quest, 10).unwrap());
    assert_eq!(
        link.sim.world_clock().time_scale(),
        20.0,
        "the trigger script did not restore the time scale the intro held at 0"
    );
    assert!(
        !link.link.world.is_enabled(RESPEC_TRIGGER),
        "the stage 10 fragment did not run to its end: it disables {RESPEC_TRIGGER}"
    );
    let fades: Vec<&EngineAction> = actions
        .iter()
        .filter(|action| matches!(action, EngineAction::FadeScreen(_)))
        .collect();
    let fade_in_from_black_after_two_seconds = EngineAction::FadeScreen(ScreenFadeRequest {
        fading_out: false,
        colour: FadeColour::Black,
        delay_seconds: 2.0,
        duration_seconds: 0.5,
        stay_faded: false,
    });
    assert_eq!(fades, [&fade_in_from_black_after_two_seconds]);
    let weather = EngineAction::ForceWeather {
        weather: "02B52A:Fallout4.esm".to_owned(),
        hold: false,
    };
    assert!(
        actions.contains(&weather),
        "CommonwealthClear was not forced: {actions:?}"
    );
}

/// The route runs without a script error: none is counted from the moment the trigger event is
/// delivered on. The errors are counted where they happen, so one a start-up script raised before the
/// trigger cannot hide a route error of the same message, and what comes before the trigger belongs
/// to the start-up test. A script still working off start-up events after the delivery counts here
/// too, which fails the test loudly instead of hiding an error. Run with
/// `OPENFO4_INSTALL_DIR=<install> cargo test --lib
/// real_install_the_vault_exit_trigger_runs_without_script_errors -- --ignored --nocapture`.
#[test]
#[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
fn real_install_the_vault_exit_trigger_runs_without_script_errors() {
    let run = run_the_vault_exit_trigger();
    let route = errors_since(&script_errors(&run.link), &run.errors_before_the_trigger);
    print_error_table("errors after the trigger", &route);
    assert!(route.is_empty(), "{route:?}");
}

/// The trigger `020C3A` runs `vaultExitElevatorDownSCRIPT`, which sends `stage2` to the elevator `0244EB`
/// only when `MQ102.GetStage() >= 9`. The control panel's scripts set stage 9 and, after the panel's
/// clip, stage 8, so the quest's current stage must stay 9 for the platform to move. The stages are
/// set here through the quest system, not by the panel's scripts. Run with
/// `OPENFO4_INSTALL_DIR=<install> cargo test --lib
/// real_install_the_vault_elevator_trigger_sends_stage2_after_stage_9_then_8 -- --ignored --nocapture`.
#[test]
#[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
fn real_install_the_vault_elevator_trigger_sends_stage2_after_stage_9_then_8() {
    use crate::sim::quests::ScriptContext;
    const ELEVATOR_TRIGGER: &str = "020C3A:Fallout4.esm";
    const ELEVATOR: &str = "0244EB:Fallout4.esm";
    let quest_read_ahead::InstalledQuests {
        mut link,
        installed,
        ..
    } = installed_new_game(true);
    let cell = installed.interior(VAULT_111_CRYO);
    let quest = link
        .sim
        .quest_key_by_editor_id("MQ102")
        .expect("the catalog has MQ102");
    load(&mut link, &cell);
    run_until_idle(&mut link);
    for stage in [9, 8] {
        link.sim
            .quest_set_current_stage_id(&quest, stage, &ScriptContext::without_scripts())
            .unwrap_or_else(|error| panic!("SetStage({stage}) on MQ102: {error:?}"));
        run_until_idle(&mut link);
    }
    let player = player_in_the_trigger(&cell, ELEVATOR_TRIGGER);
    assert!(
        link.vm
            .as_ref()
            .unwrap()
            .handles_event(&super::identity(ELEVATOR_TRIGGER), "OnTriggerEnter"),
        "{ELEVATOR_TRIGGER} has no vaultExitElevatorDownSCRIPT instance"
    );
    assert!(
        link.link.world.is_enabled(ELEVATOR_TRIGGER),
        "{ELEVATOR_TRIGGER} is disabled, so its volume is dead"
    );
    let stage2 = EngineAction::PlayAnimation {
        reference: ELEVATOR.to_owned(),
        clip: "stage2".to_owned(),
    };

    link.detect_triggers(&player);
    let mut actions = Vec::new();
    for _ in 0..40 {
        actions.extend(link.tick_with_budget(0.25, &mut InstructionBudget::new(1_000_000)));
    }
    actions.extend(run_until_idle(&mut link));

    assert!(actions.contains(&stage2), "{actions:?}");
    assert!(
        !link.link.world.is_enabled(ELEVATOR_TRIGGER),
        "the script did not disable its trigger after playing the animation"
    );
}

/// The start-up runs without a script error: attaching the persistent references and the new game's
/// quests, and loading the cell, up to the moment before the trigger. It runs to a defined point (the
/// start-up queue idle), never for a time: the number of errors depends on how far the start-up scripts
/// get. Prints the table of its errors on every run. Run with `OPENFO4_INSTALL_DIR=<install> cargo test --lib
/// real_install_the_start_up_runs_without_script_errors -- --ignored --nocapture`.
#[test]
#[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
fn real_install_the_start_up_runs_without_script_errors() {
    let run = run_the_vault_exit_trigger();
    print_error_table("start-up errors", &run.errors_before_the_trigger);
    assert!(
        run.errors_before_the_trigger.is_empty(),
        "{} script and function pairs raised errors before the trigger",
        run.errors_before_the_trigger.len()
    );
}
/// The 5 x 5 exterior cells with the most scripted trigger volumes of the install (centred on
/// Commonwealth (5, -3), by a count over the database): the player walks from volume to volume,
/// entering and leaving one each few frames. Prints the cost.
#[test]
#[ignore = "wall-clock measurement, run by hand; needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
fn real_install_trigger_detection_cost_in_the_busiest_exterior_grid() {
    const COMMONWEALTH: &str = "00003C:Fallout4.esm";
    const CENTRE: (i32, i32) = (5, -3);
    let installed = InstalledCells::open();
    let persistent = installed
        .db
        .get_worldspace_persistent_objects(COMMONWEALTH)
        .unwrap();
    let mut link = installed.link();
    let mut scripted = 0;
    let mut feet_at_centres: Vec<glam::Vec3> = Vec::new();
    for gx in CENTRE.0 - 2..=CENTRE.0 + 2 {
        for gy in CENTRE.1 - 2..=CENTRE.1 + 2 {
            let Some(cell_key) = installed
                .db
                .get_cell(gx, gy, COMMONWEALTH)
                .unwrap()
                .form_key
            else {
                continue;
            };
            let placed = installed.db.get_placed_objects(&cell_key).unwrap();
            let here = persistent.iter().filter(|obj| {
                crate::sim::world_to_grid(crate::bethesda_space::position_to_engine(
                    obj.position_x as f32,
                    obj.position_y as f32,
                    obj.position_z as f32,
                )) == (gx, gy)
            });
            let cell = installed.cell(placed.iter().chain(here));
            scripted += cell.scripts.len();
            feet_at_centres.extend(cell.triggers.iter().map(|volume| {
                let (mins, maxs) = volume.bounds();
                (mins + maxs) / 2.0 - glam::Vec3::Y * crate::sim::CENTER_ABOVE_FEET
            }));
            load(&mut link, &cell);
        }
    }
    run_until_idle(&mut link);
    let path: Vec<glam::Vec3> = feet_at_centres
        .iter()
        .flat_map(|feet| [*feet, *feet, *feet + glam::Vec3::Y * 1_000.0])
        .collect();

    let walked = walk(&mut link, &path);

    println!(
        "Commonwealth 5 x 5 around {CENTRE:?}: {scripted} scripted references, {} volumes; {} frames: slowest frame {:?}, detection {:?} per frame (longest {:?})",
        link.trigger_volume_count(),
        path.len(),
        walked.slowest,
        walked.mean_detection,
        walked.longest_detection
    );
    assert!(link.trigger_volume_count() > 0);
}

// Persistent references: attached at session start, before their cell is ever drawn.

/// The persistent references with scripts as their background read gives them: `scripts` names
/// the scripts each one carries.
fn persistent(scripts: &[(&str, &[&str])]) -> Arc<CellScripts> {
    Arc::new(CellScripts {
        placements: scripts
            .iter()
            .map(|(key, _)| placement(key, true))
            .collect(),
        scripts: scripts
            .iter()
            .map(|(key, names)| {
                (
                    (*key).to_owned(),
                    names.iter().map(|name| attached(name)).collect(),
                )
            })
            .collect(),
        ..CellScripts::default()
    })
}

/// A link whose persistent references were read before its first frame.
fn persistent_link(scripts: Scripts, persistent: Arc<CellScripts>) -> Linked {
    started(
        ScriptLink::new(
            scripts.source(),
            Box::new(ScriptedRandom::silent()),
            enables(),
            Duration::from_millis(1),
        )
        .with_persistent_scripts(Arc::new(OnceLock::from(persistent))),
    )
}

/// A frame without budget steps: the link takes the persistent references and queues their
/// attaches, and none reaches the machine.
fn queue_the_persistent_attaches(link: &mut Linked) {
    link.tick_with_budget(0.0, &mut StepLimit { steps: 0 });
}

#[test]
fn a_persistent_reference_runs_oninit_at_session_start_without_its_cell() {
    let mut link = persistent_link(
        base_types().add(lifecycle()),
        persistent(&[("P", &["Lifecycle"])]),
    );

    assert_eq!(run(&mut link), [message("OnInit")]);
    assert!(!link.is_resident("P"));
    assert_eq!(link.stats().unwrap().instances, 1);
}

#[test]
fn a_persistent_reference_whose_cell_loads_later_hears_oncellattach_and_onload_without_a_second_oninit()
 {
    let mut link = persistent_link(
        base_types().add(lifecycle()),
        persistent(&[("P", &["Lifecycle"])]),
    );
    run(&mut link);

    load(&mut link, &cell(&["P"], &[("P", "Lifecycle")]));

    assert_eq!(run(&mut link), [message("OnCellAttach"), message("OnLoad")]);
    assert_eq!(link.stats().unwrap().instances, 1);
}

/// The script `Tagged<tag>`: reports `OnInit`, `OnCellAttach`, `OnLoad`, `OnActivate` and
/// `OnTriggerEnter` as `<tag> <event>`, so the order across references shows. A reference's
/// events wait for its `OnInit` to return, so `OnInit` of other references may come between.
fn tagged(tag: &str) -> ObjectBuilder {
    tagged_without_oninit(tag).function(notify(func("OnInit"), &format!("{tag} OnInit")))
}

/// [`tagged`] without `OnInit`: its events run as soon as they reach the machine.
fn tagged_without_oninit(tag: &str) -> ObjectBuilder {
    let mut builder = script(&format!("Tagged{tag}")).parent("ObjectReference");
    for event in ["OnCellAttach", "OnLoad"] {
        builder = builder.function(notify(func(event), &format!("{tag} {event}")));
    }
    for event in ["OnActivate", "OnTriggerEnter"] {
        builder = builder.function(notify(
            func(event).param("akActionRef", "ObjectReference"),
            &format!("{tag} {event}"),
        ));
    }
    builder
}

fn said(tag: &str, event: &str) -> EngineAction {
    message(&format!("{tag} {event}"))
}

/// The events `tag` reported among `actions`, in order.
fn heard_by<'a>(actions: &'a [EngineAction], tag: &str) -> Vec<&'a str> {
    let prefix = format!("{tag} ");
    actions
        .iter()
        .filter_map(|action| match action {
            EngineAction::Message(text) => text.strip_prefix(&prefix),
            _ => None,
        })
        .collect()
}

/// Every tag's script, and the references named by the tags, each carrying its own.
fn tagged_scripts(tags: &[&str]) -> (Scripts, Arc<CellScripts>) {
    let scripts = tags
        .iter()
        .fold(base_types(), |scripts, tag| scripts.add(tagged(tag)));
    let references = Arc::new(CellScripts {
        placements: tags.iter().map(|tag| placement(tag, true)).collect(),
        scripts: tags
            .iter()
            .map(|tag| ((*tag).to_owned(), vec![attached(&format!("Tagged{tag}"))]))
            .collect(),
        ..CellScripts::default()
    });
    (scripts, references)
}

/// Persistent references named by `tags` whose attaches wait, and a link that runs each script.
fn waiting_persistent(scripts: &[&str], persistent: &[&str]) -> Linked {
    let (scripts, _) = tagged_scripts(scripts);
    let (_, references) = tagged_scripts(persistent);
    let mut link = persistent_link(scripts, references);
    queue_the_persistent_attaches(&mut link);
    link
}

/// Frames that each hand the machine one piece of queued work and then run its scripts to the
/// end (the machine's run takes budget steps too, so a one-step frame alone would run nothing),
/// until no work waits; their actions in order.
fn step_by_step(linked: &mut Linked) -> Vec<EngineAction> {
    let mut actions = Vec::new();
    for _ in 0..1_000 {
        if linked.queued() == 0 {
            break;
        }
        actions.extend(linked.tick_with_budget(0.0, &mut StepLimit { steps: 1 }));
        let Linked { link, vm, .. } = linked;
        let effects = vm.as_mut().unwrap().run_with_budget(
            0.0,
            &mut InstructionBudget::new(100_000),
            &link.world,
        );
        actions.extend(link.apply(effects));
    }
    actions
}

/// `P2`'s cell loads while both attaches still wait: `P2` attaches first and hears its `OnInit`
/// before its `OnLoad`; `P1` follows.
#[test]
fn a_cell_loading_while_its_persistent_reference_waits_to_attach_runs_its_oninit_first() {
    let mut link = waiting_persistent(&["P1", "P2"], &["P1", "P2"]);

    load(&mut link, &tagged_scripts(&["P2"]).1);

    let heard = step_by_step(&mut link);
    assert_eq!(heard.first(), Some(&said("P2", "OnInit")));
    assert_eq!(heard_by(&heard, "P2"), ["OnInit", "OnCellAttach", "OnLoad"]);
    assert_eq!(heard_by(&heard, "P1"), ["OnInit"]);
    assert_eq!(link.stats().unwrap().instances, 2);
}

/// The persistent attaches are queued before the arrival cell loads; `A` has no `OnInit`, so its
/// events show the moment they reach the machine.
#[test]
fn a_drawn_cell_s_work_runs_before_the_persistent_attaches_waiting_at_session_start() {
    let (scripts, persistent) = tagged_scripts(&["P1", "P2"]);
    let mut link = persistent_link(scripts.add(tagged_without_oninit("A")), persistent);
    queue_the_persistent_attaches(&mut link);

    load(&mut link, &cell(&["A"], &[("A", "TaggedA")]));

    assert_eq!(
        step_by_step(&mut link),
        [
            said("A", "OnCellAttach"),
            said("A", "OnLoad"),
            said("P1", "OnInit"),
            said("P2", "OnInit"),
        ]
    );
}

#[test]
fn getlinkedref_of_a_persistent_reference_whose_cell_was_never_drawn_finds_its_link() {
    use crate::papyrus::{ScriptVariable, VariableValue};
    let linker = script("Linker")
        .parent("ObjectReference")
        .variable("::linked", "ObjectReference", none())
        .function(func("OnInit").method("GetLinkedRef", id("self"), "::linked", vec![none()]));
    let read = persistent(&[("P", &["Linker"])]);
    let with_link = Arc::new(CellScripts {
        placements: read.placements.clone(),
        scripts: read.scripts.clone(),
        linked: HashMap::from([("P".to_owned(), link("T"))]),
        ..CellScripts::default()
    });
    let mut link = persistent_link(base_types().add(linker), with_link);

    run(&mut link);

    let linked = link.vm.as_mut().unwrap().script_variable(
        &super::identity("P"),
        Some(&[]),
        "Linker",
        "::linked",
    );
    assert_eq!(
        linked,
        ScriptVariable::Value(VariableValue::Form("T".to_owned()))
    );
    assert_eq!(link.stats().unwrap().errors, 0);
}

#[test]
fn activating_a_persistent_reference_still_waiting_to_attach_runs_its_oninit_first() {
    let mut link = waiting_persistent(&["P1", "P2"], &["P1", "P2"]);

    let outcome = link.activate("P2", Some(&player_form().identity));

    assert_eq!(outcome, Activation::Default);
    let heard = step_by_step(&mut link);
    assert_eq!(heard.first(), Some(&said("P2", "OnInit")));
    assert_eq!(heard_by(&heard, "P2"), ["OnInit", "OnActivate"]);
    assert_eq!(heard_by(&heard, "P1"), ["OnInit"]);
}

/// `T` is persistent; its trigger cell loads and the player stands in the volume before its
/// attach reached the machine.
#[test]
fn a_trigger_crossing_of_a_persistent_reference_still_waiting_to_attach_comes_after_its_oninit() {
    let mut link = waiting_persistent(&["T", "P"], &["T", "P"]);
    let drawn = tagged_scripts(&["T"]).1;
    load(
        &mut link,
        &Arc::new(CellScripts {
            placements: drawn.placements.clone(),
            scripts: drawn.scripts.clone(),
            triggers: trigger_cell().triggers.clone(),
            ..CellScripts::default()
        }),
    );

    link.detect_triggers(&player_at(INSIDE));

    let heard = step_by_step(&mut link);
    assert_eq!(heard.first(), Some(&said("T", "OnInit")));
    assert_eq!(
        heard_by(&heard, "T"),
        ["OnInit", "OnCellAttach", "OnLoad", "OnTriggerEnter"]
    );
    assert_eq!(heard_by(&heard, "P"), ["OnInit"]);
}

/// The start-up queue shares the frame budget with the machine's run: a drawn cell's events
/// reach the machine first, and must run in that frame, not once the start-up queue is empty. The
/// frame has 8 steps; the cell's three and five attaches use them all, and the run gets none.
#[test]
fn a_drawn_cell_s_events_run_in_their_frame_while_start_up_attaches_still_wait() {
    let (scripts, persistent) = tagged_scripts(&["P1", "P2", "P3", "P4", "P5", "P6"]);
    let mut link = persistent_link(scripts.add(tagged_without_oninit("A")), persistent);
    queue_the_persistent_attaches(&mut link);
    load(&mut link, &cell(&["A"], &[("A", "TaggedA")]));

    let frame = link.tick_with_budget(0.0, &mut StepLimit { steps: 8 });

    assert_eq!(heard_by(&frame, "A"), ["OnCellAttach", "OnLoad"]);
}

/// More persistent references than one hand-over slice: the last tags are not handed to the
/// start-up queue by the first frame.
fn beyond_the_first_slice() -> (Vec<String>, String) {
    let tags: Vec<String> = (0..super::HandOver::SLICE + 44)
        .map(|index| format!("F{index}"))
        .collect();
    let last = tags.last().unwrap().clone();
    (tags, last)
}

#[test]
fn activating_a_persistent_reference_not_yet_handed_over_still_reaches_its_scripts() {
    let (tags, last) = beyond_the_first_slice();
    let tags: Vec<&str> = tags.iter().map(String::as_str).collect();
    let mut link = waiting_persistent(&tags, &tags);

    link.activate(&last, Some(&player_form().identity));

    let heard = step_by_step(&mut link);
    assert_eq!(heard_by(&heard, &last), ["OnInit", "OnActivate"]);
}

#[test]
fn a_trigger_crossing_of_a_persistent_reference_not_yet_handed_over_still_reaches_its_scripts() {
    let (tags, last) = beyond_the_first_slice();
    let tags: Vec<&str> = tags.iter().map(String::as_str).collect();
    let mut link = waiting_persistent(&tags, &tags);
    let mut volumes = trigger_cell().triggers.clone();
    volumes[0] = crate::rendering::trigger_volumes::TriggerVolume::new(
        last.clone(),
        crate::rendering::trigger_volumes::VolumeSource::Primitive,
        rapier3d::prelude::Pose::IDENTITY,
        rapier3d::prelude::SharedShape::cuboid(10.0, 10.0, 10.0),
    );
    load(
        &mut link,
        &Arc::new(CellScripts {
            triggers: volumes,
            ..CellScripts::default()
        }),
    );

    link.detect_triggers(&player_at(INSIDE));

    let heard = step_by_step(&mut link);
    assert_eq!(heard_by(&heard, &last), ["OnInit", "OnTriggerEnter"]);
}

const MEMORY_LOUNGER: &str = "17F2DF:Fallout4.esm";
const TOGGLE_BUTTON: &str = "0E6AFC:Fallout4.esm";
const BREAKER_MASTER: &str = "1167BF:Fallout4.esm";

/// What a session start cost and left behind.
struct SessionStart {
    link: Linked,
    installed: InstalledCells,
    persistent: Arc<CellScripts>,
    /// Frames until both queues were empty.
    frames: u32,
    slowest: Duration,
    /// The first frame, which takes the read persistent references over.
    first_frame: Duration,
    /// Script time of every frame, the 120 after the queues emptied too.
    total: Duration,
    /// The background read of the persistent references.
    read: Duration,
    /// Working set grown over the frames, in KiB; `None` where it cannot be read.
    grown_kib: Option<i64>,
}

/// How a session start hands the persistent attaches to the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attaching {
    /// As the engine does: frames of 1.2 ms, `OnInit`s run as their attach lands.
    InFrames,
    /// Every attach before any `OnInit` runs: frames that only attach, then the run.
    AllBeforeAnyOnInit,
}

fn start_session(attaching: Attaching) -> SessionStart {
    let installed = InstalledCells::open_without_persistent();
    let read_started = std::time::Instant::now();
    installed.data.load_persistent(&installed.db);
    let read = read_started.elapsed();
    let persistent = Arc::clone(installed.data.persistent.get().expect("the read is done"));
    let mut link = installed.link();
    let before = working_set_kib();
    let (mut frames, mut slowest, mut total) = (0_u32, Duration::ZERO, Duration::ZERO);
    let mut first_frame = None;
    if attaching == Attaching::AllBeforeAnyOnInit {
        while link.queued() > 0 || frames == 0 {
            let frame = std::time::Instant::now();
            link.tick_with_budget(0.016, &mut AttachesOnly);
            first_frame.get_or_insert(frame.elapsed());
            slowest = slowest.max(frame.elapsed());
            total += frame.elapsed();
            frames += 1;
            assert!(frames < 200_000, "the queues never empty");
        }
    }
    while link.queued() > 0 || frames == 0 {
        let frame = std::time::Instant::now();
        link.tick_from(0.016, frame);
        first_frame.get_or_insert(frame.elapsed());
        slowest = slowest.max(frame.elapsed());
        total += frame.elapsed();
        frames += 1;
        assert!(frames < 200_000, "the queues never empty");
    }
    for _ in 0..120 {
        let frame = std::time::Instant::now();
        link.tick_from(0.016, frame);
        slowest = slowest.max(frame.elapsed());
        total += frame.elapsed();
    }
    let grown_kib = before
        .zip(working_set_kib())
        .map(|(before, after)| i64::try_from(after).unwrap() - i64::try_from(before).unwrap());
    SessionStart {
        link,
        installed,
        persistent,
        frames,
        slowest,
        first_frame: first_frame.expect("the first frame ran"),
        total,
        read,
        grown_kib,
    }
}

/// This process's working set in KiB, from `tasklist` (Windows); `None` elsewhere or when it
/// cannot be read.
fn working_set_kib() -> Option<u64> {
    let output = std::process::Command::new("tasklist")
        .args([
            "/FI",
            &format!("PID eq {}", std::process::id()),
            "/FO",
            "CSV",
            "/NH",
        ])
        .output()
        .ok()?;
    // One CSV line whose last field is the working set, `"12,345 K"` (separators by locale).
    let text = String::from_utf8_lossy(&output.stdout);
    let digits: String = text
        .trim()
        .rsplit("\",\"")
        .next()?
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// Script errors by kind, and by script, function and kind.
fn errors_by_kind(
    link: &Linked,
) -> (
    std::collections::BTreeMap<String, u64>,
    HashMap<String, u64>,
) {
    let mut by_kind = std::collections::BTreeMap::new();
    let mut by_place = HashMap::new();
    let vm = link.vm.as_ref().unwrap();
    for ((script, function, kind), count) in &vm.machine().diagnostics.occurrences {
        *by_kind.entry(format!("{kind:?}")).or_insert(0) += count;
        *by_place
            .entry(format!("{script}.{function} {kind:?}"))
            .or_insert(0) += count;
    }
    (by_kind, by_place)
}

fn print_session_start(name: &str, start: &SessionStart) {
    let stats = start.link.stats().unwrap();
    let mut unbound: Vec<(&String, &u64)> = stats.unbound_natives.iter().collect();
    unbound.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    println!(
        "{name}: {} persistent references with scripts, read in {:?}; {} instances; queues empty after {} frames; slowest frame {:?}; first frame (hand-over) {:?}; script time {:?}; working set grown {:?} KiB; {} errors; {} reads on demand",
        start.persistent.scripts.len(),
        start.read,
        stats.instances,
        start.frames,
        start.slowest,
        start.first_frame,
        start.total,
        start.grown_kib,
        stats.errors,
        start.installed.data.prefetch.reads_on_demand()
    );
    println!("  top unbound natives:");
    for (native, count) in unbound.iter().take(10) {
        println!("    {native}: {count}");
    }
}

/// Session start with no cell drawn, as the engine runs it: every persistent reference that
/// carries scripts is attached and runs its `OnInit`. The original showed these values in its
/// console right after a main-menu `coc` to a far cell. Then the same start with every attach
/// done before any `OnInit` runs, to measure the errors of calls into references whose attach
/// still waits. Prints the cost and both error breakdowns. Run with
/// `OPENFO4_INSTALL_DIR=<install> cargo test --lib real_install_session_start -- --ignored
/// --nocapture`.
#[test]
#[ignore = "wall-clock measurement, run by hand; needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
fn real_install_session_start_attaches_every_persistent_reference() {
    use crate::papyrus::{ScriptVariable, VariableValue};
    let mut designed = start_session(Attaching::InFrames);
    let all_first = start_session(Attaching::AllBeforeAnyOnInit);

    print_session_start("in frames", &designed);
    print_session_start("every attach before any OnInit", &all_first);
    let (designed_kinds, designed_places) = errors_by_kind(&designed.link);
    let (all_first_kinds, all_first_places) = errors_by_kind(&all_first.link);
    println!("errors by kind (in frames / every attach first):");
    let kinds: std::collections::BTreeSet<&String> = designed_kinds
        .keys()
        .chain(all_first_kinds.keys())
        .collect();
    for kind in kinds {
        println!(
            "  {kind}: {} / {}",
            designed_kinds.get(kind).unwrap_or(&0),
            all_first_kinds.get(kind).unwrap_or(&0)
        );
    }
    let mut differing: Vec<(&String, i64)> = designed_places
        .keys()
        .chain(all_first_places.keys())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|place| {
            let count = |places: &HashMap<String, u64>| {
                i64::try_from(*places.get(place).unwrap_or(&0)).unwrap()
            };
            (place, count(&designed_places) - count(&all_first_places))
        })
        .filter(|(_, difference)| *difference != 0)
        .collect();
    differing.sort_by_key(|(place, difference)| (-difference.abs(), (*place).clone()));
    println!("largest differences (in frames minus every attach first):");
    for (place, difference) in differing.iter().take(10) {
        println!("  {place}: {difference:+}");
    }

    let persistent = Arc::clone(&designed.persistent);
    let vm = designed.link.vm.as_mut().unwrap();
    let mut variable = |key: &str, script: &str, name: &str| {
        let attached = AttachedScript::properties_of(&persistent.scripts[key], script);
        vm.script_variable(&super::identity(key), attached, script, name)
    };
    let form = |key: &str| ScriptVariable::Value(VariableValue::Form(key.to_owned()));
    let lounger = variable(MEMORY_LOUNGER, "MemoryLoungerActivationScript", "doOnce");
    let toggle = variable(TOGGLE_BUTTON, "DN151_ToggleButtonScript", "myToggleButton");
    let breaker: Vec<ScriptVariable> = ["Breaker", "Lid", "OffTrigger", "OnTrigger"]
        .iter()
        .map(|name| variable(BREAKER_MASTER, "CircuitBreakerMasterScript", name))
        .collect();
    assert_eq!(designed.link.world_counts().loaded, 0, "no cell is drawn");
    assert_eq!(lounger, ScriptVariable::Value(VariableValue::Int(1)));
    assert!(designed.link.world.blocked(MEMORY_LOUNGER).is_some());
    assert_eq!(toggle, form(TOGGLE_BUTTON));
    assert_eq!(
        breaker,
        [
            form("1167BB:Fallout4.esm"),
            form("1167BC:Fallout4.esm"),
            form("1167BD:Fallout4.esm"),
            form("1167BE:Fallout4.esm"),
        ]
    );
    assert_eq!(designed.link.queued(), 0);
    assert_eq!(designed.installed.data.prefetch.reads_on_demand(), 0);
}

mod quest_seam {
    //! The scripts' quest natives reach a small real quest system through the link.

    use std::collections::BTreeMap;

    use super::*;
    use crate::assets::db::quests::{Alias, AliasFill, AliasKind, Quest, QuestCatalog, QuestStage};
    use crate::papyrus::{PropertyValue, ScriptVariable, VariableValue};
    use crate::sim::{AliasKey, QuestKey, RefKey, RefScriptType, RefTypes, ScriptRef};

    const QUEST: &str = "0A0001:Test.esm";
    const OTHER_QUEST: &str = "0A0002:Test.esm";
    const STAGE: i32 = 7;
    /// The alias flag of an alias a start may leave empty.
    const ALIAS_OPTIONAL: u32 = 0x2;

    pub(super) fn quest(form_key: &str) -> Quest {
        Quest {
            form_key: form_key.to_owned(),
            editor_id: None,
            name: None,
            priority: 0,
            quest_type: None,
            flags: 0,
            event: None,
            text_globals: Vec::new(),
            stages: BTreeMap::new(),
            objectives: BTreeMap::new(),
            aliases: BTreeMap::new(),
            dialogue_conditions: Vec::new(),
            event_conditions: Vec::new(),
        }
    }

    pub(super) fn with_stage(mut quest: Quest, index: u16) -> Quest {
        quest.stages.insert(
            index,
            QuestStage {
                index,
                flags: 0,
                log_entries: Vec::new(),
            },
        );
        quest
    }

    pub(super) fn with_alias(mut quest: Quest, alias_id: u32, kind: AliasKind) -> Quest {
        let ord = u32::try_from(quest.aliases.len()).unwrap();
        quest.aliases.insert(
            alias_id,
            Alias {
                row_id: i64::from(alias_id),
                alias_id,
                ord,
                kind,
                name: None,
                flags: Some(ALIAS_OPTIONAL),
                fill: AliasFill::None,
                closest_to_alias: None,
                force_into_alias: None,
                display_name: None,
                display_text: None,
                max_initial_fill: None,
                forms: Vec::new(),
                linked_aliases: Vec::new(),
                conditions: Vec::new(),
            },
        );
        quest
    }

    pub(super) fn install(sim: &mut SimWorld, quests: Vec<Quest>) {
        let catalog = QuestCatalog {
            quests: quests
                .into_iter()
                .map(|quest| (quest.form_key.clone(), quest))
                .collect(),
            ..QuestCatalog::default()
        };
        sim.install_quests(Arc::new(catalog), RefTypes::default());
    }

    #[test]
    fn a_fresh_link_ticks_a_world_whose_quest_events_were_already_drained() {
        use crate::sim::quests::ScriptContext;

        struct TickLimit(u32);

        impl Budget for TickLimit {
            fn take(&mut self) -> bool {
                self.take_step()
            }

            fn take_step(&mut self) -> bool {
                self.0 = self
                    .0
                    .checked_sub(1)
                    .expect("tick spun on an empty quest event queue");
                true
            }
        }

        let mut sim = flat_world();
        install(&mut sim, vec![quest(QUEST)]);
        sim.set_quest_script_events(true);
        sim.quest_start(&QuestKey::new(QUEST), &ScriptContext::without_scripts())
            .unwrap();
        assert_ne!(sim.drain_quest_events(), []);

        let mut link = link_with(base_types());
        link.sim = sim;

        assert_eq!(link.tick_with_budget(0.016, &mut TickLimit(32)), []);
    }

    fn object_property(name: &str, form: &str) -> PropertyInput {
        PropertyInput {
            name: name.to_owned(),
            value: PropertyValue::Object {
                form: form.to_owned(),
                alias: None,
            },
        }
    }

    /// `QuestUser` on the reference `R`: its `OnInit` starts the quest, sets a stage and puts the
    /// reference itself into the alias, then reports whether the alias answers with the reference.
    fn quest_user() -> ObjectBuilder {
        let mut builder = script("QuestUser").parent("ObjectReference");
        for (name, ty) in [("TheQuest", "Quest"), ("TheAlias", "ReferenceAlias")] {
            let variable = format!("::{name}_var");
            builder = builder
                .variable(&variable, ty, none())
                .auto_property(name, ty, &variable);
        }
        builder.function(
            func("OnInit")
                .local("started", "Bool")
                .local("staged", "Bool")
                .local("held", "ObjectReference")
                .local("same", "Bool")
                .method("Start", id("::TheQuest_var"), "started", vec![])
                .method(
                    "SetCurrentStageID",
                    id("::TheQuest_var"),
                    "staged",
                    vec![int(STAGE)],
                )
                .method(
                    "ForceRefTo",
                    id("::TheAlias_var"),
                    "::nonevar",
                    vec![id("self")],
                )
                .method("GetReference", id("::TheAlias_var"), "held", vec![])
                .op(Opcode::CmpEq, [id("same"), id("held"), id("self")])
                .op(Opcode::JmpF, [id("started"), int(4)])
                .op(Opcode::JmpF, [id("staged"), int(3)])
                .op(Opcode::JmpF, [id("same"), int(2)])
                .global_call(
                    "Debug",
                    "Notification",
                    "::nonevar",
                    vec![string("started, staged and filled")],
                ),
        )
    }

    fn cell_of_quest_user(alias_form: &str) -> Arc<CellScripts> {
        Arc::new(CellScripts {
            placements: vec![placement("R", true)],
            scripts: HashMap::from([(
                "R".to_owned(),
                vec![AttachedScript {
                    name: "QuestUser".to_owned(),
                    properties: vec![
                        object_property("TheQuest", QUEST),
                        object_property("TheAlias", alias_form),
                    ],
                }],
            )]),
            ..CellScripts::default()
        })
    }

    fn quest_link() -> Linked {
        let mut link = link_with(base_types().add(quest_user()));
        let pod = with_alias(
            with_stage(quest(QUEST), STAGE as u16),
            1,
            AliasKind::Reference,
        );
        install(&mut link.sim, vec![pod, quest(OTHER_QUEST)]);
        link
    }

    #[test]
    fn a_script_starts_a_quest_sets_its_stage_and_fills_its_alias_in_the_quest_system() {
        let mut link = quest_link();
        let quest = QuestKey::new(QUEST);
        let alias = AliasKey::new(quest.clone(), 1);
        load(&mut link, &cell_of_quest_user(&alias.to_string()));

        let actions = run(&mut link);

        assert_eq!(actions, [message("started, staged and filled")]);
        assert_eq!(link.sim.quest_is_running(&quest), Ok(true));
        assert_eq!(link.sim.quest_get_current_stage_id(&quest), Ok(STAGE));
        assert_eq!(
            link.sim.ref_alias_get_reference(&alias),
            Ok(Some(ScriptRef {
                key: RefKey::new("R"),
                script_type: RefScriptType::ObjectReference,
            }))
        );
        assert_eq!(
            link.sim.quest_is_running(&QuestKey::new(OTHER_QUEST)),
            Ok(false)
        );
        assert_eq!(link.stats().unwrap().errors, 0);
    }

    #[test]
    fn a_native_naming_an_alias_the_quest_does_not_have_answers_its_default_and_counts_an_error() {
        let mut link = quest_link();
        load(&mut link, &cell_of_quest_user("0A0001:Test.esm#alias9"));

        let actions = run(&mut link);

        assert_eq!(actions, []);
        assert_eq!(
            link.sim.quest_get_current_stage_id(&QuestKey::new(QUEST)),
            Ok(STAGE)
        );
        assert_eq!(link.stats().unwrap().errors, 2);
    }

    fn alias_value(name: &str, quest: &str, alias_id: i32) -> PropertyInput {
        PropertyInput {
            name: name.to_owned(),
            value: PropertyValue::Object {
                form: quest.to_owned(),
                alias: Some(alias_id),
            },
        }
    }

    fn cell_with(script: &str, properties: Vec<PropertyInput>) -> Arc<CellScripts> {
        Arc::new(CellScripts {
            placements: vec![placement("R", true)],
            scripts: HashMap::from([(
                "R".to_owned(),
                vec![AttachedScript {
                    name: script.to_owned(),
                    properties,
                }],
            )]),
            ..CellScripts::default()
        })
    }

    fn form_type(link: &Linked, key: &str) -> String {
        let machine = link.vm.as_ref().unwrap().machine();
        let form = machine
            .world
            .forms
            .find(&super::super::identity(key))
            .expect("a known form");
        machine
            .world
            .forms
            .get(form)
            .known_type()
            .expect("a known type")
            .to_string()
    }

    #[test]
    fn an_alias_valued_property_is_the_alias_object_the_script_can_call() {
        let mut link = quest_link();
        let quest = QuestKey::new(QUEST);
        let alias = AliasKey::new(quest.clone(), 1);
        let properties = vec![
            object_property("TheQuest", QUEST),
            alias_value("TheAlias", QUEST, 1),
        ];
        load(&mut link, &cell_with("QuestUser", properties));

        let actions = run(&mut link);

        assert_eq!(actions, [message("started, staged and filled")]);
        assert_eq!(
            link.sim.ref_alias_get_reference(&alias),
            Ok(Some(ScriptRef {
                key: RefKey::new("R"),
                script_type: RefScriptType::ObjectReference,
            }))
        );
        assert_eq!(link.stats().unwrap().errors, 0);
    }

    #[test]
    fn quest_and_alias_values_are_typed_by_the_quest_system_whatever_the_script_declares() {
        let declares = ["TheQuest", "TheCollection", "TheReference"]
            .into_iter()
            .fold(
                script("Declares").parent("ObjectReference"),
                |builder, name| {
                    let ty = if name == "TheQuest" { "Quest" } else { "Alias" };
                    let variable = format!("::{name}_var");
                    builder
                        .variable(&variable, ty, none())
                        .auto_property(name, ty, &variable)
                },
            );
        let mut link = link_with(base_types().add(declares));
        let quest = with_alias(
            with_alias(quest(QUEST), 1, AliasKind::Reference),
            2,
            AliasKind::Collection,
        );
        install(&mut link.sim, vec![quest]);
        let properties = vec![
            object_property("TheQuest", QUEST),
            alias_value("TheCollection", QUEST, 2),
            alias_value("TheReference", QUEST, 1),
        ];
        load(&mut link, &cell_with("Declares", properties));

        run(&mut link);

        assert_eq!(form_type(&link, QUEST), "Quest");
        assert_eq!(
            form_type(&link, &format!("{QUEST}#alias2")),
            "RefCollectionAlias"
        );
        assert_eq!(
            form_type(&link, &format!("{QUEST}#alias1")),
            "ReferenceAlias"
        );
        assert_eq!(link.stats().unwrap().errors, 0);
    }

    #[test]
    fn an_alias_value_of_a_quest_the_system_does_not_know_still_holds_none() {
        let mut link = quest_link();
        let properties = vec![
            object_property("TheQuest", QUEST),
            alias_value("TheAlias", "0A0FFF:Test.esm", 1),
        ];
        load(&mut link, &cell_with("QuestUser", properties));

        run(&mut link);

        assert_eq!(
            link.vm.as_mut().unwrap().script_variable(
                &super::super::identity("R"),
                None,
                "QuestUser",
                "::TheAlias_var"
            ),
            ScriptVariable::Value(VariableValue::None)
        );
    }
}

mod quest_attach {
    //! The scripts of quests and aliases are attached from the quest system's listing.

    use super::quest_seam::{install, quest, with_alias};
    use super::*;
    use crate::assets::db::quests::AliasKind;
    use crate::assets::db::scripts::QuestAttachment;
    use crate::rendering::script_link::QuestScripts;

    const QUEST: &str = "0A0001:Test.esm";

    fn attachment(owner: &str, kind: &str, alias_id: Option<i64>, script: &str) -> QuestAttachment {
        QuestAttachment {
            owner: owner.to_owned(),
            kind: kind.to_owned(),
            alias_id,
            script: script.to_owned(),
            properties: Vec::new(),
        }
    }

    /// A script of `parent` that reports `text` when it starts.
    fn announcing(name: &str, parent: &str, text: &str) -> ObjectBuilder {
        script(name)
            .parent(parent)
            .function(notify(func("OnInit"), text))
    }

    fn scripted_quests() -> Linked {
        let scripts = base_types()
            .add(announcing("QuestScript", "Quest", "quest"))
            .add(announcing("FragmentScript", "Quest", "fragment"))
            .add(announcing("AliasScript", "ReferenceAlias", "alias"));
        let link = ScriptLink::new(
            scripts.source(),
            Box::new(ScriptedRandom::silent()),
            enables(),
            Duration::from_millis(1),
        )
        .with_quest_scripts(QuestScripts::from_attachments(vec![
            attachment(QUEST, "fragment", None, "FragmentScript"),
            attachment(QUEST, "alias", Some(1), "AliasScript"),
            attachment(QUEST, "quest", None, "QuestScript"),
            attachment("0A0F00:Test.esm", "fragment", None, "FragmentScript"),
        ]));
        let mut linked = started(link);
        let quests = with_alias(quest(QUEST), 1, AliasKind::Reference);
        install(&mut linked.sim, vec![quests]);
        linked
    }

    #[test]
    fn a_quest_gets_its_own_scripts_then_its_fragment_scripts_and_each_alias_its_own() {
        let mut link = scripted_quests();

        assert!(!link.quests_ready());
        let actions = run(&mut link);

        assert!(link.quests_ready());
        assert_eq!(
            actions,
            [message("quest"), message("fragment"), message("alias")]
        );
        assert_eq!(link.stats().unwrap().instances, 3);
        assert_eq!(link.stats().unwrap().errors, 0);
    }

    #[test]
    fn the_pass_attaches_one_script_object_per_step_and_the_quests_are_ready_when_their_oninit_ran()
    {
        let mut link = scripted_quests();

        link.tick_with_budget(0.0, &mut StepLimit { steps: 1 });
        assert!(!link.quests_ready(), "the alias still waits");

        link.tick_with_budget(0.0, &mut AttachesOnly);
        assert_eq!(link.vm.as_ref().unwrap().stats().instances, 3);
        assert!(!link.quests_ready(), "their OnInit still waits");

        run(&mut link);
        assert!(link.quests_ready());
    }

    #[test]
    fn the_oninit_stacks_that_the_frame_never_started_keep_their_quests_unready() {
        let mut link = scripted_quests();

        link.tick_with_budget(0.0, &mut StepLimit { steps: 2 });

        assert_eq!(link.vm.as_ref().unwrap().stats().instances, 3);
        assert!(!link.quests_ready(), "their OnInit never started");
    }

    #[test]
    fn scripts_off_have_nothing_to_wait_for() {
        let link = ScriptLink::off(EnableOverlay::default());

        assert!(link.quests_ready());
    }
}

mod new_game {
    //! The new game begins once the scripts of the quests and aliases are attached.

    use super::quest_seam::{install, quest, with_stage};
    use super::*;
    use crate::assets::db::conditions::{Comparand, CompareOp};
    use crate::assets::db::quests::{LogEntry, Quest};
    use crate::assets::db::scripts::QuestAttachment;
    use crate::conditions::GET_VM_QUEST_VARIABLE;
    use crate::conditions::test_support::{condition, record_param, text_param, with_params};
    use crate::rendering::new_game::begin_when_ready;
    use crate::rendering::script_link::QuestScripts;
    use crate::sim::QuestKey;

    const QUEST: &str = "0A0001:Test.esm";
    const START_GAME_ENABLED: u32 = 0x1;
    const STARTUP_STAGE: u32 = 0x2;
    const STAGE: u16 = 10;
    const COUNT: i32 = 3;

    /// A start-game quest whose start-up stage shows its log entry only while the quest's script
    /// variable `count` is [`COUNT`].
    fn start_game_quest() -> Quest {
        let mut quest = with_stage(quest(QUEST), STAGE);
        quest.flags = START_GAME_ENABLED;
        let stage = quest.stages.get_mut(&STAGE).unwrap();
        stage.flags = STARTUP_STAGE;
        stage.log_entries.push(LogEntry {
            row_id: 1,
            index: 0,
            flags: 0,
            text: None,
            next_quest: None,
            conditions: vec![with_params(
                condition(
                    GET_VM_QUEST_VARIABLE,
                    CompareOp::Equal,
                    Comparand::Value(COUNT as f32),
                ),
                record_param(QUEST),
                text_param("count"),
            )],
        });
        quest
    }

    fn counting_link() -> Linked {
        let counting = script("Counting")
            .parent("Quest")
            .variable("count", "Int", int(COUNT));
        let link = ScriptLink::new(
            base_types().add(counting).source(),
            Box::new(ScriptedRandom::silent()),
            enables(),
            Duration::from_millis(1),
        )
        .with_quest_scripts(QuestScripts::from_attachments(vec![QuestAttachment {
            owner: QUEST.to_owned(),
            kind: "quest".to_owned(),
            alias_id: None,
            script: "Counting".to_owned(),
            properties: Vec::new(),
        }]));
        let mut linked = closed(link);
        install(&mut linked.sim, vec![start_game_quest()]);
        linked
    }

    fn shows_entry(sim: &SimWorld) -> bool {
        let view = sim.quest_state(&QuestKey::new(QUEST)).expect("the quest");
        view.running && view.shown_entries.get(&STAGE) == Some(&0)
    }

    fn running(sim: &SimWorld) -> bool {
        sim.quest_is_running(&QuestKey::new(QUEST)) == Ok(true)
    }

    #[test]
    fn the_new_game_waits_for_the_attach_pass_and_the_init_and_then_reads_the_attach_time_variable()
    {
        let mut link = counting_link();
        let mut pending = true;
        begin_when_ready(
            &mut pending,
            &mut link.link,
            link.vm.as_ref(),
            &mut link.sim,
        );
        assert!(pending, "no script is attached yet");
        assert!(!running(&link.sim));

        link.tick_with_budget(0.0, &mut AttachesOnly);
        begin_when_ready(
            &mut pending,
            &mut link.link,
            link.vm.as_ref(),
            &mut link.sim,
        );
        assert!(pending, "the attached script's init still waits");

        run(&mut link);
        begin_when_ready(
            &mut pending,
            &mut link.link,
            link.vm.as_ref(),
            &mut link.sim,
        );

        assert!(!pending);
        assert!(shows_entry(&link.sim), "the condition read count == 3");
    }

    #[test]
    fn a_new_game_that_began_before_the_scripts_cannot_read_their_variables() {
        let mut sim = crate::sim::test_world::flat_world();
        install(&mut sim, vec![start_game_quest()]);
        let mut nothing = ScriptLink::off(EnableOverlay::default());
        let mut pending = true;

        begin_when_ready(&mut pending, &mut nothing, None, &mut sim);

        assert!(!pending);
        assert!(running(&sim), "the quest starts");
        assert!(!shows_entry(&sim), "its condition cannot be answered");
    }

    #[test]
    fn a_new_game_that_is_not_due_starts_nothing_and_one_that_began_does_not_begin_twice() {
        let mut link = counting_link();
        run(&mut link);
        let mut pending = false;

        begin_when_ready(
            &mut pending,
            &mut link.link,
            link.vm.as_ref(),
            &mut link.sim,
        );

        assert!(!running(&link.sim));
        pending = true;
        begin_when_ready(
            &mut pending,
            &mut link.link,
            link.vm.as_ref(),
            &mut link.sim,
        );
        link.sim
            .quest_stop(
                &QuestKey::new(QUEST),
                &crate::sim::ScriptContext::without_scripts(),
            )
            .unwrap();
        begin_when_ready(
            &mut pending,
            &mut link.link,
            link.vm.as_ref(),
            &mut link.sim,
        );
        assert!(!running(&link.sim), "the second call did nothing");
    }
}

mod new_game_hold;

mod quest_events {
    //! What the quest system reports reaches the scripts of quests, aliases and fragments.

    use super::quest_seam::{install, quest, with_alias, with_stage};
    use super::*;
    use crate::assets::db::conditions::{Comparand, CompareOp};
    use crate::assets::db::quests::{AliasKind, LogEntry, Quest};
    use crate::assets::db::scripts::{QuestAttachment, ScriptFragment};
    use crate::conditions::GET_VM_QUEST_VARIABLE;
    use crate::conditions::test_support::{condition, record_param, text_param, with_params};
    use crate::rendering::script_link::{EventArg, QuestScripts, VmVariables, Work};
    use crate::sim::{AliasKey, QuestKey, RefKey, RefScriptType, ScriptContext, ScriptRef};

    const QUEST: &str = "0A0001:Test.esm";
    const COUNT: i32 = 3;
    const REFERENCE_ALIAS: u32 = 1;
    const COLLECTION_ALIAS: u32 = 2;

    fn say(f: FunctionBuilder, variable: &str) -> FunctionBuilder {
        f.ensure_local("::say", "String")
            .op(Opcode::Cast, [id("::say"), id(variable)])
            .global_call("Debug", "Notification", "::nonevar", vec![id("::say")])
    }

    fn handler(event: &str, text: &str) -> FunctionBuilder {
        notify(func(event), text)
    }

    fn quest_script() -> ObjectBuilder {
        let on_stage_set = func("OnStageSet")
            .param("auiStageID", "Int")
            .param("auiItemID", "Int");
        let on_stage_set = say(say(on_stage_set, "auiStageID"), "auiItemID");
        script("QuestScript")
            .parent("Quest")
            .variable("count", "Int", int(COUNT))
            .function(handler("OnInit", "attached"))
            .function(handler("OnQuestInit", "quest init"))
            .function(handler("OnQuestShutdown", "shutdown"))
            .function(handler("OnReset", "reset"))
            .function(on_stage_set)
    }

    fn set_stage(f: FunctionBuilder, stage: i32) -> FunctionBuilder {
        f.method(
            "SetCurrentStageID",
            id("self"),
            "::nonevar",
            vec![int(stage)],
        )
    }

    fn fragment_script() -> ObjectBuilder {
        script("FragmentScript")
            .parent("Quest")
            .function(handler("Fragment_10_0", "fragment 0"))
            .function(handler("Fragment_10_1", "fragment 1"))
            .function(set_stage(handler("Fragment_20_0", "chain 20"), 30))
            .function(handler("Fragment_30_0", "chain 30"))
    }

    fn alias_script() -> ObjectBuilder {
        script("AliasScript")
            .parent("ReferenceAlias")
            .function(handler("OnAliasInit", "alias init"))
            .function(
                handler("OnActivate", "alias activated").param("akActivator", "ObjectReference"),
            )
    }

    fn collection_script() -> ObjectBuilder {
        let on_activate = func("OnActivate")
            .param("akSenderRef", "ObjectReference")
            .param("akActivator", "ObjectReference")
            .local("nobody", "Bool")
            .op(Opcode::CmpEq, [id("nobody"), id("akSenderRef"), none()])
            .op(Opcode::JmpT, [id("nobody"), int(2)]);
        script("CollectionScript")
            .parent("RefCollectionAlias")
            .function(handler("OnAliasInit", "collection init"))
            .function(notify(on_activate, "collection heard its sender"))
    }

    fn attachment(kind: &str, alias_id: Option<i64>, script: &str) -> QuestAttachment {
        QuestAttachment {
            owner: QUEST.to_owned(),
            kind: kind.to_owned(),
            alias_id,
            script: script.to_owned(),
            properties: Vec::new(),
        }
    }

    fn fragment(stage: i64, entry: i64, function: &str) -> ScriptFragment {
        ScriptFragment {
            owner: QUEST.to_owned(),
            kind: "quest_stage".to_owned(),
            stage: Some(stage),
            stage_index: Some(entry),
            fragment_index: Some(0),
            flags: None,
            script: "FragmentScript".to_owned(),
            function: function.to_owned(),
        }
    }

    fn entry(index: u32, count: i32) -> LogEntry {
        LogEntry {
            row_id: i64::from(index) + 1,
            index,
            flags: 0,
            text: None,
            next_quest: None,
            conditions: vec![with_params(
                condition(
                    GET_VM_QUEST_VARIABLE,
                    CompareOp::Equal,
                    Comparand::Value(count as f32),
                ),
                record_param(QUEST),
                text_param("count"),
            )],
        }
    }

    fn open_entry(index: u32) -> LogEntry {
        LogEntry {
            conditions: Vec::new(),
            ..entry(index, 0)
        }
    }

    fn quest_with_stages() -> Quest {
        let mut quest = with_alias(
            with_stage(quest(QUEST), 10),
            REFERENCE_ALIAS,
            AliasKind::Reference,
        );
        quest = with_alias(quest, COLLECTION_ALIAS, AliasKind::Collection);
        quest = with_stage(with_stage(quest, 20), 30);
        // Stage 10 has two entries; only the second passes.
        quest.stages.get_mut(&10).unwrap().log_entries = vec![entry(0, 99), entry(1, COUNT)];
        quest.stages.get_mut(&20).unwrap().log_entries = vec![open_entry(0)];
        quest.stages.get_mut(&30).unwrap().log_entries = vec![open_entry(0)];
        quest
    }

    /// The quests' scripts attached (the quest's `OnInit` said so), nothing started.
    fn scripted() -> Linked {
        let scripts = base_types()
            .add(quest_script())
            .add(fragment_script())
            .add(alias_script())
            .add(collection_script());
        let link = ScriptLink::new(
            scripts.source(),
            Box::new(ScriptedRandom::silent()),
            enables(),
            Duration::from_millis(1),
        )
        .with_quest_scripts(QuestScripts::from_attachments(vec![
            attachment("quest", None, "QuestScript"),
            attachment("fragment", None, "FragmentScript"),
            attachment("alias", Some(1), "AliasScript"),
            attachment("alias", Some(2), "CollectionScript"),
        ]))
        .with_stage_fragments(vec![
            fragment(10, 0, "Fragment_10_0"),
            fragment(10, 1, "Fragment_10_1"),
            fragment(20, 0, "Fragment_20_0"),
            fragment(30, 0, "Fragment_30_0"),
        ]);
        let mut linked = started(link);
        install(&mut linked.sim, vec![quest_with_stages()]);
        assert_eq!(run(&mut linked), [message("attached")]);
        linked
    }

    /// Lends the quest system what a script native would: the machine's variables.
    fn with_scripts<T>(
        link: &mut Linked,
        call: impl FnOnce(&mut SimWorld, &ScriptContext<'_>) -> T,
    ) -> T {
        let vm = link.vm.as_ref().unwrap();
        call(
            &mut link.sim,
            &ScriptContext {
                variables: &VmVariables(vm),
            },
        )
    }

    fn start_quest(link: &mut Linked) {
        with_scripts(link, |sim, scripts| {
            sim.quest_start(&QuestKey::new(QUEST), scripts)
        })
        .unwrap();
    }

    fn started_quest() -> Linked {
        let mut link = scripted();
        start_quest(&mut link);
        assert_eq!(run(&mut link), [message("quest init")]);
        link
    }

    fn texts(link: &mut Linked) -> Vec<EngineAction> {
        let actions = run(link);
        let stats = link.stats().unwrap();
        assert_eq!(stats.errors, 0, "{:?}", stats.errors_by_kind);
        actions
    }

    fn reference(key: &str) -> ScriptRef {
        ScriptRef {
            key: RefKey::new(key),
            script_type: RefScriptType::ObjectReference,
        }
    }

    fn alias(id: u32) -> AliasKey {
        AliasKey::new(QuestKey::new(QUEST), id)
    }

    #[test]
    fn event_arguments_arrive_as_the_types_they_were_built_as() {
        let mut on_probe = func("OnProbe")
            .param("count", "Int")
            .param("flag", "Bool")
            .param("ratio", "Float")
            .param("text", "String")
            .param("quest", "Quest")
            .local("running", "Bool");
        for variable in ["count", "flag", "ratio", "text"] {
            on_probe = say(on_probe, variable);
        }
        let on_probe = say(
            on_probe.method("IsRunning", id("quest"), "running", vec![]),
            "running",
        );
        let probe = script("Probe").parent("ObjectReference").function(on_probe);
        let mut link = link_with(base_types().add(probe));
        install(&mut link.sim, vec![quest(QUEST)]);
        link.sim
            .quest_start(&QuestKey::new(QUEST), &ScriptContext::without_scripts())
            .unwrap();
        load(&mut link, &cell(&["R"], &[("R", "Probe")]));

        link.post(
            "OnProbe",
            "R",
            vec![
                EventArg::Int(5),
                EventArg::Bool(true),
                EventArg::Float(0.5),
                EventArg::String("hi".to_owned()),
                EventArg::typed(QUEST, "Quest"),
            ],
            super::super::Cause::Engine,
        );

        assert_eq!(
            texts(&mut link),
            [
                message("5"),
                message("True"),
                message("0.500000"),
                message("hi"),
                message("True"),
            ]
        );
    }

    #[test]
    fn work_call_runs_the_named_function_with_its_arguments() {
        let target = script("Target")
            .parent("ObjectReference")
            .function(say(func("Take").param("count", "Int"), "count"));
        let mut link = link_with(base_types().add(target));
        load(&mut link, &cell(&["R"], &[("R", "Target")]));
        run(&mut link);

        link.queue.push_back(Work::Call {
            form: "R".to_owned(),
            script: "Target".to_owned(),
            function: "Take".to_owned(),
            args: vec![EventArg::Int(7)],
            cause: super::super::Cause::Engine,
            stage_of: None,
        });

        assert_eq!(texts(&mut link), [message("7")]);
    }

    #[test]
    fn a_started_quest_hears_onquestinit() {
        let mut link = scripted();

        start_quest(&mut link);

        assert_eq!(texts(&mut link), [message("quest init")]);
    }

    #[test]
    fn a_stage_set_runs_only_the_reported_entry_s_fragment_then_onstageset() {
        let mut link = started_quest();

        with_scripts(&mut link, |sim, scripts| {
            sim.quest_set_current_stage_id(&QuestKey::new(QUEST), 10, scripts)
        })
        .unwrap();

        assert_eq!(
            texts(&mut link),
            [message("fragment 1"), message("10"), message("1")]
        );
    }

    #[test]
    fn a_stage_chain_set_from_fragments_completes_in_one_frame() {
        let mut link = started_quest();
        with_scripts(&mut link, |sim, scripts| {
            sim.quest_set_current_stage_id(&QuestKey::new(QUEST), 20, scripts)
        })
        .unwrap();

        let actions = texts(&mut link);

        assert_eq!(
            actions,
            [
                message("chain 20"),
                message("20"),
                message("0"),
                message("chain 30"),
                message("30"),
                message("0"),
            ]
        );
    }

    #[test]
    fn a_filled_alias_hears_onaliasinit_and_a_collection_only_for_its_first_member() {
        let mut link = started_quest();

        link.sim
            .ref_alias_force_ref_to(&alias(REFERENCE_ALIAS), &reference("R"))
            .unwrap();
        link.sim
            .collection_add_ref(&alias(COLLECTION_ALIAS), &reference("R"))
            .unwrap();
        link.sim
            .collection_add_ref(&alias(COLLECTION_ALIAS), &reference("S"))
            .unwrap();

        assert_eq!(
            texts(&mut link),
            [message("alias init"), message("collection init")]
        );
    }

    #[test]
    fn an_event_of_a_reference_reaches_the_script_of_the_alias_holding_it() {
        let mut link = started_quest();
        link.sim
            .ref_alias_force_ref_to(&alias(REFERENCE_ALIAS), &reference("R"))
            .unwrap();
        run(&mut link);

        link.activate("R", Some(&player_form().identity));

        assert_eq!(texts(&mut link), [message("alias activated")]);
    }

    #[test]
    fn a_collection_alias_hears_the_event_with_the_reference_as_its_sender() {
        let mut link = started_quest();
        link.sim
            .collection_add_ref(&alias(COLLECTION_ALIAS), &reference("R"))
            .unwrap();
        run(&mut link);

        link.activate("R", Some(&player_form().identity));

        assert_eq!(texts(&mut link), [message("collection heard its sender")]);
    }

    #[test]
    fn a_reference_an_alias_let_go_no_longer_reaches_it() {
        let mut link = started_quest();
        link.sim
            .ref_alias_force_ref_to(&alias(REFERENCE_ALIAS), &reference("R"))
            .unwrap();
        run(&mut link);
        link.sim.ref_alias_clear(&alias(REFERENCE_ALIAS)).unwrap();
        run(&mut link);

        link.activate("R", Some(&player_form().identity));

        assert_eq!(texts(&mut link), []);
    }

    #[test]
    fn a_reset_lets_the_shutdown_run_before_the_scripts_are_attached_again() {
        let mut link = started_quest();

        with_scripts(&mut link, |sim, scripts| {
            sim.quest_reset(&QuestKey::new(QUEST), scripts)
        })
        .unwrap();

        // Whether the quest system starts the quest again afterwards is its own rule: only the
        // order up to the new instance's `OnReset` is the wiring's.
        let actions = texts(&mut link);
        assert_eq!(
            actions[..3],
            [message("shutdown"), message("attached"), message("reset")]
        );
    }

    #[test]
    fn an_event_a_resumed_script_raises_is_handled_in_the_frame_it_resumed() {
        let stops_after_waiting = script("StopsAfterWaiting")
            .parent("Quest")
            .function(
                func("OnQuestInit")
                    .global_call(
                        "Utility",
                        "Wait",
                        "::nonevar",
                        vec![crate::papyrus::test_pex::float(1.0)],
                    )
                    .method("Stop", id("self"), "::nonevar", Vec::new()),
            )
            .function(handler("OnQuestShutdown", "shutdown"));
        let link = ScriptLink::new(
            base_types().add(stops_after_waiting).source(),
            Box::new(ScriptedRandom::silent()),
            enables(),
            Duration::from_millis(1),
        )
        .with_quest_scripts(QuestScripts::from_attachments(vec![attachment(
            "quest",
            None,
            "StopsAfterWaiting",
        )]));
        let mut linked = started(link);
        install(&mut linked.sim, vec![quest(QUEST)]);
        run(&mut linked);
        start_quest(&mut linked);
        assert_eq!(run(&mut linked), []);

        let actions = linked.tick_with_budget(2.0, &mut InstructionBudget::new(100_000));

        assert_eq!(actions, [message("shutdown")]);
    }

    mod attack {
        //! Defects in how the quest system's events reach the scripts.

        use super::*;
        use crate::rendering::script_link::MIN_TRANSLATED_PER_FRAME;
        use crate::sim::LocationKey;

        const LOCATION_ALIAS: u32 = 3;

        fn custom(
            scripts: Vec<ObjectBuilder>,
            attachments: Vec<QuestAttachment>,
            quest: Quest,
        ) -> Linked {
            let mut types = base_types();
            for script in scripts {
                types = types.add(script);
            }
            let link = ScriptLink::new(
                types.source(),
                Box::new(ScriptedRandom::silent()),
                enables(),
                Duration::from_millis(1),
            )
            .with_quest_scripts(QuestScripts::from_attachments(attachments));
            let mut linked = started(link);
            install(&mut linked.sim, vec![quest]);
            run(&mut linked);
            linked
        }

        fn quest_scripts_on(script_name: &str) -> Vec<QuestAttachment> {
            vec![attachment("quest", None, script_name)]
        }

        /// A quest whose reset waits for a shutdown handler that sleeps `shutdown_wait` seconds.
        fn parked_reset(shutdown_wait: f32) -> Linked {
            let waiter = script("Waiter")
                .parent("Quest")
                .function(func("OnQuestShutdown").global_call(
                    "Utility",
                    "Wait",
                    "::nonevar",
                    vec![crate::papyrus::test_pex::float(shutdown_wait)],
                ))
                .function(handler("OnReset", "reset"))
                .function(handler("OnQuestInit", "quest init"));
            let mut link = custom(vec![waiter], quest_scripts_on("Waiter"), quest(QUEST));
            start_quest(&mut link);
            run(&mut link);
            with_scripts(&mut link, |sim, scripts| {
                sim.quest_stop(&QuestKey::new(QUEST), scripts)
            })
            .unwrap();
            link.tick_with_budget(0.0, &mut InstructionBudget::new(100_000));
            with_scripts(&mut link, |sim, scripts| {
                sim.quest_reset(&QuestKey::new(QUEST), scripts)
            })
            .unwrap();
            link.tick_with_budget(0.5, &mut InstructionBudget::new(100_000));
            assert!(
                !link.resets.is_empty(),
                "the reset did not wait for the shutdown"
            );
            link
        }
        #[test]
        fn an_alias_filled_just_before_an_activation_still_hears_it_after_its_init() {
            let mut link = started_quest();
            link.sim
                .ref_alias_force_ref_to(&alias(REFERENCE_ALIAS), &reference("R"))
                .unwrap();

            link.activate("R", Some(&player_form().identity));

            assert_eq!(
                texts(&mut link),
                [message("alias init"), message("alias activated")]
            );
        }

        #[test]
        fn a_location_alias_fill_runs_onaliasinit() {
            let script = script("LocScript")
                .parent("LocationAlias")
                .function(handler("OnAliasInit", "location init"));
            let quest = with_alias(quest(QUEST), LOCATION_ALIAS, AliasKind::Location);
            let mut attachments = quest_scripts_on("QuestScript");
            attachments.push(attachment(
                "alias",
                Some(i64::from(LOCATION_ALIAS)),
                "LocScript",
            ));
            let mut link = custom(vec![quest_script(), script], attachments, quest);
            start_quest(&mut link);
            run(&mut link);

            link.sim
                .location_alias_force_location_to(
                    &AliasKey::new(QuestKey::new(QUEST), LOCATION_ALIAS),
                    &LocationKey::new("0B0001:Test.esm"),
                )
                .unwrap();

            assert_eq!(texts(&mut link), [message("location init")]);
        }

        #[test]
        fn an_alias_hears_onaliasshutdown_when_its_quest_stops_not_when_it_is_cleared() {
            let script = script("ShutScript")
                .parent("ReferenceAlias")
                .function(handler("OnAliasShutdown", "alias shutdown"));
            let mut attachments = quest_scripts_on("QuestScript");
            attachments.push(attachment("alias", Some(1), "ShutScript"));
            let mut link = custom(
                vec![quest_script(), script],
                attachments,
                quest_with_stages(),
            );
            start_quest(&mut link);
            run(&mut link);
            link.sim
                .ref_alias_force_ref_to(&alias(REFERENCE_ALIAS), &reference("R"))
                .unwrap();
            run(&mut link);

            link.sim.ref_alias_clear(&alias(REFERENCE_ALIAS)).unwrap();
            assert_eq!(texts(&mut link), []);

            link.sim
                .ref_alias_force_ref_to(&alias(REFERENCE_ALIAS), &reference("R"))
                .unwrap();
            run(&mut link);
            with_scripts(&mut link, |sim, scripts| {
                sim.quest_stop(&QuestKey::new(QUEST), scripts)
            })
            .unwrap();
            assert_eq!(
                texts(&mut link),
                [message("alias shutdown"), message("shutdown")]
            );
        }

        fn waiter() -> ObjectBuilder {
            script("Waiter")
                .parent("Quest")
                .function(func("OnQuestInit").global_call(
                    "Utility",
                    "Wait",
                    "::nonevar",
                    vec![crate::papyrus::test_pex::float(1.0e9)],
                ))
        }

        /// A quest script whose `OnQuestInit` waits for the `Stage2` animation of the reference `W`.
        fn animation_waiter() -> (ObjectBuilder, Vec<QuestAttachment>) {
            let waiter = script("AnimWaiter")
                .parent("Quest")
                .variable("::Target_var", "ObjectReference", none())
                .auto_property("Target", "ObjectReference", "::Target_var")
                .function(func("OnQuestInit").local("ok", "Bool").method(
                    "PlayAnimationAndWait",
                    id("::Target_var"),
                    "ok",
                    vec![string("Stage2"), string("TransitionComplete")],
                ));
            let mut attachments = quest_scripts_on("AnimWaiter");
            attachments[0].properties = vec![object_property("Target", "W", None)];
            (waiter, attachments)
        }

        #[test]
        fn a_reset_that_ends_a_stack_waiting_on_an_animation_drops_its_wait_in_that_frame() {
            let (waiter, attachments) = animation_waiter();
            let mut link = custom(vec![waiter], attachments, quest(QUEST));
            start_quest(&mut link);
            let token = run(&mut link)
                .into_iter()
                .find_map(|action| match action {
                    EngineAction::PlayAnimationAndWait { token, .. } => Some(token),
                    _ => None,
                })
                .expect("the quest script waits on W");
            assert!(link.animation_waits.is_waiting(token));

            with_scripts(&mut link, |sim, scripts| {
                sim.quest_reset(&QuestKey::new(QUEST), scripts)
            })
            .unwrap();
            let mut frames = 0;
            loop {
                link.tick(1.0);
                frames += 1;
                if link.resets.is_empty() {
                    break;
                }
                assert!(frames < 20, "the reset never ran");
            }

            assert!(
                !link.animation_waits.is_waiting(token),
                "the wait goes in the frame its stack ends"
            );
        }

        /// The quest starts and is reset before a frame long enough for the reset to stop waiting:
        /// in that frame `OnQuestInit` asks for the animation, and the reset ends its stack. The
        /// animation still plays, as the call was made; only its wait goes.
        #[test]
        fn a_stack_that_a_reset_ends_in_the_frame_it_asked_for_an_animation_plays_it_without_a_wait()
         {
            let (waiter, attachments) = animation_waiter();
            let mut link = custom(vec![waiter], attachments, quest(QUEST));
            start_quest(&mut link);
            with_scripts(&mut link, |sim, scripts| {
                sim.quest_reset(&QuestKey::new(QUEST), scripts)
            })
            .unwrap();

            let (actions, log) = super::super::animation_wait::log_while(|| {
                let actions = link.tick(2.0 * crate::rendering::script_link::RESET_PATIENCE);
                for action in &actions {
                    if let EngineAction::PlayAnimationAndWait { token, .. } = action {
                        link.animation_wait_started(
                            *token,
                            WaitStart::NotPlayed("test".to_owned()),
                        );
                    }
                }
                actions
            });

            assert!(link.resets.is_empty(), "the reset ran in that frame");
            let plain = EngineAction::PlayAnimation {
                reference: "W".to_owned(),
                clip: "Stage2".to_owned(),
            };
            assert_eq!(
                actions.iter().filter(|action| **action == plain).count(),
                1,
                "{actions:?}"
            );
            let asked = actions
                .iter()
                .filter(|action| matches!(action, EngineAction::PlayAnimationAndWait { .. }))
                .count();
            assert!(
                asked <= 1,
                "only the attached-again script waits: {actions:?}"
            );
            assert!(
                log.lines().iter().any(|line| line.contains(
                    "PlayAnimationAndWait(\"Stage2\") by AnimWaiter.OnQuestInit on W: the script stack ended in the frame it asked, the animation plays without a wait"
                )),
                "{:?}",
                log.lines()
            );
            assert_eq!(log.lines_at(tracing::Level::WARN), Vec::<String>::new());
        }

        #[test]
        fn a_reset_does_not_wait_for_ever_for_a_stack_that_waits() {
            let mut link = custom(vec![waiter()], quest_scripts_on("Waiter"), quest(QUEST));
            start_quest(&mut link);
            run(&mut link);

            with_scripts(&mut link, |sim, scripts| {
                sim.quest_reset(&QuestKey::new(QUEST), scripts)
            })
            .unwrap();
            for _ in 0..10 {
                link.tick(1.0);
            }

            assert!(link.resets.is_empty(), "the reset is still parked");
        }

        #[test]
        fn a_reset_waits_for_a_shutdown_that_finishes_within_one_long_frame() {
            let shutdown = script("Waiter")
                .parent("Quest")
                .function(notify(
                    func("OnQuestShutdown").global_call(
                        "Utility",
                        "Wait",
                        "::nonevar",
                        vec![crate::papyrus::test_pex::float(1.0)],
                    ),
                    "shutdown finished",
                ))
                .function(handler("OnReset", "reset"));
            let mut link = custom(vec![shutdown], quest_scripts_on("Waiter"), quest(QUEST));
            start_quest(&mut link);
            run(&mut link);
            with_scripts(&mut link, |sim, scripts| {
                sim.quest_stop(&QuestKey::new(QUEST), scripts)
            })
            .unwrap();
            link.tick(0.0);
            with_scripts(&mut link, |sim, scripts| {
                sim.quest_reset(&QuestKey::new(QUEST), scripts)
            })
            .unwrap();
            link.tick(0.0);

            let actions = link.tick(10.0);

            assert!(
                actions.contains(&message("shutdown finished")),
                "the reset counted the frame before the scripts ran it: {actions:?}"
            );
        }

        const QUESTS_STARTED: usize = 20;

        /// A released link whose `count` quests were all started, their events waiting to be
        /// translated.
        fn link_with_started_quests(count: usize) -> Linked {
            let keys: Vec<String> = (0..count)
                .map(|index| format!("0A02{index:02X}:Test.esm"))
                .collect();
            let link = ScriptLink::new(
                base_types().source(),
                Box::new(ScriptedRandom::silent()),
                enables(),
                Duration::from_millis(1),
            )
            .with_quest_scripts(QuestScripts::from_attachments(Vec::new()));
            let mut linked = started(link);
            install(&mut linked.sim, keys.iter().map(|key| quest(key)).collect());
            run(&mut linked);
            for key in &keys {
                with_scripts(&mut linked, |sim, scripts| {
                    sim.quest_start(&QuestKey::new(key.as_str()), scripts)
                })
                .unwrap();
            }
            linked
        }

        #[test]
        fn a_frame_whose_budget_is_spent_translates_exactly_the_floor_of_events_even_on_a_run_slice()
         {
            let mut link = link_with_started_quests(QUESTS_STARTED);
            assert!(
                link.sim.queued_quest_script_event_count() > 2 * MIN_TRANSLATED_PER_FRAME,
                "too few events waited for the floor to show"
            );

            link.tick_with_own_run_budget(
                0.0,
                &mut StepLimit { steps: 0 },
                Some(Duration::from_secs(60)),
            );

            assert_eq!(
                link.queued(),
                MIN_TRANSLATED_PER_FRAME,
                "the frame did not translate exactly the floor of events"
            );
        }
        #[test]
        fn an_event_posted_while_an_alias_held_the_reference_reaches_it_though_it_is_cleared_before_the_serve()
         {
            let mut link = started_quest();
            link.sim
                .ref_alias_force_ref_to(&alias(REFERENCE_ALIAS), &reference("R"))
                .unwrap();
            run(&mut link);

            link.activate("R", Some(&player_form().identity));
            link.sim.ref_alias_clear(&alias(REFERENCE_ALIAS)).unwrap();

            assert_eq!(texts(&mut link), [message("alias activated")]);
        }

        #[test]
        fn a_reset_waits_for_a_waiting_shutdown_to_finish() {
            let mut link = parked_reset(2.0);

            for _ in 0..4 {
                link.tick(1.0);
            }

            assert!(link.resets.is_empty());
        }

        /// Our engine's behaviour: were the release a frame late, `OnReset` and the work held
        /// behind the reset would reach the scripts a frame later.
        #[test]
        fn a_reset_is_released_in_the_frame_its_shutdown_ends_when_the_frame_also_served_other_work()
         {
            let mut link = parked_reset(2.0);
            link.activate("R", Some(&player_form().identity));

            let frame = link.tick_with_budget(2.0, &mut InstructionBudget::new(100_000));

            assert!(frame.contains(&message("reset")), "{frame:?}");
            assert!(
                link.resets.is_empty(),
                "the reset stayed parked a frame after its shutdown ended"
            );
            assert_eq!(link.queued(), 0, "the activation was not served");
        }

        /// Our engine's behaviour: were the release a frame late, scripts calling into the quest
        /// directly would reach its old instances for one more frame.
        #[test]
        fn a_reset_is_released_in_the_frame_its_shutdown_ends_when_the_frame_also_translated_an_event_for_it()
         {
            let mut link = parked_reset(2.0);
            start_quest(&mut link);
            assert_eq!(
                link.sim.queued_quest_script_event_count(),
                1,
                "the start did not record exactly one event"
            );

            let frame = link.tick_with_budget(2.0, &mut InstructionBudget::new(100_000));

            assert!(frame.contains(&message("reset")), "{frame:?}");
            assert!(frame.contains(&message("quest init")), "{frame:?}");
            assert!(
                link.resets.is_empty(),
                "the reset stayed parked a frame after its shutdown ended"
            );
        }

        #[test]
        fn a_reset_counts_the_game_time_of_a_frame_once_though_the_frame_ran_twice() {
            let mut link = parked_reset(100.0);
            link.activate("R", Some(&player_form().identity));

            let first = link.tick_with_budget(3.0, &mut InstructionBudget::new(100_000));
            assert_eq!(link.queued(), 0, "the activation was not served");
            let second = link.tick_with_budget(0.0, &mut InstructionBudget::new(100_000));

            assert!(
                !link.resets.is_empty(),
                "the reset was given up on before its patience of game time ended"
            );
            assert!(
                !first.contains(&message("reset")) && !second.contains(&message("reset")),
                "{first:?} {second:?}"
            );
        }

        #[test]
        fn a_sleeper_wakes_by_the_time_of_a_frame_once_though_the_frame_ran_the_machine_twice() {
            let sleeper = script("Sleeper").parent("Quest").function(notify(
                func("OnQuestInit").global_call(
                    "Utility",
                    "Wait",
                    "::nonevar",
                    vec![crate::papyrus::test_pex::float(1.0)],
                ),
                "woke",
            ));
            let mut link = custom(vec![sleeper], quest_scripts_on("Sleeper"), quest(QUEST));
            start_quest(&mut link);
            assert_eq!(run(&mut link), []);
            assert_eq!(
                link.vm.as_ref().unwrap().stats().stacks_alive,
                1,
                "the sleeper did not start"
            );
            link.activate("R", Some(&player_form().identity));

            let frame = link.tick_with_budget(0.6, &mut InstructionBudget::new(100_000));

            assert_eq!(link.queued(), 0, "the activation was not served");
            assert_eq!(frame, []);
            let later = link.tick_with_budget(0.5, &mut InstructionBudget::new(100_000));
            assert_eq!(later, [message("woke")]);
        }
    }
}

mod attack_binding_c {
    //! Defects found by attacking the quest binding.

    use super::quest_seam::{install, quest, with_stage};
    use super::*;
    use crate::assets::db::conditions::{Comparand, CompareOp};
    use crate::assets::db::quests::LogEntry;
    use crate::assets::db::scripts::QuestAttachment;
    use crate::conditions::GET_VM_QUEST_VARIABLE;
    use crate::conditions::test_support::{condition, record_param, text_param, with_params};
    use crate::rendering::new_game::begin_when_ready;
    use crate::rendering::script_link::QuestScripts;
    use crate::sim::QuestKey;

    const QUEST: &str = "0A0001:Test.esm";
    const STAGE: u16 = 10;
    const COUNT: i32 = 3;

    /// A start-game quest whose start-up stage shows its entry only while the quest's script
    /// variable `count` is [`COUNT`], and whose script sets `count` in `OnInit`.
    fn quest_whose_oninit_sets_the_variable() -> Linked {
        let mut start_quest = with_stage(quest(QUEST), STAGE);
        start_quest.flags = 0x1;
        let stage = start_quest.stages.get_mut(&STAGE).unwrap();
        stage.flags = 0x2;
        stage.log_entries.push(LogEntry {
            row_id: 1,
            index: 0,
            flags: 0,
            text: None,
            next_quest: None,
            conditions: vec![with_params(
                condition(
                    GET_VM_QUEST_VARIABLE,
                    CompareOp::Equal,
                    Comparand::Value(COUNT as f32),
                ),
                record_param(QUEST),
                text_param("count"),
            )],
        });
        let counting = script("Counting")
            .parent("Quest")
            .variable("count", "Int", int(0))
            .function(func("OnInit").op(Opcode::Assign, [id("count"), int(COUNT)]));
        let link = ScriptLink::new(
            base_types().add(counting).source(),
            Box::new(ScriptedRandom::silent()),
            enables(),
            Duration::from_millis(1),
        )
        .with_quest_scripts(QuestScripts::from_attachments(vec![QuestAttachment {
            owner: QUEST.to_owned(),
            kind: "quest".to_owned(),
            alias_id: None,
            script: "Counting".to_owned(),
            properties: Vec::new(),
        }]));
        let mut linked = closed(link);
        install(&mut linked.sim, vec![start_quest]);
        linked
    }

    /// Vanilla initialises a quest's scripts (`OnInit`) before the quest starts; here the new
    /// game begins the moment the pass is done, even when the frame's budget ended before the
    /// `OnInit` ran.
    #[test]
    fn the_new_game_reads_variables_after_the_oninit_of_the_attached_scripts_ran() {
        let mut link = quest_whose_oninit_sets_the_variable();
        let mut pending = true;

        link.tick_with_budget(0.0, &mut AttachesOnly);
        begin_when_ready(
            &mut pending,
            &mut link.link,
            link.vm.as_ref(),
            &mut link.sim,
        );
        assert!(pending, "the quest script's OnInit has not run");

        run(&mut link);
        begin_when_ready(
            &mut pending,
            &mut link.link,
            link.vm.as_ref(),
            &mut link.sim,
        );

        let view = link.sim.quest_state(&QuestKey::new(QUEST)).expect("quest");
        assert!(!pending);
        assert_eq!(view.shown_entries.get(&STAGE), Some(&0));
    }
}

mod quest_read_ahead {
    //! The quest and alias scripts are read ahead off the frame thread, and the attach pass
    //! starts when that is done.

    use super::quest_seam::{install, quest};
    use super::*;
    use crate::assets::db::scripts::QuestAttachment;
    use crate::assets::script_files::{
        QUEST_SCRIPTS, REFERENCE_SCRIPTS, SCRIPT_REACH, ScriptPrefetch,
    };
    use crate::rendering::script_link::QuestScripts;
    use crate::rendering::world_streamer::QuestScriptsRead;

    const QUEST: &str = "0A0001:Test.esm";

    fn scripts() -> Scripts {
        base_types().add(script("QuestBase").parent("Quest")).add(
            script("QuestScript")
                .parent("QuestBase")
                .function(notify(func("OnInit"), "quest")),
        )
    }

    #[test]
    fn the_pass_waits_for_the_read_ahead_and_then_links_from_memory() {
        let prefetch = Arc::new(ScriptPrefetch::new(scripts().source()));
        prefetch.read_ahead(REFERENCE_SCRIPTS.into_iter().chain(QUEST_SCRIPTS), 0);
        let read = QuestScriptsRead::default();
        let link = ScriptLink::new(
            Arc::clone(&prefetch),
            Box::new(ScriptedRandom::silent()),
            enables(),
            Duration::from_millis(1),
        )
        .with_quest_scripts(QuestScripts::from_attachments(vec![QuestAttachment {
            owner: QUEST.to_owned(),
            kind: "quest".to_owned(),
            alias_id: None,
            script: "QuestScript".to_owned(),
            properties: Vec::new(),
        }]))
        .with_quest_scripts_read(Arc::clone(&read));
        let mut link = started(link);
        install(&mut link.sim, vec![quest(QUEST)]);

        let waiting = run(&mut link);

        assert_eq!(waiting, []);
        assert!(!link.quests_ready(), "the scripts are not read ahead yet");
        assert_eq!(link.stats().unwrap().instances, 0);

        prefetch.read_ahead(["QuestScript"], SCRIPT_REACH);
        read.set(()).expect("set once");
        let attached = run(&mut link);

        assert_eq!(attached, [message("quest")]);
        assert!(link.quests_ready());
        assert_eq!(link.stats().unwrap().instances, 1);
        assert_eq!(
            prefetch.reads_on_demand(),
            0,
            "a script was read on the frame"
        );
    }

    /// The quest system and scripts of the converted install as the engine builds them at
    /// start-up, the scripts read ahead as the start-up thread reads them.
    pub(super) struct InstalledQuests {
        pub(super) link: Linked,
        pub(super) installed: InstalledCells,
        pub(super) prefetch: Arc<ScriptPrefetch<crate::assets::script_files::InstalledScripts>>,
    }

    pub(super) fn installed_quests() -> InstalledQuests {
        installed_quests_reading(false)
    }

    /// The link as the engine builds it for a new game; `persistent` reads the persistent
    /// references too, which the link then attaches.
    pub(super) fn installed_quests_reading(persistent: bool) -> InstalledQuests {
        use crate::assets::db::test_support::installed_database_path;
        use crate::game_flow::StartMode;
        let installed = InstalledCells::open_without_persistent();
        if persistent {
            installed.data.load_persistent(&installed.db);
        }
        installed.data.read_reference_scripts_ahead();
        installed.data.read_quest_scripts_ahead(&installed.db);
        let reads = crate::rendering::startup_reads::StartupDbReads::load(
            &installed_database_path(),
            StartMode::Direct,
        )
        .expect("the install's start-up reads");
        let prefetch = Arc::clone(&installed.data.prefetch);
        let mut link = closed(
            ScriptLink::new(
                Arc::clone(&prefetch),
                Box::new(crate::random::SplitMix64::new(1)),
                (
                    EnableOverlay::default(),
                    Arc::clone(&installed.data.enable_index),
                ),
                Duration::from_micros(1200),
            )
            .with_persistent_scripts(Arc::clone(&installed.data.persistent))
            .with_quest_scripts(QuestScripts::from_attachments(reads.quest_attachments))
            .with_stage_fragments(reads.script_fragments)
            .with_quest_scripts_read(Arc::clone(&installed.data.quest_scripts_read)),
        );
        link.sim.install_globals(reads.globals);
        link.sim.install_quests(
            Arc::new(reads.quest_catalog.expect("the install has quests")),
            reads.ref_types,
        );
        link.sim.install_world_facts(reads.world_facts);
        InstalledQuests {
            link,
            installed,
            prefetch,
        }
    }

    #[test]
    #[ignore = "wall-clock measurement, run by hand; needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
    fn real_install_the_quest_attach_pass_reads_no_file_on_the_frame_thread() {
        let mut session = installed_quests();
        let (mut frames, mut slowest) = (0_u32, Duration::ZERO);

        while !session.link.quests_ready() {
            let frame = std::time::Instant::now();
            session.link.tick_from(0.016, frame);
            slowest = slowest.max(frame.elapsed());
            frames += 1;
            assert!(frames < 200_000, "the quests never get ready");
        }

        let stats = session.link.stats().unwrap();
        println!(
            "quest scripts: ready after {frames} frames, slowest {slowest:?}, {} instances, {} errors, {} frame-thread reads, {} read-ahead scripts dropped for the 16 MiB cap",
            stats.instances,
            stats.errors,
            session.prefetch.reads_on_demand(),
            session.prefetch.dropped_for_size()
        );
        assert_eq!(session.prefetch.reads_on_demand(), 0);
    }

    #[test]
    #[ignore = "wall-clock measurement, run by hand; needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
    fn real_install_the_start_up_read_aheads_are_timed_apart() {
        use crate::assets::script_files::InstalledScripts;
        use crate::papyrus::{Name, PexFile, ScriptSource};
        let installed = InstalledCells::open_without_persistent();
        let timed = |label: &str, run: &dyn Fn() -> Option<(usize, usize)>| {
            let started = std::time::Instant::now();
            let counts = run();
            let (scripts, bytes) = counts.unwrap_or_default();
            println!(
                "{label}: {scripts} scripts, {bytes} bytes, {:?}",
                started.elapsed()
            );
        };
        timed("native types", &|| {
            let report = installed.data.read_reference_scripts_ahead();
            Some((report.scripts, report.bytes))
        });
        timed("quest, alias and fragment scripts", &|| {
            let report = installed.data.read_quest_scripts_ahead(&installed.db);
            Some((report.scripts, report.bytes))
        });
        timed("enable index", &|| {
            installed.data.load_enable_index(&installed.db);
            None
        });
        timed("persistent references", &|| {
            installed.data.load_persistent(&installed.db);
            None
        });

        let attachments = installed.db.get_quest_attachments().unwrap();
        let mut names: Vec<&str> = attachments.iter().map(|a| a.script.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        let root = crate::assets::resolve_asset_root(
            &crate::assets::AssetRootEnv::from_process(),
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
        )
        .unwrap();
        let files = InstalledScripts::new(&root);
        for threads in [1, 8, 1, 8] {
            let prefetch = ScriptPrefetch::new(InstalledScripts::new(&root));
            let started = std::time::Instant::now();
            let report = prefetch.read_ahead_across(&names, SCRIPT_REACH, threads);
            println!(
                "read-ahead on {threads} threads: {} scripts, {:?}",
                report.scripts,
                started.elapsed()
            );
        }
        let (mut read, mut parse, mut bytes_total) = (Duration::ZERO, Duration::ZERO, 0_usize);
        let mut slowest = (Duration::ZERO, "");
        for name in &names {
            let started = std::time::Instant::now();
            let bytes = files.load(name).unwrap_or_default();
            let read_took = started.elapsed();
            let started = std::time::Instant::now();
            let file = PexFile::parse(&bytes).ok();
            let _ = file.as_ref().and_then(|f| {
                f.object(&Name::new(name))
                    .map(crate::papyrus::pex::Object::referenced_scripts)
            });
            let parse_took = started.elapsed();
            read += read_took;
            parse += parse_took;
            bytes_total += bytes.len();
            slowest = slowest.max((read_took + parse_took, name));
        }
        println!(
            "{} distinct attached scripts, {bytes_total} bytes: file reads {read:?}, parse and outline {parse:?}, slowest {:?} ({})",
            names.len(),
            slowest.0,
            slowest.1
        );
    }

    /// Times the budget calls of one frame: the gap before each call is the work done since the
    /// previous one, so the longest gaps name the slow steps.
    struct Probe {
        inner: crate::papyrus::TimeBudget,
        last: std::time::Instant,
        gaps: Vec<(Duration, &'static str, usize)>,
        calls: usize,
    }

    impl Probe {
        fn new(started: std::time::Instant, budget: Duration) -> Self {
            Self {
                inner: crate::papyrus::TimeBudget::until(started + budget),
                last: started,
                gaps: Vec::new(),
                calls: 0,
            }
        }

        fn note(&mut self, kind: &'static str) {
            let now = std::time::Instant::now();
            self.gaps.push((now - self.last, kind, self.calls));
            self.calls += 1;
            self.last = now;
        }
    }

    impl Budget for Probe {
        fn take(&mut self) -> bool {
            self.note("run");
            self.inner.take()
        }

        fn take_step(&mut self) -> bool {
            self.note("step");
            self.inner.take_step()
        }
    }

    /// Where the frames after `begin_new_game` spend their time on the real install.
    #[test]
    #[ignore = "wall-clock measurement, run by hand; needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
    fn real_install_the_frames_after_the_new_game_begins_stay_within_the_budget() {
        let mut session = installed_quests();
        let mut frames = 0_u32;
        while !session.link.quests_ready() {
            session.link.tick(0.016);
            frames += 1;
            assert!(frames < 200_000, "the quests never get ready");
        }
        let link = &mut session.link;
        let begun = std::time::Instant::now();
        link.sim.set_quest_script_events(true);
        let mut pending = true;
        crate::rendering::new_game::begin_when_ready(
            &mut pending,
            &mut link.link,
            link.vm.as_ref(),
            &mut link.sim,
        );
        println!("begin_new_game: {:?}", begun.elapsed());
        let budget = Duration::from_micros(1200);
        for frame in 0..60 {
            let started = std::time::Instant::now();
            let mut probe = Probe::new(started, budget);
            link.tick_with_budget(0.016, &mut probe);
            let total = started.elapsed();
            probe.gaps.sort_by_key(|gap| std::cmp::Reverse(gap.0));
            println!(
                "frame {frame}: {total:?}, {} budget calls, queued {}, worst gaps {:?}",
                probe.calls,
                link.link.queued(),
                &probe.gaps[..probe.gaps.len().min(3)]
            );
        }
    }

    /// Seconds of script time the new game runs for in [`real_install_a_new_game_start_makes_no_screen_fade`].
    const NEW_GAME_SCRIPT_SECONDS: f32 = 300.0;
    const NEW_GAME_FRAME_SECONDS: f32 = 0.25;

    /// Starting the start-game quests, with their start-stage fragments and `OnInit`s, must not
    /// fade the screen: a shot of the new game would otherwise wait on, or be taken through, a
    /// cover no player asked for. Run with `OPENFO4_INSTALL_DIR=<install> cargo test --lib
    /// real_install_a_new_game_start_makes_no_screen_fade -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
    fn real_install_a_new_game_start_makes_no_screen_fade() {
        let _logs = printed_logs("openfo4::papyrus=warn");
        let mut session = installed_quests();
        let mut actions = Vec::new();
        let mut frames = 0_u32;
        while !session.link.quests_ready() {
            actions.extend(session.link.tick(0.016));
            frames += 1;
            assert!(frames < 200_000, "the quests never get ready");
        }
        let link = &mut session.link;
        link.sim.set_quest_script_events(true);
        let mut pending = true;
        crate::rendering::new_game::begin_when_ready(
            &mut pending,
            &mut link.link,
            link.vm.as_ref(),
            &mut link.sim,
        );
        assert!(!pending, "the new game did not begin");
        let executed_before = link.stats().unwrap().instructions_executed;

        let steps = (NEW_GAME_SCRIPT_SECONDS / NEW_GAME_FRAME_SECONDS) as u32;
        for step in 0..steps {
            let frame = link.tick_with_budget(
                NEW_GAME_FRAME_SECONDS,
                &mut InstructionBudget::new(1_000_000),
            );
            let fades: Vec<&EngineAction> = frame
                .iter()
                .filter(|action| matches!(action, EngineAction::FadeScreen(_)))
                .collect();
            assert!(
                fades.is_empty(),
                "a start-game quest fades the screen {:.2} s after the new game began: {fades:?}; change the tracing filter of this test to openfo4::papyrus=debug to see which script",
                step as f32 * NEW_GAME_FRAME_SECONDS
            );
            actions.extend(frame);
        }

        let stats = link.stats().unwrap();
        assert!(
            stats.instances > 0 && stats.instructions_executed > executed_before,
            "no quest script ran after the new game began ({} instances, {} instructions), so the absence of a fade proves nothing",
            stats.instances,
            stats.instructions_executed - executed_before
        );
        println!(
            "{} actions in {NEW_GAME_SCRIPT_SECONDS} s of script time, {} errors",
            actions.len(),
            stats.errors
        );
        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, EngineAction::FadeScreen(_))),
            "a start-game quest fades the screen before the new game began"
        );
    }
}

mod activation_order {
    use super::quest_seam::{install, quest, with_alias};
    use super::*;
    use crate::assets::db::placed_pose::PlacedPose;
    use crate::assets::db::quests::AliasKind;
    use crate::assets::db::scripts::QuestAttachment;
    use crate::assets::db::test_support::{
        FORCE_FIRST_PERSON_KEYWORD_KEY, WITH_FORCE_FIRST_PERSON_KEYWORD, database_with,
    };
    use crate::assets::furniture_catalog::{FurnitureCatalog, load_furniture_catalog};
    use crate::audio::test_support::SharedBuffer;
    use crate::rendering::activation::{Activation as DefaultAction, FurnitureUse, resolve};
    use crate::rendering::furniture_seat::tests::{PodWorld, Reached};
    use crate::rendering::furniture_seat::{
        FurnitureSeat, player_activates_furniture, seat_from, seats_the_player,
    };
    use crate::rendering::script_link::QuestScripts;
    use crate::rendering::script_link::activation_order::{
        ActivationHost, activate_then_default, run_deferred_default,
    };
    use crate::sim::quests::ScriptContext;
    use crate::sim::{QuestKey, RefKey, RefScriptType, ScriptRef};

    const FURNITURE_REF: &str = "0A5501:Test.esm";
    const ACTIVATOR_REF: &str = "0A5502:Test.esm";
    const QUEST: &str = "0A5503:Test.esm";
    const HEARD_ACTIVATION: &str = "the blocked reference heard its activation";

    #[derive(Debug, PartialEq)]
    enum Call {
        Verdict,
        Default(Option<String>),
    }

    struct RecordingHost {
        verdict: fn() -> Activation,
        calls: Vec<Call>,
    }

    impl RecordingHost {
        fn answering(verdict: fn() -> Activation) -> Self {
            Self {
                verdict,
                calls: Vec::new(),
            }
        }
    }

    impl ActivationHost for RecordingHost {
        fn script_verdict(&mut self, _key: &str, _activator: Option<&HostIdentity>) -> Activation {
            self.calls.push(Call::Verdict);
            (self.verdict)()
        }

        fn default_action(&mut self, _key: &str, activator: Option<&str>) {
            self.calls.push(Call::Default(activator.map(str::to_owned)));
        }
    }

    fn made_up_seat() -> FurnitureSeat {
        FurnitureSeat {
            reference: FURNITURE_REF.to_owned(),
            position: [10.0, 20.0, 30.0],
            rotation_z: 0.0,
            heading_degrees: 45.0,
            keywords: Vec::new(),
        }
    }

    /// The real link's verdict and the seam's own default action on a made-up furniture.
    struct LinkedFurnitureHost<'a> {
        link: &'a mut Linked,
        world: PodWorld,
        default_calls: u32,
    }

    impl<'a> LinkedFurnitureHost<'a> {
        fn over(link: &'a mut Linked) -> Self {
            let placement = PlacedPose {
                position: [10.0, 20.0, 30.0],
                rotation: [0.0; 3],
            };
            Self {
                link,
                world: PodWorld::new(placement).seating_on(made_up_seat()),
                default_calls: 0,
            }
        }

        fn seated(&self) -> Option<PlayerFurniture> {
            self.world.sim.player_furniture()
        }
    }

    impl ActivationHost for LinkedFurnitureHost<'_> {
        fn script_verdict(&mut self, key: &str, activator: Option<&HostIdentity>) -> Activation {
            self.link.link.activate(key, activator)
        }

        fn default_action(&mut self, key: &str, _activator: Option<&str>) {
            self.default_calls += 1;
            player_activates_furniture(&mut self.world, key);
        }
    }

    fn seated_in_the_furniture() -> PlayerFurniture {
        PlayerFurniture {
            reference: FURNITURE_REF.to_owned(),
            phase: FurniturePhase::Seated,
        }
    }

    /// Blocks its reference when it hears the activation.
    fn blocks_when_activated() -> ObjectBuilder {
        script("BlocksWhenActivated")
            .parent("ObjectReference")
            .function(
                func("OnActivate")
                    .param("akActionRef", "ObjectReference")
                    .method(
                        "BlockActivation",
                        id("self"),
                        "::nonevar",
                        vec![boolean(true), boolean(false)],
                    ),
            )
    }

    /// Blocks its reference at init, before any activation, and hears activations.
    fn blocked_from_the_start_and_listening() -> ObjectBuilder {
        script("BlockedAndListening")
            .parent("ObjectReference")
            .function(func("OnInit").method(
                "BlockActivation",
                id("self"),
                "::nonevar",
                vec![boolean(true), boolean(false)],
            ))
            .function(notify(
                func("OnActivate").param("akActionRef", "ObjectReference"),
                HEARD_ACTIVATION,
            ))
    }

    /// Activates its linked reference as the player with the default-processing-only flag `flag`
    /// and, when `then_block`, blocks it in the same run.
    fn activates_linked(name: &str, flag: bool, then_block: bool) -> ObjectBuilder {
        let activate = func("OnActivate")
            .param("akActionRef", "ObjectReference")
            .local("::player", "Actor")
            .local("::linked", "ObjectReference")
            .global_call("Game", "GetPlayer", "::player", vec![])
            .method("GetLinkedRef", id("self"), "::linked", vec![none()])
            .method(
                "Activate",
                id("::linked"),
                "::nonevar",
                vec![id("::player"), boolean(flag)],
            );
        let body = if then_block {
            activate.method(
                "BlockActivation",
                id("::linked"),
                "::nonevar",
                vec![boolean(true), boolean(false)],
            )
        } else {
            activate
        };
        script(name).parent("ObjectReference").function(body)
    }

    fn blocks_at_alias_init() -> ObjectBuilder {
        script("BlocksAtAliasInit")
            .parent("ReferenceAlias")
            .function(
                func("OnAliasInit")
                    .local("held", "ObjectReference")
                    .method("GetReference", id("self"), "held", vec![])
                    .method(
                        "BlockActivation",
                        id("held"),
                        "::nonevar",
                        vec![boolean(true), boolean(true)],
                    ),
            )
    }

    fn combined_cell(furniture_script: Option<&str>, activator_script: &str) -> Arc<CellScripts> {
        let mut scripts =
            HashMap::from([(ACTIVATOR_REF.to_owned(), vec![attached(activator_script)])]);
        if let Some(name) = furniture_script {
            scripts.insert(FURNITURE_REF.to_owned(), vec![attached(name)]);
        }
        Arc::new(CellScripts {
            placements: vec![
                placement(ACTIVATOR_REF, true),
                placement(FURNITURE_REF, true),
            ],
            scripts,
            linked: HashMap::from([(ACTIVATOR_REF.to_owned(), link(FURNITURE_REF))]),
            ..CellScripts::default()
        })
    }
    fn link_of_the_furniture_blocking_on_activation() -> Linked {
        let mut linked = link_with(base_types().add(blocks_when_activated()));
        load(
            &mut linked,
            &cell(&[FURNITURE_REF], &[(FURNITURE_REF, "BlocksWhenActivated")]),
        );
        run(&mut linked);
        linked
    }

    fn link_of_a_blocked_furniture_and_its_activator(
        activator: ObjectBuilder,
        activator_name: &str,
    ) -> Linked {
        let mut linked = link_with(
            base_types()
                .add(blocked_from_the_start_and_listening())
                .add(activator),
        );
        load(
            &mut linked,
            &combined_cell(Some("BlockedAndListening"), activator_name),
        );
        run(&mut linked);
        linked
    }

    fn the_player() -> HostIdentity {
        player_form().identity
    }

    #[test]
    fn a_default_verdict_asks_the_host_for_the_default_action_once_after_the_verdict() {
        let mut host = RecordingHost::answering(|| Activation::Default);

        activate_then_default(&mut host, FURNITURE_REF, Some(&the_player()));

        assert_eq!(
            host.calls,
            [Call::Verdict, Call::Default(Some(the_player().key.clone()))]
        );
    }

    #[test]
    fn a_blocked_verdict_never_asks_the_host_for_the_default_action() {
        let mut host = RecordingHost::answering(|| Activation::Blocked);

        activate_then_default(&mut host, FURNITURE_REF, Some(&the_player()));

        assert_eq!(host.calls, [Call::Verdict]);
    }

    #[test]
    fn an_inert_verdict_never_asks_the_host_for_the_default_action() {
        let mut host = RecordingHost::answering(|| Activation::Inert);

        activate_then_default(&mut host, FURNITURE_REF, Some(&the_player()));

        assert_eq!(host.calls, [Call::Verdict]);
    }

    #[test]
    fn a_deferred_default_asks_the_host_for_the_default_action_once_and_never_for_a_verdict() {
        let mut host = RecordingHost::answering(|| Activation::Blocked);

        run_deferred_default(&mut host, FURNITURE_REF, Some(&the_player().key));

        assert_eq!(host.calls, [Call::Default(Some(the_player().key.clone()))]);
    }

    /// `Err` names what the order got wrong; the activation under test runs on a link whose
    /// furniture blocks itself in the handler of this very activation.
    fn the_default_ran_first_and_the_block_came_after(
        activate: impl FnOnce(&mut LinkedFurnitureHost<'_>),
    ) -> Result<(), String> {
        let mut linked = link_of_the_furniture_blocking_on_activation();
        let mut host = LinkedFurnitureHost::over(&mut linked);

        activate(&mut host);

        if host.seated() != Some(seated_in_the_furniture()) {
            return Err(format!("not seated at the return: {:?}", host.seated()));
        }
        if host.link.link.world.blocked(FURNITURE_REF).is_some() {
            return Err("the block had landed before the default action ran".to_owned());
        }
        run(host.link);
        if host.seated() != Some(seated_in_the_furniture()) {
            return Err(format!("the block undid the entry: {:?}", host.seated()));
        }
        if host.link.link.world.blocked(FURNITURE_REF).is_none() {
            return Err("the handler's block never landed".to_owned());
        }
        if host.default_calls != 1 {
            return Err(format!("{} default actions ran", host.default_calls));
        }
        Ok(())
    }

    fn activate_with_the_block_applied_first(
        host: &mut LinkedFurnitureHost<'_>,
        key: &str,
        activator: Option<&HostIdentity>,
    ) {
        if host.script_verdict(key, activator) == Activation::Default {
            run(host.link);
            if host.link.link.world.blocked(key).is_none() {
                host.default_action(key, activator.map(|activator| activator.key.as_str()));
            }
        }
    }

    #[test]
    fn a_block_set_by_the_handler_of_the_same_key_activation_does_not_pre_empt_its_default_action()
    {
        let outcome = the_default_ran_first_and_the_block_came_after(|host| {
            activate_then_default(host, FURNITURE_REF, Some(&the_player()));
        });

        assert_eq!(outcome, Ok(()));
    }

    #[test]
    fn the_order_assertion_fails_against_the_variant_that_applies_the_block_before_the_default_action()
     {
        let outcome = the_default_ran_first_and_the_block_came_after(|host| {
            activate_with_the_block_applied_first(host, FURNITURE_REF, Some(&the_player()));
        });

        assert!(outcome.is_err(), "the assertion has no teeth: {outcome:?}");
    }

    #[test]
    fn a_block_landing_between_the_check_and_the_default_action_of_a_script_activation_does_not_pre_empt_it()
     {
        let mut linked = link_with(
            base_types()
                .add(blocks_when_activated())
                .add(activates_linked("ActivatesThenBlocks", false, true)),
        );
        load(&mut linked, &combined_cell(None, "ActivatesThenBlocks"));
        run(&mut linked);
        linked.activate(ACTIVATOR_REF, Some(&the_player()));

        let actions = run(&mut linked);

        let [EngineAction::DefaultActivation { key, activator }] = &actions[..] else {
            panic!("{actions:?}");
        };
        assert!(linked.link.world.blocked(FURNITURE_REF).is_some());
        let mut host = LinkedFurnitureHost::over(&mut linked);
        run_deferred_default(&mut host, key, activator.as_deref());
        assert_eq!(host.seated(), Some(seated_in_the_furniture()));
        assert_eq!(host.default_calls, 1);
    }

    #[test]
    fn a_blocked_reference_gets_no_default_action_and_the_host_is_not_asked() {
        let mut linked = alias_blocked_link();
        let mut host = LinkedFurnitureHost::over(&mut linked);

        activate_then_default(&mut host, FURNITURE_REF, Some(&the_player()));

        assert_eq!(host.default_calls, 0);
        assert_eq!(host.seated(), None);
        assert_eq!(host.world.reached, []);
    }

    fn alias_blocked_link() -> Linked {
        let scripts = base_types().add(blocks_at_alias_init());
        let link = ScriptLink::new(
            scripts.source(),
            Box::new(ScriptedRandom::silent()),
            enables(),
            Duration::from_millis(1),
        )
        .with_quest_scripts(QuestScripts::from_attachments(vec![QuestAttachment {
            owner: QUEST.to_owned(),
            kind: "alias".to_owned(),
            alias_id: Some(1),
            script: "BlocksAtAliasInit".to_owned(),
            properties: Vec::new(),
        }]));
        let mut linked = started(link);
        install(
            &mut linked.sim,
            vec![with_alias(quest(QUEST), 1, AliasKind::Reference)],
        );
        linked
            .sim
            .quest_start(
                &QuestKey::new(QUEST),
                &crate::sim::ScriptContext::without_scripts(),
            )
            .unwrap();
        run(&mut linked);
        let furniture = ScriptRef {
            key: RefKey::new(FURNITURE_REF),
            script_type: RefScriptType::ObjectReference,
        };
        let alias = crate::sim::AliasKey::new(QuestKey::new(QUEST), 1);
        linked
            .sim
            .ref_alias_force_ref_to(&alias, &furniture)
            .unwrap();
        run(&mut linked);
        linked
    }

    #[test]
    fn a_second_activation_after_the_block_starts_no_entry_and_sends_no_exit() {
        let mut linked = link_of_the_furniture_blocking_on_activation();
        let mut host = LinkedFurnitureHost::over(&mut linked);
        activate_then_default(&mut host, FURNITURE_REF, Some(&the_player()));
        run(host.link);
        host.world.reached.clear();

        activate_then_default(&mut host, FURNITURE_REF, Some(&the_player()));

        assert_eq!(
            host.default_calls, 1,
            "only the first activation reached the default"
        );
        assert_eq!(host.world.reached, []);
        assert_eq!(host.seated(), Some(seated_in_the_furniture()));
    }

    #[test]
    fn a_script_activation_without_the_flag_of_a_blocked_reference_pushes_no_default_action() {
        let mut linked = link_of_a_blocked_furniture_and_its_activator(
            activates_linked("ActivatesLinked", false, false),
            "ActivatesLinked",
        );

        linked.activate(ACTIVATOR_REF, Some(&the_player()));

        let actions = run(&mut linked);

        assert!(
            !actions
                .iter()
                .any(|action| matches!(action, EngineAction::DefaultActivation { .. })),
            "{actions:?}"
        );
    }

    #[test]
    fn a_blocked_reference_gets_the_event_and_no_entry() {
        let mut linked = link_of_a_blocked_furniture_and_its_activator(
            activates_linked("ActivatesLinked", false, false),
            "ActivatesLinked",
        );
        let mut host = LinkedFurnitureHost::over(&mut linked);

        activate_then_default(&mut host, FURNITURE_REF, Some(&the_player()));
        let actions = run(host.link);

        assert!(actions.contains(&message(HEARD_ACTIVATION)), "{actions:?}");
        assert_eq!(host.default_calls, 0);
        assert_eq!(host.seated(), None);
        assert_eq!(host.world.reached, []);
    }

    #[test]
    fn the_default_processing_only_flag_ignores_the_block() {
        let mut linked = link_of_a_blocked_furniture_and_its_activator(
            activates_linked("ActivatesLinkedDefaultOnly", true, false),
            "ActivatesLinkedDefaultOnly",
        );

        linked.activate(ACTIVATOR_REF, Some(&the_player()));

        let actions = run(&mut linked);

        assert!(
            actions.iter().any(|action| matches!(
                action,
                EngineAction::DefaultActivation { key, .. } if key == FURNITURE_REF
            )),
            "{actions:?}"
        );
        assert!(
            !actions.contains(&message(HEARD_ACTIVATION)),
            "the flag sends no OnActivate: {actions:?}"
        );
    }

    #[test]
    fn a_seated_player_activating_the_unblocked_furniture_again_still_gets_the_exit_request() {
        let mut linked = link_with(base_types());
        load(&mut linked, &cell(&[FURNITURE_REF], &[]));
        run(&mut linked);
        let mut host = LinkedFurnitureHost::over(&mut linked);
        activate_then_default(&mut host, FURNITURE_REF, Some(&the_player()));
        host.world.reached.clear();

        activate_then_default(&mut host, FURNITURE_REF, Some(&the_player()));

        assert!(
            matches!(host.world.reached.first(), Some(Reached::PlayerExit(_))),
            "{:?}",
            host.world.reached
        );
        assert_eq!(host.default_calls, 2);
    }

    const BUILT_BASE: &str = "0A5504:Test.esm";

    /// What `State` does with a deferred default activation of the furniture: the activator and
    /// the catalog's verdict on its base choose between seating the player and the activation as
    /// it was before furniture seating.
    struct DecidingHost<'a> {
        inner: LinkedFurnitureHost<'a>,
        catalog: FurnitureCatalog,
        as_before: u32,
    }

    impl<'a> DecidingHost<'a> {
        fn over(link: &'a mut Linked) -> Self {
            let catalog = load_furniture_catalog(&database_with(&format!(
                "INSERT INTO furniture (form_key, editor_id, markers) VALUES
                     ('{BUILT_BASE}', 'MadeUp', '[{{\"Offset\":{{\"X\":0,\"Y\":0,\"Z\":0}},\"RotationZ\":0}}]');
                 INSERT INTO form_keywords (form_key, keyword_form_key) VALUES
                     ('{BUILT_BASE}', '{FORCE_FIRST_PERSON_KEYWORD_KEY}');
                 {WITH_FORCE_FIRST_PERSON_KEYWORD}"
            )))
            .unwrap();
            Self {
                inner: LinkedFurnitureHost::over(link),
                catalog,
                as_before: 0,
            }
        }
    }

    impl ActivationHost for DecidingHost<'_> {
        fn script_verdict(&mut self, key: &str, activator: Option<&HostIdentity>) -> Activation {
            self.inner.script_verdict(key, activator)
        }

        fn default_action(&mut self, key: &str, activator: Option<&str>) {
            let action = resolve(
                key,
                FurnitureUse::of_activator(activator),
                |_| false,
                |_| false,
                |_| seats_the_player(Some(&self.catalog), Some(BUILT_BASE)),
                |_| true,
            );
            match action {
                Some(DefaultAction::Furniture) => self.inner.default_action(key, activator),
                _ => self.as_before += 1,
            }
        }
    }

    /// Activates its linked reference with itself as the activator.
    fn activates_linked_as_itself(name: &str) -> ObjectBuilder {
        script(name).parent("ObjectReference").function(
            func("OnActivate")
                .param("akActionRef", "ObjectReference")
                .local("::linked", "ObjectReference")
                .method("GetLinkedRef", id("self"), "::linked", vec![none()])
                .method(
                    "Activate",
                    id("::linked"),
                    "::nonevar",
                    vec![id("self"), boolean(false)],
                ),
        )
    }

    /// The one deferred default activation the unblocked furniture gets when the player activates
    /// the script `activator`, which activates it in turn.
    fn deferred_default_of_the_furniture_activated_by_a_script(
        activator: ObjectBuilder,
        name: &str,
    ) -> (Linked, String, Option<String>) {
        let mut linked = link_with(base_types().add(activator));
        load(&mut linked, &combined_cell(None, name));
        run(&mut linked);
        linked.activate(ACTIVATOR_REF, Some(&the_player()));
        let actions = run(&mut linked);
        let mut defaults = the_default_actions_of(&actions);
        assert_eq!(defaults.len(), 1, "{actions:?}");
        let (key, activator) = defaults.remove(0);
        (linked, key, activator)
    }

    #[test]
    fn a_script_that_activates_built_furniture_as_the_player_seats_the_player() {
        let (mut linked, key, activator) = deferred_default_of_the_furniture_activated_by_a_script(
            activates_linked("ActivatesLinked", false, false),
            "ActivatesLinked",
        );
        let mut host = DecidingHost::over(&mut linked);

        run_deferred_default(&mut host, &key, activator.as_deref());

        assert_eq!(host.inner.seated(), Some(seated_in_the_furniture()));
        assert_eq!(host.inner.default_calls, 1);
        assert_eq!(host.as_before, 0);
    }

    #[test]
    fn a_script_that_activates_built_furniture_as_another_reference_seats_nobody_and_leaves_the_activation_as_before()
     {
        let (mut linked, key, activator) = deferred_default_of_the_furniture_activated_by_a_script(
            activates_linked_as_itself("ActivatesLinkedAsItself"),
            "ActivatesLinkedAsItself",
        );
        let mut host = DecidingHost::over(&mut linked);

        run_deferred_default(&mut host, &key, activator.as_deref());

        assert_eq!(activator.as_deref(), Some(ACTIVATOR_REF));
        assert_eq!(host.inner.seated(), None);
        assert_eq!(host.inner.world.reached, []);
        assert_eq!(host.as_before, 1);
    }

    // seam seats the player and tells no script) ----

    /// `Err` names what the flagged activation got wrong. `act` runs after the activator's handler
    /// has applied its flagged `Activate`, and returns every action the link pushed.
    fn the_flagged_activation_seated_the_player_and_told_no_script(
        act: impl FnOnce(&mut LinkedFurnitureHost<'_>) -> Vec<EngineAction>,
    ) -> Result<(), String> {
        let mut linked = link_of_a_blocked_furniture_and_its_activator(
            activates_linked("ActivatesLinkedDefaultOnly", true, false),
            "ActivatesLinkedDefaultOnly",
        );
        let log = SharedBuffer::default();
        let guard = log.capture("info");
        let mut host = LinkedFurnitureHost::over(&mut linked);
        host.link.link.activate(ACTIVATOR_REF, Some(&the_player()));

        let actions = act(&mut host);

        drop(guard);
        let lines = log.drain();
        let defaults = actions
            .iter()
            .filter(|action| {
                matches!(action, EngineAction::DefaultActivation { key, .. } if key == FURNITURE_REF)
            })
            .count();
        if defaults != 1 {
            return Err(format!(
                "{defaults} default activations of the blocked reference"
            ));
        }
        if actions.contains(&message(HEARD_ACTIVATION)) {
            return Err("a script was told of the flagged activation".to_owned());
        }
        if host.default_calls != 1 {
            return Err(format!("{} default actions ran", host.default_calls));
        }
        if host.seated() != Some(seated_in_the_furniture()) {
            return Err(format!("not seated: {:?}", host.seated()));
        }
        if lines.contains("blocked by its scripts") {
            return Err(format!("the block line was written: {lines}"));
        }
        Ok(())
    }

    fn the_default_actions_of(actions: &[EngineAction]) -> Vec<(String, Option<String>)> {
        actions
            .iter()
            .filter_map(|action| match action {
                EngineAction::DefaultActivation { key, activator } => {
                    Some((key.clone(), activator.clone()))
                }
                _ => None,
            })
            .collect()
    }

    fn apply_a_flagged_activation_through_the_seam(
        host: &mut LinkedFurnitureHost<'_>,
    ) -> Vec<EngineAction> {
        let mut actions = run(host.link);
        for (key, activator) in the_default_actions_of(&actions) {
            run_deferred_default(host, &key, activator.as_deref());
        }
        actions.extend(run(host.link));
        actions
    }

    fn apply_a_flagged_activation_through_the_verdict_so_the_block_stops_it(
        host: &mut LinkedFurnitureHost<'_>,
    ) -> Vec<EngineAction> {
        let actions = run(host.link);
        activate_then_default(host, FURNITURE_REF, Some(&the_player()));
        actions
            .into_iter()
            .filter(|action| !matches!(action, EngineAction::DefaultActivation { .. }))
            .collect()
    }

    #[test]
    fn a_flagged_script_activation_of_a_blocked_furniture_seats_the_player_and_tells_no_script() {
        let outcome = the_flagged_activation_seated_the_player_and_told_no_script(
            apply_a_flagged_activation_through_the_seam,
        );

        assert_eq!(outcome, Ok(()));
    }

    #[test]
    fn the_flag_assertion_fails_against_the_variant_in_which_the_block_stops_a_flagged_activation()
    {
        let outcome = the_flagged_activation_seated_the_player_and_told_no_script(
            apply_a_flagged_activation_through_the_verdict_so_the_block_stops_it,
        );

        assert!(outcome.is_err(), "the assertion has no teeth: {outcome:?}");
    }

    /// After the debug new game, the wake-up pod `04A011` is activated once, with the player as
    /// activator, and is not blocked; that activation seats the player in it.
    #[test]
    #[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
    fn real_install_an_activation_of_04a011_without_the_flag_seats_the_player_and_is_not_blocked() {
        const INPUT_QUEST: &str = "01ED86:Fallout4.esm";
        const WAKE_UP_POD: &str = "04A011:Fallout4.esm";
        const INPUT_STAGE: i32 = 900;
        const TICK_SECONDS: f32 = 0.25;
        const LATENT_WAIT_CEILING_TICKS: u32 = 480;
        const BLOCKED_LINE: &str = "blocked by its scripts, no default action";
        const SIT_LINE: &str = "furniture: the player sits in";
        let super::quest_read_ahead::InstalledQuests {
            mut link,
            installed,
            ..
        } = super::installed_new_game(true);
        let cell = installed.interior(super::VAULT_111_CRYO);
        super::load(&mut link, &cell);
        super::run_until_idle(&mut link);
        let placement = installed
            .db
            .placed_pose(WAKE_UP_POD)
            .unwrap()
            .expect("the install places the pod");
        let base = link
            .link
            .base_of(WAKE_UP_POD)
            .expect("the loaded cell names the base of the pod")
            .to_owned();
        let catalog = load_furniture_catalog(&installed.db).unwrap();
        let pose = || PlacedPose {
            position: placement.position,
            rotation: placement.rotation,
        };
        let seat = seat_from(WAKE_UP_POD, Some(&catalog), Some(&base), || Ok(pose()))
            .unwrap_or_else(|refusal| panic!("the seating rule refuses {WAKE_UP_POD}: {refusal}"));
        let log = SharedBuffer::default();
        let guard = log.capture("info");

        let quest = QuestKey::new(INPUT_QUEST);
        let started = link
            .sim
            .quest_start(&quest, &ScriptContext::without_scripts())
            .unwrap_or_else(|error| panic!("quest {INPUT_QUEST} did not start: {error}"));
        super::run_until_idle(&mut link);
        link.sim
            .quest_set_current_stage_id(&quest, INPUT_STAGE, &ScriptContext::without_scripts())
            .unwrap_or_else(|error| {
                panic!("the input stage of quest {INPUT_QUEST} was not set: {error:?}")
            });
        let is_the_pod = |key: &str| key.eq_ignore_ascii_case(WAKE_UP_POD);
        let mut actions = Vec::new();
        let mut logged = String::new();
        let mut ticks = 0_u32;
        while ticks < LATENT_WAIT_CEILING_TICKS {
            actions.extend(
                link.tick_with_budget(TICK_SECONDS, &mut InstructionBudget::new(1_000_000)),
            );
            ticks += 1;
            logged.push_str(&log.drain());
            let activated = the_default_actions_of(&actions)
                .iter()
                .any(|(key, _)| is_the_pod(key));
            if activated || logged.contains(BLOCKED_LINE) {
                break;
            }
        }
        actions.extend(super::run_until_idle(&mut link));
        logged.push_str(&log.drain());

        let blocked_lines: Vec<&str> = logged
            .lines()
            .filter(|line| {
                line.contains(BLOCKED_LINE)
                    && line
                        .to_ascii_lowercase()
                        .contains(&WAKE_UP_POD.to_ascii_lowercase())
            })
            .collect();
        assert!(
            blocked_lines.is_empty(),
            "{WAKE_UP_POD} is BLOCKED, so its activation has no default action: {blocked_lines:?}"
        );
        let activations: Vec<(String, Option<String>)> = the_default_actions_of(&actions)
            .into_iter()
            .filter(|(key, _)| is_the_pod(key))
            .collect();
        assert_eq!(
            activations.len(),
            1,
            "{} default activations of {WAKE_UP_POD}, not one, in {ticks} ticks of \
             {TICK_SECONDS} s (quest start: {started:?}, \
             script errors: {:?}, inert line written: {})",
            activations.len(),
            link.stats().map(|stats| stats.errors),
            logged.contains("destroyed or disabled, nothing happens")
        );
        let others: Vec<String> = the_default_actions_of(&actions)
            .into_iter()
            .map(|(key, _)| key)
            .filter(|key| !is_the_pod(key))
            .collect();
        let (key, activator) = &activations[0];
        assert!(
            activator
                .as_deref()
                .is_some_and(|activator| activator.eq_ignore_ascii_case(&the_player().key)),
            "the activator is {activator:?}, not the player"
        );

        let mut host = LinkedFurnitureHost {
            link: &mut link,
            world: PodWorld::new(pose()).seating_on(seat),
            default_calls: 0,
        };
        run_deferred_default(&mut host, key, activator.as_deref());

        drop(guard);
        let sat = log.drain();
        let occupant = host.seated();
        assert!(
            occupant.as_ref().is_some_and(|occupant| {
                is_the_pod(&occupant.reference) && occupant.phase == FurniturePhase::Seated
            }),
            "the player is not seated in {WAKE_UP_POD}: {occupant:?}"
        );
        assert_eq!(host.default_calls, 1);
        let sit_lines: Vec<&str> = sat.lines().filter(|line| line.contains(SIT_LINE)).collect();
        assert_eq!(sit_lines.len(), 1, "{sit_lines:?}");
        assert!(
            sit_lines[0]
                .to_ascii_lowercase()
                .contains(&format!("{SIT_LINE} {WAKE_UP_POD}").to_ascii_lowercase()),
            "{sit_lines:?}"
        );
        println!(
            "the activation of {WAKE_UP_POD} came after {ticks} ticks of {TICK_SECONDS} s (quest \
             start: {started:?}); {}; default activations of other references, not applied (the \
             double holds only the seat of the pod): {others:?}",
            sit_lines[0]
        );
    }
}

mod script_activation_identity {
    use super::*;
    use crate::rendering::activation::FurnitureUse;
    use crate::rendering::script_link::PLAYER_REF;

    const ACTIVATING_REF: &str = "0A5601:Test.esm";
    const ACTIVATED_REF: &str = "0A5602:Test.esm";

    /// On activation, activates its linked reference as `activator_is_player`'s choice says.
    fn activates_linked(as_the_player: bool) -> ObjectBuilder {
        let activator = if as_the_player {
            id("::player")
        } else {
            id("self")
        };
        script("ActivatesLinked")
            .parent("ObjectReference")
            .function(
                func("OnActivate")
                    .param("akActionRef", "ObjectReference")
                    .local("::player", "Actor")
                    .local("::linked", "ObjectReference")
                    .global_call("Game", "GetPlayer", "::player", vec![])
                    .method("GetLinkedRef", id("self"), "::linked", vec![none()])
                    .method(
                        "Activate",
                        id("::linked"),
                        "::nonevar",
                        vec![activator, boolean(false)],
                    ),
            )
    }

    fn pushed_activator(as_the_player: bool) -> String {
        let mut linked = link_with(base_types().add(activates_linked(as_the_player)));
        let cell = Arc::new(CellScripts {
            placements: vec![
                placement(ACTIVATING_REF, true),
                placement(ACTIVATED_REF, true),
            ],
            scripts: HashMap::from([(
                ACTIVATING_REF.to_owned(),
                vec![attached("ActivatesLinked")],
            )]),
            linked: HashMap::from([(ACTIVATING_REF.to_owned(), link(ACTIVATED_REF))]),
            ..CellScripts::default()
        });
        load(&mut linked, &cell);
        run(&mut linked);
        linked.activate(ACTIVATING_REF, Some(&player_form().identity));

        let actions = run(&mut linked);

        let [EngineAction::DefaultActivation { key, activator }] = &actions[..] else {
            panic!("{actions:?}");
        };
        assert_eq!(key, ACTIVATED_REF);
        activator
            .clone()
            .expect("the activation carries its activator")
    }

    #[test]
    fn the_player_identity_of_a_scripts_activate_equals_player_ref_so_it_seats() {
        let activator = pushed_activator(true);

        assert!(activator.eq_ignore_ascii_case(PLAYER_REF), "{activator}");
        assert_eq!(
            FurnitureUse::of_activator(Some(&activator)),
            FurnitureUse::Seats
        );
    }

    #[test]
    fn a_scripts_activate_with_another_activator_does_not_seat() {
        let activator = pushed_activator(false);

        assert!(!activator.eq_ignore_ascii_case(PLAYER_REF), "{activator}");
        assert_eq!(
            FurnitureUse::of_activator(Some(&activator)),
            FurnitureUse::AsBefore
        );
    }
}

mod alias_activation {
    //! A reference only an alias script handles `OnActivate` for is a target of the player's
    //! activation, and what that script does to it holds.

    use super::quest_seam::{install, quest, with_alias};
    use super::*;
    use crate::assets::db::quests::AliasKind;
    use crate::assets::db::scripts::QuestAttachment;
    use crate::rendering::script_link::QuestScripts;
    use crate::sim::{AliasKey, QuestKey, RefKey, RefScriptType, ScriptRef};

    const QUEST: &str = "0A0001:Test.esm";
    const POD: &str = "04A012:Fallout4.esm";

    /// Blocks the activation of the reference it is filled with and hides the prompt, and
    /// hears the activation.
    fn blocking_reference_alias() -> ObjectBuilder {
        script("PodAlias")
            .parent("ReferenceAlias")
            .function(
                func("OnAliasInit")
                    .local("held", "ObjectReference")
                    .method("GetReference", id("self"), "held", vec![])
                    .method(
                        "BlockActivation",
                        id("held"),
                        "::nonevar",
                        vec![boolean(true), boolean(true)],
                    ),
            )
            .function(notify(
                func("OnActivate").param("akActionRef", "ObjectReference"),
                "alias heard",
            ))
    }

    fn silent_reference_alias() -> ObjectBuilder {
        script("QuietAlias")
            .parent("ReferenceAlias")
            .function(notify(func("OnAliasInit"), "quiet"))
    }

    fn collection_alias() -> ObjectBuilder {
        script("PodCollection")
            .parent("RefCollectionAlias")
            .function(notify(
                func("OnActivate")
                    .param("akSender", "ObjectReference")
                    .param("akActionRef", "ObjectReference"),
                "collection heard",
            ))
    }

    fn linked(script_name: &str, kind: AliasKind) -> Linked {
        let scripts = base_types()
            .add(blocking_reference_alias())
            .add(silent_reference_alias())
            .add(collection_alias())
            .add(door_alias())
            .add(clip_alias())
            .add(door_collection());
        let link = ScriptLink::new(
            scripts.source(),
            Box::new(ScriptedRandom::silent()),
            enables(),
            Duration::from_millis(1),
        )
        .with_quest_scripts(QuestScripts::from_attachments(vec![QuestAttachment {
            owner: QUEST.to_owned(),
            kind: "alias".to_owned(),
            alias_id: Some(1),
            script: script_name.to_owned(),
            properties: Vec::new(),
        }]));
        let mut linked = started(link);
        install(&mut linked.sim, vec![with_alias(quest(QUEST), 1, kind)]);
        linked
            .sim
            .quest_start(
                &QuestKey::new(QUEST),
                &crate::sim::ScriptContext::without_scripts(),
            )
            .unwrap();
        run(&mut linked);
        linked
    }

    fn alias() -> AliasKey {
        AliasKey::new(QuestKey::new(QUEST), 1)
    }

    fn pod() -> ScriptRef {
        ScriptRef {
            key: RefKey::new(POD),
            script_type: RefScriptType::ObjectReference,
        }
    }

    fn player() -> crate::papyrus::HostIdentity {
        player_form().identity
    }

    #[test]
    fn a_reference_an_alias_with_an_activate_handler_holds_is_a_scripted_target_until_it_is_cleared()
     {
        let mut link = linked("PodAlias", AliasKind::Reference);
        assert!(!link.is_scripted_target(POD));

        link.sim.ref_alias_force_ref_to(&alias(), &pod()).unwrap();
        run(&mut link);
        assert!(link.is_scripted_target(POD));

        link.sim.ref_alias_clear(&alias()).unwrap();
        run(&mut link);
        assert!(!link.is_scripted_target(POD));
    }

    #[test]
    fn an_alias_script_without_an_activate_handler_makes_its_reference_no_target() {
        let mut link = linked("QuietAlias", AliasKind::Reference);

        link.sim.ref_alias_force_ref_to(&alias(), &pod()).unwrap();

        assert_eq!(run(&mut link), [message("quiet")]);
        assert!(!link.is_scripted_target(POD));
    }

    #[test]
    fn activating_the_reference_reaches_the_alias_script_whose_block_holds() {
        let mut link = linked("PodAlias", AliasKind::Reference);
        link.sim.ref_alias_force_ref_to(&alias(), &pod()).unwrap();
        run(&mut link);

        let outcome = link.activate(POD, Some(&player()));

        assert_eq!(outcome, Activation::Blocked);
        assert_eq!(run(&mut link), [message("alias heard")]);
        assert!(!link.shows_prompt(POD), "the alias script hid the prompt");
    }

    /// An alias script that hears a door open and close.
    fn door_alias() -> ObjectBuilder {
        script("DoorAlias")
            .parent("ReferenceAlias")
            .function(notify(
                func("OnOpen").param("akActionRef", "ObjectReference"),
                "alias heard open",
            ))
            .function(notify(
                func("OnClose").param("akActionRef", "ObjectReference"),
                "alias heard close",
            ))
    }

    /// Registers for the animation event `Stage2` of the reference it is filled with and hears it.
    fn clip_alias() -> ObjectBuilder {
        script("ClipAlias")
            .parent("ReferenceAlias")
            .function(
                func("OnAliasInit")
                    .local("held", "ObjectReference")
                    .method("GetReference", id("self"), "held", vec![])
                    .method(
                        "RegisterForAnimationEvent",
                        id("self"),
                        "::nonevar",
                        vec![id("held"), string("Stage2")],
                    ),
            )
            .function(notify(
                func("OnAnimationEvent")
                    .param("akSource", "ObjectReference")
                    .param("asEventName", "String"),
                "alias heard marker",
            ))
    }

    #[test]
    fn a_marker_of_the_clip_reaches_the_alias_registered_for_it_and_nobody_else() {
        let mut link = linked("ClipAlias", AliasKind::Reference);
        link.sim.ref_alias_force_ref_to(&alias(), &pod()).unwrap();
        run(&mut link);

        link.animation_event(POD, "Stage3".to_owned());
        link.animation_event("0A0000:Fallout4.esm", "Stage2".to_owned());
        assert_eq!(run(&mut link), []);

        link.animation_event(POD, "stage2".to_owned());
        assert_eq!(run(&mut link), [message("alias heard marker")]);
    }

    #[test]
    fn the_frame_hands_the_markers_of_the_clips_to_the_scripts() {
        let mut link = linked("ClipAlias", AliasKind::Reference);
        link.sim.ref_alias_force_ref_to(&alias(), &pod()).unwrap();
        run(&mut link);
        let marker = |key: &str| MarkerReached {
            key: key.to_owned(),
            name: "Stage2".to_owned(),
        };

        link.link.follow_frame(
            &mut link.sim,
            Vec::new(),
            vec![marker("0A0000:Fallout4.esm"), marker(POD)],
        );

        assert_eq!(run(&mut link), [message("alias heard marker")]);
    }

    /// Registers for the animation event `FootLeft` of the player and hears it.
    fn player_watcher() -> ObjectBuilder {
        script("PlayerWatcher")
            .parent("ObjectReference")
            .function(
                func("OnInit")
                    .local("::player", "Actor")
                    .global_call("Game", "GetPlayer", "::player", vec![])
                    .method(
                        "RegisterForAnimationEvent",
                        id("self"),
                        "::nonevar",
                        vec![id("::player"), string("FootLeft")],
                    ),
            )
            .function(notify(
                func("OnAnimationEvent")
                    .param("akSource", "ObjectReference")
                    .param("asEventName", "String"),
                "heard the player step",
            ))
    }

    /// A sim whose animated player has run for `ticks` fixed steps.
    fn running_player(ticks: u32) -> SimWorld {
        use crate::anim::actor::tests::test_animator;
        use crate::sim::mouse_look::tests::original_settings;
        use crate::sim::player_anim::PlayerAnimation;
        use crate::sim::test_world::{SPAWN_AT, hold, running, spawned_at, tick};
        let mut sim = spawned_at(flat_world(), SPAWN_AT);
        sim.install_player_animation(Box::new(PlayerAnimation::new(
            Box::new(test_animator()),
            HashMap::new(),
            original_settings(),
        )));
        hold(&mut sim, running(0.0));
        tick(&mut sim, ticks);
        sim
    }

    #[test]
    fn a_name_the_players_animation_raised_reaches_the_script_registered_for_it_one_frame_later() {
        const TICKS: u32 = 90;
        let steps = running_player(TICKS)
            .drain_player_raised_names()
            .iter()
            .filter(|name| *name == "FootLeft")
            .count();
        assert_ne!(steps, 0, "the animation raised no FootLeft");
        let mut link = link_with(base_types().add(player_watcher()));
        load(&mut link, &cell(&["R"], &[("R", "PlayerWatcher")]));
        run(&mut link);
        link.sim = running_player(TICKS);

        assert_eq!(
            run(&mut link),
            [],
            "nothing is delivered before the frame's drain"
        );
        link.link
            .follow_frame(&mut link.sim, Vec::new(), Vec::new());

        assert_eq!(
            run(&mut link),
            vec![message("heard the player step"); steps],
            "FootRight and the sound are not registered for"
        );
        link.link
            .follow_frame(&mut link.sim, Vec::new(), Vec::new());
        assert_eq!(run(&mut link), [], "a name is delivered once");
    }

    /// Registers on the player for the animation event the seat test graph raises as it is
    /// deactivated.
    fn leave_watcher() -> ObjectBuilder {
        use crate::anim::actor::tests::FURNITURE_DEACTIVATION_EVENT;
        script("LeaveWatcher")
            .parent("ObjectReference")
            .function(
                func("OnInit")
                    .local("::player", "Actor")
                    .global_call("Game", "GetPlayer", "::player", vec![])
                    .method(
                        "RegisterForAnimationEvent",
                        id("self"),
                        "::nonevar",
                        vec![id("::player"), string(FURNITURE_DEACTIVATION_EVENT)],
                    ),
            )
            .function(notify(
                func("OnAnimationEvent")
                    .param("akSource", "ObjectReference")
                    .param("asEventName", "String"),
                "heard the leave",
            ))
    }

    /// A sim whose animated player sat in a looping seat, asked for the exit and left at its end,
    /// one step past the leave.
    fn player_past_the_leave() -> SimWorld {
        use crate::anim::actor::tests::{FURNITURE_EXIT_REQUEST, seat_test_animator};
        use crate::sim::SimCommand;
        use crate::sim::mouse_look::tests::original_settings;
        use crate::sim::player_anim::PlayerAnimation;
        use crate::sim::test_world::{SPAWN_AT, spawned_at, tick};
        const MAX_TICKS: u32 = 600;
        let mut sim = spawned_at(flat_world(), SPAWN_AT);
        sim.install_player_animation(Box::new(PlayerAnimation::new(
            Box::new(seat_test_animator()),
            HashMap::new(),
            original_settings(),
        )));
        tick(&mut sim, 2);
        sim.apply(SimCommand::SitInFurniture {
            reference: POD.to_owned(),
        });
        sim.begin_furniture_animation(&[]);
        tick(&mut sim, 60);
        sim.drain_player_raised_names();
        sim.send_furniture_event(FURNITURE_EXIT_REQUEST);
        sim.apply(SimCommand::BeginFurnitureExit);
        for _ in 0..MAX_TICKS {
            tick(&mut sim, 1);
            if sim.player_furniture().is_none() {
                tick(&mut sim, 1);
                return sim;
            }
        }
        panic!("the player never left the seat");
    }

    #[test]
    fn a_script_registered_for_the_leaves_deactivation_event_on_the_player_hears_it_once() {
        let mut link = link_with(base_types().add(leave_watcher()));
        load(&mut link, &cell(&["R"], &[("R", "LeaveWatcher")]));
        run(&mut link);
        link.sim = player_past_the_leave();

        link.link
            .follow_frame(&mut link.sim, Vec::new(), Vec::new());
        let heard = run(&mut link);
        link.link
            .follow_frame(&mut link.sim, Vec::new(), Vec::new());

        assert_eq!(heard, [message("heard the leave")]);
        assert_eq!(run(&mut link), [], "a name is delivered once");
    }

    #[test]
    fn a_script_registering_after_the_leaves_name_was_delivered_hears_nothing() {
        let mut link = link_with(base_types().add(leave_watcher()));
        link.sim = player_past_the_leave();
        link.link
            .follow_frame(&mut link.sim, Vec::new(), Vec::new());

        load(&mut link, &cell(&["R"], &[("R", "LeaveWatcher")]));
        run(&mut link);
        link.link
            .follow_frame(&mut link.sim, Vec::new(), Vec::new());

        assert_eq!(run(&mut link), []);
    }

    #[test]
    fn frame_delivers_reference_markers_before_player_names() {
        const TICKS: u32 = 90;
        let steps = running_player(TICKS)
            .drain_player_raised_names()
            .iter()
            .filter(|name| *name == "FootLeft")
            .count();
        assert_ne!(steps, 0);
        let watcher = script("OrderWatcher")
            .parent("ObjectReference")
            .function(
                func("OnInit")
                    .local("player", "Actor")
                    .global_call("Game", "GetPlayer", "player", vec![])
                    .method(
                        "RegisterForAnimationEvent",
                        id("self"),
                        "::nonevar",
                        vec![id("self"), string("Marker")],
                    )
                    .method(
                        "RegisterForAnimationEvent",
                        id("self"),
                        "::nonevar",
                        vec![id("player"), string("FootLeft")],
                    ),
            )
            .function(
                func("OnAnimationEvent")
                    .param("akSource", "ObjectReference")
                    .param("asEventName", "String")
                    .global_call(
                        "Debug",
                        "Notification",
                        "::nonevar",
                        vec![id("asEventName")],
                    ),
            );
        let mut link = link_with(base_types().add(watcher));
        load(&mut link, &cell(&["R"], &[("R", "OrderWatcher")]));
        run(&mut link);
        link.sim = running_player(TICKS);
        link.link.follow_frame(
            &mut link.sim,
            Vec::new(),
            vec![MarkerReached {
                key: "R".to_owned(),
                name: "Marker".to_owned(),
            }],
        );

        let mut expected = vec![message("Marker")];
        expected.extend((0..steps).map(|_| message("FootLeft")));
        assert_eq!(run(&mut link), expected);
    }

    fn door_collection() -> ObjectBuilder {
        script("DoorCollection")
            .parent("RefCollectionAlias")
            .function(notify(
                func("OnOpen")
                    .param("akSender", "ObjectReference")
                    .param("akActionRef", "ObjectReference"),
                "collection heard open",
            ))
    }

    #[test]
    fn the_alias_holding_a_door_hears_it_open_and_close() {
        let mut link = linked("DoorAlias", AliasKind::Reference);
        link.sim.ref_alias_force_ref_to(&alias(), &pod()).unwrap();
        run(&mut link);

        link.door_settled(POD, DoorState::Open, Some(player().key));
        link.door_settled(POD, DoorState::Closed, Some(player().key));

        assert_eq!(
            run(&mut link),
            [message("alias heard open"), message("alias heard close")]
        );
    }

    #[test]
    fn an_alias_that_was_cleared_before_the_door_settled_hears_nothing() {
        let mut link = linked("DoorAlias", AliasKind::Reference);
        link.sim.ref_alias_force_ref_to(&alias(), &pod()).unwrap();
        run(&mut link);
        link.sim.ref_alias_clear(&alias()).unwrap();
        run(&mut link);

        link.door_settled(POD, DoorState::Open, Some(player().key));

        assert_eq!(run(&mut link), []);
    }

    #[test]
    fn a_collection_alias_holding_a_door_hears_it_open_with_the_door_as_sender() {
        let mut link = linked("DoorCollection", AliasKind::Collection);
        link.sim.collection_add_ref(&alias(), &pod()).unwrap();
        run(&mut link);

        link.door_settled(POD, DoorState::Open, Some(player().key));

        assert_eq!(run(&mut link), [message("collection heard open")]);
    }

    #[test]
    fn a_reference_in_a_collection_alias_with_an_activate_handler_is_a_target_too() {
        let mut link = linked("PodCollection", AliasKind::Collection);
        link.sim.collection_add_ref(&alias(), &pod()).unwrap();
        run(&mut link);
        assert!(link.is_scripted_target(POD));

        link.activate(POD, Some(&player()));

        assert_eq!(run(&mut link), [message("collection heard")]);
    }

    /// The spouse pod, filled into a quest alias, activated by the player on the real install.
    #[test]
    #[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
    fn real_install_the_spouse_pod_is_a_scripted_target_on_the_real_install() {
        use super::quest_read_ahead::installed_quests;
        use crate::rendering::new_game::begin_when_ready;
        let mut session = installed_quests();
        let link = &mut session.link;
        while !link.quests_ready() {
            link.tick_from(0.016, std::time::Instant::now());
        }

        let mut pending = true;
        begin_when_ready(
            &mut pending,
            &mut link.link,
            link.vm.as_ref(),
            &mut link.sim,
        );
        for _ in 0..600 {
            link.tick_from(0.016, std::time::Instant::now());
        }

        assert!(!pending);
        assert!(
            link.is_scripted_target(POD),
            "the spouse pod is not a scripted target"
        );
        for _ in 0..600 {
            link.tick_from(0.016, std::time::Instant::now());
        }
        let queued = link.queued();
        let errors = link.stats().unwrap().errors;

        assert_eq!(link.activate(POD, Some(&player())), Activation::Blocked);
        assert_eq!(link.queued(), queued + 1, "the activation queued no event");
        for _ in 0..600 {
            link.tick_from(0.016, std::time::Instant::now());
        }

        assert_eq!(link.queued(), queued, "the queued event was not taken");
        assert_eq!(link.stats().unwrap().errors, errors);
    }

    /// The spouse pod model `CryoPod02`, loaded from the install as the streamer loads it, placed
    /// as the animated reference `POD`.
    fn installed_spouse_pod() -> crate::rendering::animated_objects::AnimatedObjects {
        use crate::assets::types::animated_mesh::LoadedModel;
        use crate::rendering::animated_objects::{
            ActivatorKind, AnimatedObjectEvent, AnimatedObjects, AnimatedRefr,
        };
        use crate::sim::refr_entity_id;

        let database = crate::assets::db::test_support::installed_database_path();
        let assets = std::path::Path::new(&database)
            .ancestors()
            .nth(2)
            .expect("the database lies in the data folder of the assets");
        let path = assets.join("meshes/Furniture/CryoPod/CryoPod02.glb");
        let path = path.to_str().expect("the install path is UTF-8");
        let LoadedModel::Animated(model) = LoadedModel::load(path)
            .expect("the spouse pod model loads")
            .model
        else {
            panic!("the spouse pod model carries no animation");
        };
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![AnimatedObjectEvent::Added(AnimatedRefr {
            entity: refr_entity_id(POD),
            model_path: path.to_owned(),
            form_key: POD.to_owned(),
            world: glam::Mat4::IDENTITY,
            rig: model.rig,
            activatable: true,
            kind: ActivatorKind::Other,
            graph_project: None,
        })]);
        objects
    }

    /// The stage the test sets.
    const INPUT_STAGE: i32 = 56;
    /// The further stage expected to be done at the end.
    const STAGE_DONE_AFTER_THE_MARKER: i32 = 58;

    /// The stages of [`START_GAME_QUEST`] that are done.
    fn stages_done(link: &Linked) -> Vec<i32> {
        let quest = crate::sim::QuestKey::new(START_GAME_QUEST);
        (0..=1000)
            .filter(|&stage| link.sim.quest_is_stage_done(&quest, stage) == Ok(true))
            .collect()
    }

    /// Runs the spouse pod's clip on the real install and compares the done stages of
    /// [`START_GAME_QUEST`] with the expected ones.
    #[test]
    #[ignore = "needs a converted installation with assets/scripts and the spouse pod model (OPENFO4_INSTALL_DIR)"]
    fn real_install_the_spouse_pod_clip_leaves_the_expected_stages_done() {
        use super::quest_read_ahead::installed_quests;
        use crate::rendering::new_game::begin_when_ready;
        let mut session = installed_quests();
        let link = &mut session.link;
        while !link.quests_ready() {
            link.tick_from(0.016, std::time::Instant::now());
        }
        link.sim.set_quest_script_events(true);
        let mut pending = true;
        begin_when_ready(
            &mut pending,
            &mut link.link,
            link.vm.as_ref(),
            &mut link.sim,
        );
        assert!(!pending);
        link.sim
            .run_quest_debug_script(&format!("setstage {START_GAME_QUEST} {INPUT_STAGE}"));
        for _ in 0..600 {
            link.tick_from(0.016, std::time::Instant::now());
        }
        let before = stages_done(link);
        assert!(
            before.contains(&INPUT_STAGE),
            "stage {INPUT_STAGE}, which the test sets, is not done: {before:?}"
        );
        for _ in 0..600 {
            link.tick_from(0.016, std::time::Instant::now());
        }
        assert_eq!(stages_done(link), before, "the quest was not at rest");

        let mut pod = installed_spouse_pod();
        let played = pod
            .play_named(crate::sim::refr_entity_id(POD), "Stage2Transition")
            .expect("the pod plays its clip");
        let mut markers = Vec::new();
        for _ in 0..((played.length / 0.016) as usize + 2) {
            pod.tick(0.016);
            markers.extend(pod.take_markers());
        }
        assert!(
            markers
                .iter()
                .any(|marker| marker.name == "TransitionComplete"),
            "the clip passed {markers:?}"
        );
        let log = LinkLog::default();
        let subscriber = tracing_subscriber::layer::SubscriberExt::with(
            tracing_subscriber::registry(),
            log.clone(),
        );
        tracing::subscriber::with_default(subscriber, || {
            for marker in markers {
                link.animation_event(&marker.key, marker.name);
            }
            for _ in 0..600 {
                link.tick_from(0.016, std::time::Instant::now());
            }
        });

        let newly_done: Vec<i32> = stages_done(link)
            .into_iter()
            .filter(|stage| !before.contains(stage))
            .collect();
        assert_eq!(newly_done, [STAGE_DONE_AFTER_THE_MARKER]);
        let log = log.lines();
        assert!(
            !log.iter().any(|line| line.contains("HasDirectLOS")),
            "a line of sight question is unanswered: {log:?}"
        );
        assert!(
            !log.iter().any(|line| line.contains("on a None object")),
            "a call on a None object is logged: {log:?}"
        );
    }

    /// Records the machine's debug lines of the script link.
    #[derive(Clone, Default)]
    pub(super) struct LinkLog(Arc<Mutex<Vec<(tracing::Level, String)>>>);

    impl LinkLog {
        pub(super) fn lines(&self) -> Vec<String> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .map(|(_, line)| line.clone())
                .collect()
        }

        /// The lines logged at `level`.
        pub(super) fn lines_at(&self, level: tracing::Level) -> Vec<String> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .filter(|(at, _)| *at == level)
                .map(|(_, line)| line.clone())
                .collect()
        }
    }

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for LinkLog {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _: tracing_subscriber::layer::Context<'_, S>,
        ) {
            struct Message(String);
            impl tracing::field::Visit for Message {
                fn record_debug(
                    &mut self,
                    field: &tracing::field::Field,
                    value: &dyn std::fmt::Debug,
                ) {
                    if field.name() == "message" {
                        self.0 = format!("{value:?}");
                    }
                }
            }
            let mut message = Message(String::new());
            event.record(&mut message);
            self.0
                .lock()
                .unwrap()
                .push((*event.metadata().level(), message.0));
        }
    }

    /// The lever beside the spouse pod of `Vault111Cryo` (an animated door) and the alias of
    /// [`START_GAME_QUEST`] that holds it.
    const SPOUSE_LEVER: &str = "0A179F:Fallout4.esm";
    const SPOUSE_LEVER_ALIAS: u32 = 7;

    #[test]
    #[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
    fn real_install_the_spouse_lever_opens_and_closes_on_the_real_install() {
        use super::quest_read_ahead::installed_quests;
        use crate::rendering::new_game::begin_when_ready;
        use tracing_subscriber::layer::SubscriberExt;
        let mut session = installed_quests();
        let link = &mut session.link;
        while !link.quests_ready() {
            link.tick_from(0.016, std::time::Instant::now());
        }
        let mut pending = true;
        begin_when_ready(
            &mut pending,
            &mut link.link,
            link.vm.as_ref(),
            &mut link.sim,
        );
        for _ in 0..1200 {
            link.tick_from(0.016, std::time::Instant::now());
        }
        assert!(!pending);
        let log = LinkLog::default();
        let subscriber = tracing_subscriber::registry().with(log.clone());

        tracing::subscriber::with_default(subscriber, || {
            link.activate(SPOUSE_LEVER, Some(&player()));
            link.door_settled(SPOUSE_LEVER, DoorState::Open, Some(player().key));
            link.door_settled(SPOUSE_LEVER, DoorState::Closed, Some(player().key));
            for _ in 0..600 {
                link.tick_from(0.016, std::time::Instant::now());
            }
        });

        let alias = AliasKey::new(QuestKey::new("01ED62:Fallout4.esm"), SPOUSE_LEVER_ALIAS);
        let log = log.lines();
        for event in ["OnOpen", "OnClose"] {
            assert!(
                log.contains(&format!("event {event} -> {alias}")),
                "event {event} was not delivered to {alias}: {log:?}"
            );
        }
    }

    /// Answers the pending clip wait as not played on the real install: no script error is added.
    #[test]
    #[ignore = "needs a converted installation with assets/scripts (OPENFO4_INSTALL_DIR)"]
    fn real_install_a_clip_wait_answered_as_not_played_adds_no_script_error() {
        use super::quest_read_ahead::installed_quests;
        use crate::rendering::new_game::begin_when_ready;
        let mut session = installed_quests();
        let link = &mut session.link;
        while !link.quests_ready() {
            link.tick_from(0.016, std::time::Instant::now());
        }
        let mut pending = true;
        begin_when_ready(
            &mut pending,
            &mut link.link,
            link.vm.as_ref(),
            &mut link.sim,
        );
        for _ in 0..1200 {
            link.tick_from(0.016, std::time::Instant::now());
        }
        let errors = link.stats().unwrap().errors;

        link.door_settled(SPOUSE_LEVER, DoorState::Open, Some(player().key));
        let mut waits = Vec::new();
        for _ in 0..600 {
            waits.extend(
                link.tick_from(0.016, std::time::Instant::now())
                    .into_iter()
                    .filter(|action| matches!(action, EngineAction::PlayAnimationAndWait { .. })),
            );
        }

        let [
            EngineAction::PlayAnimationAndWait {
                reference,
                clip,
                event,
                token,
            },
        ] = waits.as_slice()
        else {
            panic!("not exactly one clip wait: {waits:?}");
        };
        assert_eq!(
            (reference.as_str(), clip.as_str(), event.as_str()),
            (POD, "Stage2", "TransitionComplete")
        );
        link.animation_wait_started(
            *token,
            WaitStart::NotPlayed("the clip cannot be played".to_owned()),
        );
        for _ in 0..60 {
            link.tick_from(0.016, std::time::Instant::now());
        }
        assert_eq!(link.stats().unwrap().errors, errors);
    }
}

mod objective_natives {
    //! The objective natives pass their arguments to the quest system in the order they declare.

    use super::quest_seam::{install, quest};
    use super::*;
    use crate::assets::db::quests::Objective;
    use crate::assets::db::scripts::QuestAttachment;
    use crate::rendering::script_link::QuestScripts;
    use crate::sim::QuestKey;

    const QUEST: &str = "0A0001:Test.esm";
    const SHOWN: i32 = 5;
    const HIDDEN_AGAIN: i32 = 6;

    fn calling(function: FunctionBuilder, objective: i32, flags: [bool; 2]) -> FunctionBuilder {
        function.method(
            "SetObjectiveDisplayed",
            id("self"),
            "::nonevar",
            vec![int(objective), boolean(flags[0]), boolean(flags[1])],
        )
    }

    #[test]
    fn set_objective_displayed_passes_displayed_and_force_in_that_order() {
        let objectives = script("ObjectiveUser").parent("Quest").function(calling(
            calling(
                calling(
                    func("OnInit").local("started", "Bool").method(
                        "Start",
                        id("self"),
                        "started",
                        vec![],
                    ),
                    SHOWN,
                    [true, false],
                ),
                HIDDEN_AGAIN,
                [true, false],
            ),
            HIDDEN_AGAIN,
            [false, true],
        ));
        let link = ScriptLink::new(
            base_types().add(objectives).source(),
            Box::new(ScriptedRandom::silent()),
            enables(),
            Duration::from_millis(1),
        )
        .with_quest_scripts(QuestScripts::from_attachments(vec![QuestAttachment {
            owner: QUEST.to_owned(),
            kind: "quest".to_owned(),
            alias_id: None,
            script: "ObjectiveUser".to_owned(),
            properties: Vec::new(),
        }]));
        let mut link = started(link);
        let mut with_objectives = quest(QUEST);
        for index in [SHOWN, HIDDEN_AGAIN] {
            let index = u16::try_from(index).unwrap();
            with_objectives.objectives.insert(
                index,
                Objective {
                    index,
                    flags: 0,
                    text: None,
                    targets: Vec::new(),
                },
            );
        }
        install(&mut link.sim, vec![with_objectives]);

        run(&mut link);

        let quest = QuestKey::new(QUEST);
        assert_eq!(link.stats().unwrap().errors, 0);
        assert_eq!(
            link.sim.quest_is_objective_displayed(&quest, SHOWN),
            Ok(true)
        );
        assert_eq!(
            link.sim.quest_is_objective_displayed(&quest, HIDDEN_AGAIN),
            Ok(false),
            "displayed false with force true hides it"
        );
    }
}

mod attack_binding_e {
    //! An alias script that changes state keeps the activation target set right.

    use super::quest_seam::{install, quest, with_alias};
    use super::*;
    use crate::assets::db::quests::AliasKind;
    use crate::assets::db::scripts::QuestAttachment;
    use crate::rendering::script_link::QuestScripts;
    use crate::sim::{AliasKey, QuestKey, RefKey, RefScriptType, ScriptRef};

    const QUEST: &str = "0A0001:Test.esm";
    const POD: &str = "04A012:Fallout4.esm";

    fn attach(owner_kind: &str, alias_id: Option<i64>, script: &str) -> QuestAttachment {
        QuestAttachment {
            owner: QUEST.to_owned(),
            kind: owner_kind.to_owned(),
            alias_id,
            script: script.to_owned(),
            properties: Vec::new(),
        }
    }

    #[test]
    fn an_alias_script_that_enters_the_state_with_its_activate_handler_in_oninit_makes_a_target() {
        let aliased = script("Switching")
            .parent("ReferenceAlias")
            .function(func("OnAliasInit").method(
                "GotoState",
                id("self"),
                "::nonevar",
                vec![string("Ready")],
            ))
            .state(
                "Ready",
                [func("OnActivate").param("akActionRef", "ObjectReference")],
            );
        let link = ScriptLink::new(
            base_types().add(aliased).source(),
            Box::new(ScriptedRandom::silent()),
            enables(),
            Duration::from_millis(1),
        )
        .with_quest_scripts(QuestScripts::from_attachments(vec![attach(
            "alias",
            Some(1),
            "Switching",
        )]));
        let mut linked = started(link);
        install(
            &mut linked.sim,
            vec![with_alias(quest(QUEST), 1, AliasKind::Reference)],
        );
        linked
            .sim
            .quest_start(
                &QuestKey::new(QUEST),
                &crate::sim::ScriptContext::without_scripts(),
            )
            .unwrap();
        run(&mut linked);
        let alias = AliasKey::new(QuestKey::new(QUEST), 1);
        let pod = ScriptRef {
            key: RefKey::new(POD),
            script_type: RefScriptType::ObjectReference,
        };

        linked.sim.ref_alias_force_ref_to(&alias, &pod).unwrap();
        run(&mut linked);
        run(&mut linked);

        assert!(
            linked.is_scripted_target(POD),
            "the alias is in Ready, which handles OnActivate"
        );
    }
}

mod endless_oninit {
    //! A quest script that waits in `OnInit` for good must not stall the new game.

    use super::quest_seam::{install, quest};
    use super::*;
    use crate::assets::db::scripts::QuestAttachment;
    use crate::papyrus::test_pex::float;
    use crate::rendering::new_game::begin_when_ready;
    use crate::rendering::script_link::QuestScripts;

    const QUEST: &str = "0A0001:Test.esm";

    #[test]
    fn a_quest_script_whose_oninit_waits_forever_does_not_stop_the_new_game_for_good() {
        let forever = script("Forever").parent("Quest").function(
            func("OnInit")
                .global_call("Utility", "Wait", "::nonevar", vec![float(1.0)])
                .op(Opcode::Jmp, [int(-1)]),
        );
        let attachment = QuestAttachment {
            owner: QUEST.to_owned(),
            kind: "quest".to_owned(),
            alias_id: None,
            script: "Forever".to_owned(),
            properties: Vec::new(),
        };
        let link = ScriptLink::new(
            base_types().add(forever).source(),
            Box::new(ScriptedRandom::silent()),
            enables(),
            Duration::from_millis(1),
        )
        .with_quest_scripts(QuestScripts::from_attachments(vec![attachment]));
        let mut linked = closed(link);
        install(&mut linked.sim, vec![quest(QUEST)]);
        let mut pending = true;

        for _ in 0..600 {
            linked.tick_with_budget(1.0, &mut InstructionBudget::new(100_000));
            begin_when_ready(
                &mut pending,
                &mut linked.link,
                linked.vm.as_ref(),
                &mut linked.sim,
            );
        }

        assert!(!pending, "ten game minutes later the new game still waits");
    }
}

mod animation_wait {
    //! `PlayAnimationAndWait`: the script resumes with true when the event of its animation comes,
    //! and with false, at once or when a clip should have ended, when it cannot. A behavior
    //! graph's wait has no time limit.

    use super::alias_activation::LinkLog;
    use super::*;
    use crate::anim::object_graph::test_support::{CHIME_PROJECT, POD_PROJECT, UNLISTED_PROJECT};
    use crate::anim::object_graph::{IgnoredEvent, ObjectGraphs};
    use crate::papyrus::LatentToken;
    use crate::rendering::animated_objects::AnimatedObjectEvent;
    use crate::rendering::animated_objects::AnimatedObjects;
    use crate::rendering::animated_objects::GraphReply;
    use crate::rendering::animated_objects::MarkerReached;
    use crate::rendering::animated_objects::tests::graphs::{
        break_the_pose_of, chime_objects, objects_whose_graph_stops, objects_with_a_failing_graph,
        placed_pod, pod_objects_for, pods_without_their_unit,
    };
    use crate::rendering::script_link::animation_play::{
        AwaitedEvent, advance_animated_objects, forward_graph_events, hand_over, play_for_script,
    };
    use crate::sim::{GraphEvent, refr_entity_id};

    const WAITER: &str = "W";

    /// `count` frames of `dt` seconds; what they made the engine do.
    fn frames(link: &mut Linked, dt: f32, count: usize) -> Vec<EngineAction> {
        (0..count)
            .flat_map(|_| link.tick_with_budget(dt, &mut InstructionBudget::new(100_000)))
            .collect()
    }

    /// The engine's answer for a clip of `seconds` that carries the awaited marker.
    fn playing(seconds: f32) -> WaitStart {
        WaitStart::Playing {
            clip_length: Some(seconds),
        }
    }

    /// `name` waits on activation for the `event` of the animation `clip` on its reference and
    /// tells how the wait ended as a HUD line, `<label>True` or `<label>False`.
    fn waiter_named(name: &str, label: &str, clip: &str, event: &str) -> ObjectBuilder {
        script(name).parent("ObjectReference").function(
            func("OnActivate")
                .param("akActionRef", "ObjectReference")
                .local("ok", "Bool")
                .local("text", "String")
                .method(
                    "PlayAnimationAndWait",
                    id("self"),
                    "ok",
                    vec![string(clip), string(event)],
                )
                .op(Opcode::Cast, [id("text"), id("ok")])
                .op(Opcode::StrCat, [id("text"), string(label), id("text")])
                .global_call("Debug", "Notification", "::nonevar", vec![id("text")]),
        )
    }

    /// The wait requests among `actions`, in order: reference, clip, event and token.
    fn wait_requests(actions: Vec<EngineAction>) -> Vec<(String, String, String, LatentToken)> {
        actions
            .into_iter()
            .filter_map(|action| match action {
                EngineAction::PlayAnimationAndWait {
                    reference,
                    clip,
                    event,
                    token,
                } => Some((reference, clip, event, token)),
                _ => None,
            })
            .collect()
    }

    /// The waiter has asked the engine to play `Stage2` and waits for `TransitionComplete`; the
    /// token of its wait.
    fn waiting() -> (Linked, Arc<CellScripts>, LatentToken) {
        waiting_for("Stage2", "TransitionComplete")
    }

    /// The waiter has asked the engine to play `clip` and waits for `event`; the token of its wait.
    fn waiting_for(clip: &str, event: &str) -> (Linked, Arc<CellScripts>, LatentToken) {
        let cell = cell(&[WAITER], &[(WAITER, "Waiter")]);
        let mut link = link_with(base_types().add(waiter_named("Waiter", "", clip, event)));
        load(&mut link, &cell);
        run(&mut link);
        link.activate(WAITER, Some(&player_form().identity));
        let [(reference, asked, awaited, token)]: [_; 1] = wait_requests(run(&mut link))
            .try_into()
            .expect("the call asks the engine to play the clip");
        assert_eq!(
            (reference.as_str(), asked.as_str(), awaited.as_str()),
            (WAITER, clip, event)
        );
        (link, cell, token)
    }

    #[test]
    fn the_script_resumes_with_true_when_the_clip_passes_the_marker() {
        let (mut link, _, token) = waiting();
        link.animation_wait_started(token, playing(5.3));

        link.animation_event("OTHER", "TransitionComplete".to_owned());
        link.animation_event(WAITER, "Stage3".to_owned());
        assert_eq!(run(&mut link), [], "another reference or marker");

        link.animation_event(WAITER, "transitioncomplete".to_owned());
        assert_eq!(run(&mut link), [message("True")]);
    }

    #[test]
    fn frame_delivers_loss_before_marker_for_the_same_reference() {
        use crate::rendering::animated_objects::{AnimationLost, LostKind, MarkerReached};

        let (mut link, _, token) = waiting();
        link.animation_wait_started(token, playing(5.3));
        link.link.follow_frame(
            &mut link.sim,
            vec![AnimationLost {
                key: WAITER.to_owned(),
                reason: "placed anew".to_owned(),
                kind: LostKind::Graph,
            }],
            vec![MarkerReached {
                key: WAITER.to_owned(),
                name: "TransitionComplete".to_owned(),
            }],
        );

        assert_eq!(run(&mut link), [message("False")]);
    }

    #[test]
    fn the_script_resumes_with_false_at_once_when_the_clip_cannot_start_or_lacks_the_marker() {
        for reason in [
            "the model has no clip named Stage2",
            "the clip has no marker",
        ] {
            let (mut link, _, token) = waiting();

            link.animation_wait_started(token, WaitStart::NotPlayed(reason.to_owned()));

            assert_eq!(run(&mut link), [message("False")], "{reason}");
        }
    }

    #[test]
    fn the_script_resumes_with_false_when_its_reference_unloads_while_the_clip_plays() {
        let (mut link, cell, token) = waiting();
        link.animation_wait_started(token, playing(5.3));

        link.apply_cell_events(vec![ScriptCellEvent::Unloaded(cell)]);

        assert_eq!(run(&mut link), [message("False")]);
    }

    #[test]
    fn the_script_resumes_with_false_when_its_reference_is_disabled_while_the_clip_plays() {
        let (mut link, _, token) = waiting();
        link.animation_wait_started(token, playing(5.3));

        link.apply(vec![crate::papyrus::ScriptEffect::SetEnabled {
            target: crate::rendering::script_link::identity(WAITER),
            enabled: false,
        }]);

        assert_eq!(run(&mut link), [message("False")]);
    }

    #[test]
    fn the_script_resumes_with_false_when_the_clip_ends_without_the_marker() {
        let (mut link, _, token) = waiting();
        link.animation_wait_started(token, playing(2.0));

        assert_eq!(frames(&mut link, 0.1, 20), []);
        assert_eq!(frames(&mut link, 0.1, 12), [message("False")]);
    }

    /// The clip player moves a clip by at most `clip_seconds` of a frame, so a long frame moves the wait
    /// no further than that either.
    #[test]
    fn a_long_frame_moves_the_wait_no_further_than_it_moves_the_clip() {
        let (mut link, _, token) = waiting();
        link.animation_wait_started(token, playing(2.0));

        assert_eq!(frames(&mut link, 5.0, 1), []);
        assert_eq!(frames(&mut link, 0.1, 20), []);
        assert_eq!(frames(&mut link, 0.1, 10), [message("False")]);
    }

    #[test]
    fn every_frame_above_the_cap_moves_the_wait_by_the_cap() {
        let (mut link, _, token) = waiting();
        link.animation_wait_started(token, playing(0.5));

        assert_eq!(frames(&mut link, 0.15, 14), []);
        assert_eq!(frames(&mut link, 0.15, 2), [message("False")]);
    }

    #[test]
    fn a_frame_of_a_negative_length_does_not_give_the_wait_time_back() {
        let (mut link, _, token) = waiting();
        link.animation_wait_started(token, playing(0.5));

        assert_eq!(frames(&mut link, 0.1, 10), []);
        assert_eq!(frames(&mut link, -5.0, 3), []);
        assert_eq!(frames(&mut link, 0.1, 8), [message("False")]);
    }

    /// Pumps the objects and the link `count` frames of `dt` seconds, handing the markers the
    /// objects raised to the scripts as the frame does; what the link made the engine do.
    fn pump(
        objects: &mut AnimatedObjects,
        link: &mut Linked,
        dt: f32,
        count: usize,
    ) -> Vec<EngineAction> {
        (0..count)
            .flat_map(|_| {
                objects.tick(dt);
                hand_over(objects, link);
                link.tick_with_budget(dt, &mut InstructionBudget::new(100_000))
            })
            .collect()
    }

    fn await_marker(token: LatentToken) -> AwaitedEvent<'static> {
        AwaitedEvent {
            token,
            event: "TransitionComplete",
        }
    }

    #[test]
    fn a_graph_state_change_does_not_end_the_wait_and_the_transition_complete_of_the_graph_does() {
        let (mut link, _, token) = waiting();
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
        let log = LinkLog::default();
        let subscriber = tracing_subscriber::layer::SubscriberExt::with(
            tracing_subscriber::registry(),
            log.clone(),
        );

        let (before, at_the_end) = tracing::subscriber::with_default(subscriber, || {
            play_for_script(
                &mut objects,
                &mut link,
                WAITER,
                "Stage2",
                Some(await_marker(token)),
            );
            (
                pump(&mut objects, &mut link, 0.1, 19),
                pump(&mut objects, &mut link, 0.1, 5),
            )
        });

        assert_eq!(before, [], "the wait runs through the transition");
        assert_eq!(
            at_the_end,
            [message("True")],
            "the graph's own marker ends it"
        );
        let lines = log.lines();
        assert!(
            lines.iter().any(|line| line.contains(
                "PlayAnimationAndWait(\"Stage2\", \"TransitionComplete\") by Waiter.OnActivate on W: the event came"
            )),
            "{lines:?}"
        );
    }

    #[test]
    fn a_graph_wait_has_no_timeout_and_lasts_until_its_event_or_its_reference_unloads() {
        let (mut link, cell, token) = waiting();
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "Stage2",
            Some(await_marker(token)),
        );

        assert_eq!(
            frames(&mut link, 0.1, 600),
            [],
            "a minute without the event"
        );
        link.apply_cell_events(vec![ScriptCellEvent::Unloaded(cell)]);
        assert_eq!(run(&mut link), [message("False")]);
    }

    #[test]
    fn a_graph_event_that_leaves_no_clip_playing_keeps_the_script_waiting_for_its_event() {
        let (mut link, _, token) = waiting_for("TransitionComplete", "SoundPlay.FixtureOpen");
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
        play_for_script(&mut objects, &mut link, WAITER, "Stage2", None);
        objects.tick(1.0);
        let log = LinkLog::default();
        let subscriber = tracing_subscriber::layer::SubscriberExt::with(
            tracing_subscriber::registry(),
            log.clone(),
        );

        tracing::subscriber::with_default(subscriber, || {
            play_for_script(
                &mut objects,
                &mut link,
                WAITER,
                "TransitionComplete",
                Some(AwaitedEvent {
                    token,
                    event: "SoundPlay.FixtureOpen",
                }),
            );
        });

        assert!(
            log.lines().iter().any(|line| line.contains(
                "PlayAnimation(\"TransitionComplete\") on W: its behavior graph took the event, None s of clip left"
            )),
            "{:?}",
            log.lines()
        );
        assert_eq!(frames(&mut link, 0.1, 100), [], "the wait goes on");
        link.animation_event(WAITER, "SoundPlay.FixtureOpen".to_owned());
        assert_eq!(run(&mut link), [message("True")]);
    }

    #[test]
    fn an_event_the_graph_raises_while_it_takes_the_request_ends_the_wait_with_true_at_once() {
        let (mut link, _, token) = waiting_for("Stage2", "SoundPlay.FixtureOpen");
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);

        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "Stage2",
            Some(AwaitedEvent {
                token,
                event: "SoundPlay.FixtureOpen",
            }),
        );

        assert_eq!(
            run(&mut link),
            [message("True")],
            "before any marker reaches the scripts"
        );
    }

    fn from_the_player(reference: &str, name: &str) -> Vec<GraphEvent> {
        vec![GraphEvent {
            reference: reference.to_owned(),
            name: name.to_owned(),
        }]
    }

    /// Forwards `events` under a log; the lines it logged.
    fn forwarded(
        objects: &mut AnimatedObjects,
        link: &mut Linked,
        events: Vec<GraphEvent>,
    ) -> Vec<String> {
        let log = LinkLog::default();
        let subscriber = tracing_subscriber::layer::SubscriberExt::with(
            tracing_subscriber::registry(),
            log.clone(),
        );
        tracing::subscriber::with_default(subscriber, || {
            forward_graph_events(objects, link, events);
        });
        log.lines()
    }

    #[test]
    fn a_graph_event_from_the_player_drives_the_graph_and_replaces_what_the_scripts_waited_on() {
        let (mut link, _, token) = waiting();
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
        link.animation_wait_started(token, playing(5.3));

        let lines = forwarded(&mut objects, &mut link, from_the_player(WAITER, "Stage2"));

        assert_eq!(
            objects.take_markers(),
            [MarkerReached {
                key: WAITER.to_owned(),
                name: "SoundPlay.FixtureOpen".to_owned()
            }],
            "the graph entered the transition"
        );
        assert!(
            lines.iter().any(|line| line.contains(
                "graph event \"Stage2\" from the player on W: its behavior graph took it"
            )),
            "{lines:?}"
        );
        assert_eq!(run(&mut link), [message("False")]);
    }

    #[test]
    fn graph_events_from_the_player_reach_their_graph_in_the_order_they_were_sent() {
        let (mut link, _, _) = waiting();
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);

        let chain = ["Stage2", "TransitionComplete", "Stage1"]
            .map(|name| from_the_player(WAITER, name))
            .concat();

        forwarded(&mut objects, &mut link, chain);

        assert_eq!(
            objects.send_event(refr_entity_id(WAITER), "Stage2"),
            GraphReply::Ignored(IgnoredEvent::NotAcceptedInState {
                state: "stage1Transition".to_owned(),
                event: "Stage2".to_owned()
            }),
            "only this order reaches the close"
        );
    }

    #[test]
    fn a_graph_event_the_graph_ignores_is_logged_by_the_objects_and_changes_nothing() {
        let (mut link, _, token) = waiting();
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
        link.animation_wait_started(token, playing(5.3));

        let lines = forwarded(&mut objects, &mut link, from_the_player(WAITER, "Stage1"));

        assert!(
            lines
                .iter()
                .any(|line| line.contains("ignored the event 'Stage1'")),
            "{lines:?}"
        );
        assert!(
            !lines.iter().any(|line| line.contains("from the player")),
            "no second line: {lines:?}"
        );
        assert_eq!(objects.take_markers(), []);
        assert_eq!(run(&mut link), [], "the wait goes on");
    }

    #[test]
    fn a_graph_event_for_an_object_without_a_graph_plays_no_clip_and_warns() {
        let (mut link, _, _) = waiting();
        let (_root, mut objects) = pod_objects_for(WAITER, &[UNLISTED_PROJECT]);

        let log = LinkLog::default();
        let subscriber = tracing_subscriber::layer::SubscriberExt::with(
            tracing_subscriber::registry(),
            log.clone(),
        );
        tracing::subscriber::with_default(subscriber, || {
            forward_graph_events(
                &mut objects,
                &mut link,
                from_the_player(WAITER, "Stage2Transition"),
            );
        });
        objects.tick(1.0);

        let warnings = log.lines_at(tracing::Level::WARN);
        assert!(
            warnings.iter().any(|line| line.contains(
                "graph event \"Stage2Transition\" from the player on W: it runs no behavior graph"
            )),
            "{warnings:?}"
        );
        assert_eq!(
            objects.take_markers(),
            [],
            "the clip of that name never started"
        );
    }

    #[test]
    fn a_graph_event_a_failing_graph_cannot_take_is_logged_as_an_error() {
        let (mut link, _, _) = waiting();
        let (mut objects, _) = pods_without_their_unit(&[WAITER]);
        let log = LinkLog::default();
        let subscriber = tracing_subscriber::layer::SubscriberExt::with(
            tracing_subscriber::registry(),
            log.clone(),
        );

        tracing::subscriber::with_default(subscriber, || {
            forward_graph_events(&mut objects, &mut link, from_the_player(WAITER, "Stage2"));
        });

        let errors = log.lines_at(tracing::Level::ERROR);
        assert!(
            errors.iter().any(|line| line
                .contains("graph event \"Stage2\" from the player on W: its behavior graph")),
            "{errors:?}"
        );
    }

    /// The `model` of the install, placed as the animated reference `reference` with the
    /// graph its model is indexed for, as the streamer places it.
    fn installed_root() -> String {
        use crate::assets::{AssetRootEnv, resolve_asset_root};

        resolve_asset_root(
            &AssetRootEnv::from_process(),
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
        )
        .expect("set OPENFO4_INSTALL_DIR to a converted installation")
        .to_str()
        .expect("UTF-8 install path")
        .to_owned()
    }

    /// The rig of the install's converted `model`.
    fn installed_rig(model: &str) -> Arc<crate::anim::rig::AnimationRig> {
        use crate::anim::gltf_import::AnimationAsset;
        use crate::anim::rig::AnimationRig;

        let path = format!(
            "{}/meshes/{}",
            installed_root(),
            model.replace(".nif", ".glb")
        );
        let asset = AnimationAsset::load(&path).unwrap_or_else(|error| panic!("{path}: {error}"));
        Arc::new(AnimationRig::new(asset).expect("the model rig"))
    }

    /// The object as the streamer places it: it runs the graph project the install's index and
    /// the allow-list give its model, none for a model off the list.
    fn streamed_object(model: &str, reference: &str) -> AnimatedObjects {
        use crate::anim::object_graph::model_index::ModelGraphIndex;
        use crate::rendering::animated_objects::{ActivatorKind, AnimatedRefr};

        let root = installed_root();
        let root = root.as_str();
        let rig = installed_rig(model);
        let graph_project = ModelGraphIndex::load(root)
            .expect("the behavior graph index")
            .engaged_project(model)
            .map(str::to_owned);
        let mut objects = AnimatedObjects::with_graphs(ObjectGraphs::new(root));
        objects.apply_events(vec![AnimatedObjectEvent::Added(AnimatedRefr {
            entity: refr_entity_id(reference),
            model_path: model.to_owned(),
            form_key: reference.to_owned(),
            world: glam::Mat4::IDENTITY,
            rig,
            activatable: true,
            kind: ActivatorKind::Other,
            graph_project,
        })]);
        objects.tick(0.0);
        objects.take_markers();
        objects
    }

    fn real_graph_object(model: &str, reference: &str) -> AnimatedObjects {
        let objects = streamed_object(model, reference);
        assert!(
            objects
                .graph_state_path(refr_entity_id(reference))
                .is_some(),
            "the model's graph is allowed"
        );
        objects
    }

    const PLAYER_POD: &str = "04A011:Fallout4.esm";

    /// Registers for the animation event `event` of the reference it is attached to and shows
    /// `heard <event>` when it hears it.
    fn animation_listener(event: &str) -> ObjectBuilder {
        script("AnimationListener")
            .parent("ObjectReference")
            .function(func("OnInit").method(
                "RegisterForAnimationEvent",
                id("self"),
                "::nonevar",
                vec![id("self"), string(event)],
            ))
            .function(notify(
                func("OnAnimationEvent")
                    .param("akSource", "ObjectReference")
                    .param("asEventName", "String"),
                &format!("heard {event}"),
            ))
    }

    /// The seconds the clip `clip` of `rig` stands at after each tick of `tick_seconds`, the
    /// first item being its start: the ticks add up in single precision and the clip stops at its
    /// length, as the clip player moves it.
    fn clip_times_by_tick(
        rig: &crate::anim::rig::AnimationRig,
        clip: &str,
        tick_seconds: f32,
    ) -> impl Iterator<Item = f32> {
        let duration = clip_seconds(rig, clip);
        std::iter::successors(Some(0.0_f32), move |&time| {
            Some((time + tick_seconds).min(duration))
        })
    }

    /// How many ticks of `tick_seconds`, counted from the start of the clip `clip` of `rig`, it
    /// takes until the clip has reached its text key `key`.
    fn ticks_to_reach_the_key(
        rig: &crate::anim::rig::AnimationRig,
        clip: &str,
        key: &str,
        tick_seconds: f32,
    ) -> usize {
        let index = rig
            .clip_index(clip)
            .unwrap_or_else(|| panic!("the model has no clip {clip}"));
        let key_time = rig.asset.clips[index]
            .markers()
            .iter()
            .find(|marker| marker.text == key)
            .unwrap_or_else(|| panic!("the clip {clip} has no key {key}"))
            .time;
        assert!(
            key_time <= clip_seconds(rig, clip),
            "the key {key} lies after the end of {clip}"
        );
        clip_times_by_tick(rig, clip, tick_seconds)
            .position(|time| time >= key_time)
            .expect("a clip that stops at its length reaches a key inside it")
    }

    /// The cryo pods, each running its own graph: the player's pod and the spouse's pod.
    mod the_cryo_pods {
        use super::*;
        use crate::papyrus::ScriptEffect;
        use crate::rendering::activation;
        use crate::rendering::animated_objects::ActivationError;

        const PLAYER_POD_MODEL: &str = "furniture/cryopod/cryopod01.nif";
        const SPOUSE_POD_MODEL: &str = "furniture/cryopod/cryopod02.nif";
        const TICK_SECONDS: f32 = 1.0 / 60.0;
        const FRAMES_PER_SECOND: usize = 60;

        /// Shows `activated` when its reference is activated.
        fn activation_reporter() -> ObjectBuilder {
            script("ActivationReporter")
                .parent("ObjectReference")
                .function(notify(
                    func("OnActivate").param("akActionRef", "ObjectReference"),
                    "activated",
                ))
        }

        /// The player's pod placed as the streamer places it, carrying an `exitStop` listener, an
        /// activation reporter and a caller, after `PlayAnimation("g_idleSitInstant")` was handed
        /// to the objects.
        fn the_player_pod_after_the_sit_request() -> (Linked, AnimatedObjects) {
            let mut link = link_with(
                base_types()
                    .add(animation_listener("exitStop"))
                    .add(activation_reporter())
                    .add(caller_of("g_idleSitInstant")),
            );
            let mut objects = real_graph_object(PLAYER_POD_MODEL, PLAYER_POD);
            let scripted = Arc::new(CellScripts {
                placements: vec![placement(PLAYER_POD, true)],
                scripts: [(
                    PLAYER_POD.to_owned(),
                    vec![
                        attached("AnimationListener"),
                        attached("ActivationReporter"),
                        attached("Caller"),
                    ],
                )]
                .into_iter()
                .collect(),
                ..CellScripts::default()
            });
            load(&mut link, &scripted);
            let asked = run(&mut link);
            let [EngineAction::PlayAnimation { reference, clip }] = asked.as_slice() else {
                panic!("the script asked for {asked:?}");
            };
            play_for_script(&mut objects, &mut link, reference, clip, None);
            (link, objects)
        }

        /// Every `exitStop` the listener on the player's pod hears over `frames` frames,
        /// one entry per delivery holding the frame, counted from the call, it came in.
        fn exit_stop_deliveries(
            link: &mut Linked,
            objects: &mut AnimatedObjects,
            frames: usize,
        ) -> Vec<usize> {
            (1..=frames)
                .flat_map(|frame| {
                    let heard = pump(objects, link, TICK_SECONDS, 1)
                        .into_iter()
                        .filter(|action| *action == message("heard exitStop"))
                        .count();
                    std::iter::repeat_n(frame, heard)
                })
                .collect()
        }

        /// The tick, counted from `standStart`, that raises `exitStop`. The tick in which
        /// `GameStartCryo` reaches its key `Ready` enters `ExitCryo` at the clip's start, without
        /// the rest of that tick, so the ticks of each clip to its key add up.
        fn tick_of_exit_stop_after_stand_start() -> usize {
            let rig = installed_rig(PLAYER_POD_MODEL);
            ticks_to_reach_the_key(&rig, "GameStartCryo", "Ready", TICK_SECONDS)
                + ticks_to_reach_the_key(&rig, "ExitCryo", "exitStop", TICK_SECONDS)
        }

        #[test]
        #[ignore = "needs the converted cryopod01 model, its graph unit and the behavior graph index (OPENFO4_INSTALL_DIR)"]
        fn real_install_stand_start_sent_to_the_player_pod_after_the_sit_request_raises_exit_stop_once_when_both_clips_reach_their_keys()
         {
            let (mut link, mut objects) = the_player_pod_after_the_sit_request();
            let pod = refr_entity_id(PLAYER_POD);
            let seated_in = objects.graph_state_path(pod);
            let while_seated = exit_stop_deliveries(&mut link, &mut objects, FRAMES_PER_SECOND);

            let reply = objects.send_event(pod, "standStart");
            let expected = tick_of_exit_stop_after_stand_start();
            let heard = exit_stop_deliveries(&mut link, &mut objects, 2 * expected);

            assert_eq!(seated_in.as_deref(), Some("GameStartOccupied"));
            assert_eq!(while_seated, Vec::<usize>::new());
            assert!(matches!(reply, GraphReply::Accepted { .. }), "{reply:?}");
            assert_eq!(heard, [expected]);
            assert_eq!(
                objects.graph_state_path(pod).as_deref(),
                Some("UnoccupiedCryo")
            );
        }

        /// An `Activate(player)` effect alone is no exit request for a pod its graph owns: the
        /// default activation is refused and `exitStop` is not raised.
        #[test]
        #[ignore = "needs the converted cryopod01 model, its graph unit and the behavior graph index (OPENFO4_INSTALL_DIR)"]
        fn real_install_an_activate_effect_on_the_seated_player_pod_runs_on_activate_and_raises_no_exit_stop()
         {
            let (mut link, mut objects) = the_player_pod_after_the_sit_request();
            let pod = refr_entity_id(PLAYER_POD);

            let mut actions = link.apply(vec![ScriptEffect::Activate {
                target: HostIdentity {
                    host_id: None,
                    key: PLAYER_POD.to_owned(),
                },
                activator: Some(player_form().identity),
                default_processing_only: false,
            }]);
            actions.extend(run(&mut link));
            let (key, activator) = actions
                .iter()
                .find_map(|action| match action {
                    EngineAction::DefaultActivation { key, activator } => {
                        Some((key.clone(), activator.clone()))
                    }
                    _ => None,
                })
                .expect("the Activate asks for the default activation");
            let toggled = objects.toggle(pod, None);
            activation::toggle(&mut objects, &mut link, &key, pod, activator);
            let heard = exit_stop_deliveries(
                &mut link,
                &mut objects,
                2 * tick_of_exit_stop_after_stand_start(),
            );

            assert!(actions.contains(&message("activated")), "{actions:?}");
            assert!(
                matches!(toggled, Err(ActivationError::OwnedByGraph { .. })),
                "{toggled:?}"
            );
            assert_eq!(heard, Vec::<usize>::new());
            assert_eq!(
                objects.graph_state_path(pod).as_deref(),
                Some("GameStartOccupied")
            );
        }

        /// A pod that was never seated, or was placed anew after its seating, stands in its start
        /// state, which does not take `standStart`.
        #[test]
        #[ignore = "needs the converted cryopod01 model, its graph unit and the behavior graph index (OPENFO4_INSTALL_DIR)"]
        fn real_install_stand_start_sent_to_the_player_pod_in_its_start_state_is_ignored() {
            let mut objects = real_graph_object(PLAYER_POD_MODEL, PLAYER_POD);

            let reply = objects.send_event(refr_entity_id(PLAYER_POD), "standStart");

            assert_eq!(
                reply,
                GraphReply::Ignored(IgnoredEvent::NotAcceptedInState {
                    state: "UnoccupiedIdle".to_owned(),
                    event: "standStart".to_owned(),
                })
            );
        }

        #[test]
        #[ignore = "needs the converted cryopod02 model, the StagesCycle graph unit and the behavior graph index (OPENFO4_INSTALL_DIR)"]
        fn real_install_the_spouse_pod_still_runs_its_graph_and_takes_its_events() {
            let spouse = refr_entity_id(SPOUSE_POD);
            let mut objects = streamed_object(SPOUSE_POD_MODEL, SPOUSE_POD);
            assert_eq!(
                objects.graph_state_path(spouse).as_deref(),
                Some("stage1State")
            );
            assert!(objects.toggle(spouse, None).is_err(), "the graph owns it");

            let opened = objects.send_event(spouse, "Stage2");
            let opening = clip_seconds(&installed_rig(SPOUSE_POD_MODEL), "Stage2Transition");
            let frames = (opening / TICK_SECONDS).ceil() as usize + FRAMES_PER_SECOND;
            for _ in 0..frames {
                objects.tick(TICK_SECONDS);
            }

            assert!(matches!(opened, GraphReply::Accepted { .. }), "{opened:?}");
            assert_eq!(
                objects.graph_state_path(spouse).as_deref(),
                Some("stage2State")
            );
            let raised: Vec<String> = objects
                .take_markers()
                .into_iter()
                .map(|marker| marker.name)
                .collect();
            assert_eq!(
                raised
                    .iter()
                    .filter(|name| *name == "TransitionComplete")
                    .count(),
                1,
                "{raised:?}"
            );
        }
    }

    /// A script registered for `TransitionComplete` on the spouse pod, whose graph runs it, hears
    /// it once, in the tick that carries the open's clip to its key.
    #[test]
    #[ignore = "needs the converted cryopod02 model, the StagesCycle graph unit and the behavior graph index (OPENFO4_INSTALL_DIR)"]
    fn real_install_a_script_registered_for_transition_complete_hears_the_spouse_pods_open_once_at_the_tick_its_clip_reaches_the_key()
     {
        const MODEL: &str = "furniture/cryopod/cryopod02.nif";
        const TICK_SECONDS: f32 = 1.0 / 60.0;
        let mut link = link_with(base_types().add(animation_listener("TransitionComplete")));
        load(
            &mut link,
            &cell(&[SPOUSE_POD], &[(SPOUSE_POD, "AnimationListener")]),
        );
        run(&mut link);
        let mut objects = real_graph_object(MODEL, SPOUSE_POD);
        let reaching = ticks_to_reach_the_key(
            &installed_rig(MODEL),
            "Stage2Transition",
            "TransitionComplete",
            TICK_SECONDS,
        );

        play_for_script(&mut objects, &mut link, SPOUSE_POD, "Stage2", None);
        let heard: Vec<usize> = (1..=reaching + 120)
            .filter(|_| {
                pump(&mut objects, &mut link, TICK_SECONDS, 1)
                    .contains(&message("heard TransitionComplete"))
            })
            .collect();

        assert_eq!(heard, [reaching]);
    }

    /// A script that, once loaded, calls `PlayAnimation(event)` on the reference it is attached to.
    fn caller_of(event: &str) -> ObjectBuilder {
        script("Caller")
            .parent("ObjectReference")
            .function(func("OnInit").method(
                "PlayAnimation",
                id("self"),
                "::nonevar",
                vec![string(event)],
            ))
    }

    /// Every joint's model-space pose of the one object `objects` holds.
    fn object_pose(objects: &AnimatedObjects) -> Vec<glam::Mat4> {
        objects
            .skeletons()
            .next()
            .expect("the object is resident")
            .model_pose
            .to_vec()
    }

    /// How long the clip `name` of `rig` plays.
    fn clip_seconds(rig: &crate::anim::rig::AnimationRig, name: &str) -> f32 {
        let index = rig
            .clip_index(name)
            .unwrap_or_else(|| panic!("the model has no clip {name}"));
        rig.asset.clips[index].duration()
    }

    /// The model-space pose `rig` takes after its clips `plays` ran one after the other, each to
    /// the given second: a clip that clamps is at its end from its length on, a looping one is
    /// wrapped by the caller. A channel a clip does not key stays as the clips before it left it
    /// (the rest pose before the first), as the graph holds it.
    fn played_pose(rig: &crate::anim::rig::AnimationRig, plays: &[(&str, f32)]) -> Vec<glam::Mat4> {
        use crate::anim::pose::local_to_model;
        use crate::anim::sampler::{ClipCursors, sample};

        let mut local = rig.rest_local().to_vec();
        for &(name, seconds) in plays {
            let index = rig
                .clip_index(name)
                .unwrap_or_else(|| panic!("the model has no clip {name}"));
            let clip = &rig.asset.clips[index];
            sample(
                clip,
                rig.binding(index),
                &mut ClipCursors::new(clip),
                seconds.min(clip.duration()),
                &mut local,
            )
            .expect("the clip samples");
        }
        let mut model = vec![glam::Mat4::IDENTITY; local.len()];
        local_to_model(&rig.asset.skeleton, &local, &mut model)
            .expect("the pose matches the skeleton");
        model
    }

    /// The joints whose pose differs from `expected` by more than `tolerance` in the largest
    /// difference of any matrix entry.
    fn joints_off(pose: &[glam::Mat4], expected: &[glam::Mat4], tolerance: f32) -> Vec<usize> {
        assert_eq!(
            pose.len(),
            expected.len(),
            "the poses differ in joint count"
        );
        pose.iter()
            .zip(expected)
            .enumerate()
            .filter(|(_, (pose, expected))| !pose.abs_diff_eq(**expected, tolerance))
            .map(|(joint, _)| joint)
            .collect()
    }

    /// What `PlayAnimation(event)` called by a script made of the object: it stood in `before`,
    /// and after the frames it stands in `after`.
    struct ScriptCallOutcome {
        before: Vec<glam::Mat4>,
        after: Vec<glam::Mat4>,
        /// The seconds the frames after the call lasted.
        elapsed: f32,
    }

    impl ScriptCallOutcome {
        /// The object moved by the call and ended in the pose `expected`.
        fn assert_ended_in(&self, expected: &[glam::Mat4]) {
            self.assert_ended_in_holding(expected, &[], 0.0);
        }

        /// Like [`Self::assert_ended_in`], but the `held` joints only have to stand within
        /// `held_tolerance` of `expected` in the largest difference of any matrix entry: they
        /// show what an earlier clip left, whose exact pose a test of another property does not
        /// pin.
        fn assert_ended_in_holding(
            &self,
            expected: &[glam::Mat4],
            held: &[usize],
            held_tolerance: f32,
        ) {
            use crate::rendering::real_install_gear_door::END_POSE_UNITS;

            let off: Vec<usize> = joints_off(&self.after, expected, END_POSE_UNITS)
                .into_iter()
                .filter(|joint| !held.contains(joint))
                .collect();
            assert!(
                off.is_empty(),
                "joints {off:?} did not end in the expected pose"
            );
            let held_off: Vec<usize> = joints_off(&self.after, expected, held_tolerance)
                .into_iter()
                .filter(|joint| held.contains(joint))
                .collect();
            assert!(
                held_off.is_empty(),
                "held joints {held_off:?} are not near the pose the earlier clip left"
            );
            let unmoved = joints_off(&self.before, expected, BODY_MOVED_UNITS);
            assert!(
                unmoved.len() < self.before.len(),
                "the call moved no joint of the object"
            );
        }
    }

    /// Engine units (1 engine unit = 10 game units): the object is placed at the origin without
    /// rotation or scale.
    const BODY_MOVED_UNITS: f32 = 1.0;
    const SCRIPT_CALL_FRAME_SECONDS: f32 = 1.0 / 60.0;

    /// The script `Caller` on `reference` makes its own `PlayAnimation(event)` call; the link hands
    /// the engine the action it asks for and the objects take it as a script's call does
    /// (`State::apply_engine_action`); then `seconds` of frames run.
    fn script_calls_and_frames_run(
        objects: &mut AnimatedObjects,
        reference: &str,
        event: &str,
        seconds: f32,
    ) -> ScriptCallOutcome {
        let mut link = link_with(base_types().add(caller_of(event)));
        load(&mut link, &cell(&[reference], &[(reference, "Caller")]));
        let asked = run(&mut link);
        let [EngineAction::PlayAnimation { reference, clip }] = asked.as_slice() else {
            panic!("the script asked for {asked:?}");
        };
        let before = object_pose(objects);
        play_for_script(objects, &mut link, reference, clip, None);
        let frames = (seconds / SCRIPT_CALL_FRAME_SECONDS).ceil() as usize;
        pump(objects, &mut link, SCRIPT_CALL_FRAME_SECONDS, frames);
        ScriptCallOutcome {
            before,
            after: object_pose(objects),
            elapsed: frames as f32 * SCRIPT_CALL_FRAME_SECONDS,
        }
    }
    const ELEVATOR_CAR: &str = "0244EB:Fallout4.esm";
    const GEAR_DOOR: &str = "0330C3:Fallout4.esm";
    const DOOR_PANEL: &str = "145DA1:Fallout4.esm";
    const SPOUSE_POD: &str = "04A012:Fallout4.esm";

    #[test]
    #[ignore = "needs the converted elevator model, its graph unit and the behavior graph index (OPENFO4_INSTALL_DIR)"]
    fn real_install_a_play_animation_stage2_call_lowers_the_elevator_car() {
        const MODEL: &str = "interiors/vault/rooms/vltelevator/vltelevator.nif";
        let mut objects = real_graph_object(MODEL, ELEVATOR_CAR);
        let rig = installed_rig(MODEL);
        let lowering = clip_seconds(&rig, "stage2");

        let called = script_calls_and_frames_run(&mut objects, ELEVATOR_CAR, "Stage2", lowering);

        called.assert_ended_in(&played_pose(&rig, &[("stage2", lowering)]));
        assert_eq!(
            objects
                .graph_state_path(refr_entity_id(ELEVATOR_CAR))
                .as_deref(),
            Some("Stage2Idle")
        );
    }

    #[test]
    #[ignore = "needs the converted gear door model, its graph unit and the behavior graph index (OPENFO4_INSTALL_DIR)"]
    fn real_install_a_play_animation_stage2_call_opens_the_gear_door() {
        const MODEL: &str = "interiors/vault/doors/vltgeardoor/vltgeardoor01.nif";
        let mut objects = real_graph_object(MODEL, GEAR_DOOR);
        let rig = installed_rig(MODEL);
        let opening = clip_seconds(&rig, "Stage2");

        let called = script_calls_and_frames_run(&mut objects, GEAR_DOOR, "Stage2", opening);

        called.assert_ended_in(&played_pose(&rig, &[("Stage2", opening)]));
        assert_eq!(
            objects
                .graph_state_path(refr_entity_id(GEAR_DOOR))
                .as_deref(),
            Some("stage3State")
        );
    }

    #[test]
    #[ignore = "needs the converted door panel model, the StagesWithLoops graph unit and the behavior graph index (OPENFO4_INSTALL_DIR)"]
    fn real_install_a_play_animation_stage2_call_flips_open_the_door_panel() {
        const MODEL: &str = "interiors/vault/vault111/setdressing/v111geardoorconsole01.nif";
        const SECONDS_IN_THE_LOOP: f32 = 0.5;
        let mut objects = real_graph_object(MODEL, DOOR_PANEL);
        let rig = installed_rig(MODEL);
        let panel = refr_entity_id(DOOR_PANEL);
        let settled_in_its_loop = (0..1_800).any(|_| {
            objects.tick(SCRIPT_CALL_FRAME_SECONDS);
            objects.graph_state_path(panel).as_deref() == Some("stage1LoopState")
        });
        assert!(settled_in_its_loop, "the panel never reached its loop");
        let flip = clip_seconds(&rig, "Stage2");

        let called = script_calls_and_frames_run(
            &mut objects,
            DOOR_PANEL,
            "Stage2",
            flip + SECONDS_IN_THE_LOOP,
        );

        let in_the_loop = (called.elapsed - flip) % clip_seconds(&rig, "Stage2Loop");
        called.assert_ended_in(&played_pose(&rig, &[("Stage2Loop", in_the_loop)]));
        assert_eq!(
            objects.graph_state_path(panel).as_deref(),
            Some("stage2LoopState")
        );
    }

    #[test]
    #[ignore = "needs the converted cryopod02 model, the StagesCycle graph unit and the behavior graph index (OPENFO4_INSTALL_DIR)"]
    fn real_install_a_play_animation_stage2_call_opens_the_spouse_pod() {
        let pod = SpousePodAfterItsOpening::run();

        pod.called.assert_ended_in_holding(
            &played_pose(
                &pod.rig,
                &[
                    ("Stage2Transition", pod.opening),
                    ("Stage2", pod.in_the_loop),
                ],
            ),
            &pod.joints_the_loop_leaves_to_the_transition(),
            pod.largest_entry_change_of_the_held_joints_in_one_tick(),
        );
        assert_eq!(
            pod.objects
                .graph_state_path(refr_entity_id(SPOUSE_POD))
                .as_deref(),
            Some("stage2State")
        );
    }

    /// The seconds the clip `clip` of `rig` stands at in the last tick of `tick_seconds` before
    /// the one that reaches its text key `key`.
    fn last_tick_before_the_key(
        rig: &crate::anim::rig::AnimationRig,
        clip: &str,
        key: &str,
        tick_seconds: f32,
    ) -> f32 {
        let ticks = ticks_to_reach_the_key(rig, clip, key, tick_seconds);
        clip_times_by_tick(rig, clip, tick_seconds)
            .nth(ticks.saturating_sub(1))
            .expect("the times go on")
    }

    // Unsourced: the collision plug `ColPush01` that the open pod's loop does not key shows what
    // the previous tick left, so this pins what our graph does, and that it depends on the tick
    // length. Positions are in engine units (1 engine unit = 10 game units), Y up: a game position
    // (x, y, z) is (0.1x, 0.1z, -0.1y) (`src/installer/file_converters/game_coordinates.cs:21`).
    #[test]
    #[ignore = "needs the converted cryopod02 model, the StagesCycle graph unit and the behavior graph index (OPENFO4_INSTALL_DIR)"]
    fn unmeasured_real_install_the_spouse_pods_held_collision_plug_is_the_last_tick_before_the_switch_at_every_frame_time()
     {
        use crate::rendering::real_install_gear_door::END_POSE_UNITS;

        const MODEL: &str = "furniture/cryopod/cryopod02.nif";
        let rig = installed_rig(MODEL);
        let plug = usize::from(
            rig.joint_by_name("ColPush01")
                .expect("the collision plug joint"),
        );
        let opening = clip_seconds(&rig, "Stage2Transition");
        let plug_in_the_loop = |transition_seconds: f32| {
            played_pose(
                &rig,
                &[("Stage2Transition", transition_seconds), ("Stage2", 0.0)],
            )[plug]
                .w_axis
                .truncate()
        };
        let loop_moves_it = plug_in_the_loop(opening).distance(
            played_pose(&rig, &[("Stage2Transition", opening), ("Stage2", 1.0)])[plug]
                .w_axis
                .truncate(),
        );
        assert!(
            loop_moves_it < END_POSE_UNITS,
            "the loop keys the plug or a joint above it"
        );

        let ticks = [
            ("60 Hz", 1.0 / 60.0),
            ("30 Hz", 1.0 / 30.0),
            ("10 Hz", 0.1),
            (
                "a tick one second longer than the transition",
                opening + 1.0,
            ),
        ];
        for (name, tick_seconds) in ticks {
            let mut objects = real_graph_object(MODEL, SPOUSE_POD);
            let entity = refr_entity_id(SPOUSE_POD);
            assert!(matches!(
                objects.send_event(entity, "Stage2"),
                GraphReply::Accepted { .. }
            ));
            for _ in 0..((opening + 0.5) / tick_seconds).ceil() as usize {
                objects.tick(tick_seconds);
            }
            assert_eq!(
                objects.graph_state_path(entity).as_deref(),
                Some("stage2State"),
                "{name}"
            );

            let expected = plug_in_the_loop(last_tick_before_the_key(
                &rig,
                "Stage2Transition",
                "TransitionComplete",
                tick_seconds,
            ));

            let shown = object_pose(&objects)[plug].w_axis.truncate();
            assert!(
                shown.distance(expected) < END_POSE_UNITS,
                "{name}: the plug is at {shown}, the last tick before the switch left it at {expected}"
            );
        }
    }

    // Unsourced: what the original holds for a channel the new state does not key is not
    // established; this pins what our graph does (`instance.rs:573`, the previous tick's output).
    #[test]
    #[ignore = "needs the converted cryopod02 model, the StagesCycle graph unit and the behavior graph index (OPENFO4_INSTALL_DIR)"]
    fn unmeasured_real_install_the_spouse_pods_unkeyed_channels_hold_the_tick_before_the_switch() {
        use crate::rendering::real_install_gear_door::END_POSE_UNITS;

        let pod = SpousePodAfterItsOpening::run();
        let held = pod.joints_the_loop_leaves_to_the_transition();
        let tick_before_the_switch = pod.opening - SCRIPT_CALL_FRAME_SECONDS;
        let expected = played_pose(
            &pod.rig,
            &[
                ("Stage2Transition", tick_before_the_switch),
                ("Stage2", pod.in_the_loop),
            ],
        );

        let off: Vec<usize> = joints_off(&pod.called.after, &expected, END_POSE_UNITS)
            .into_iter()
            .filter(|joint| held.contains(joint))
            .collect();

        assert!(off.is_empty(), "held joints {off:?} are off");
    }

    /// The spouse pod after a `Stage2` play request, its `Stage2Transition` and half a second of
    /// its `Stage2` loop.
    struct SpousePodAfterItsOpening {
        objects: AnimatedObjects,
        rig: Arc<crate::anim::rig::AnimationRig>,
        called: ScriptCallOutcome,
        /// How long the `Stage2Transition` clip plays.
        opening: f32,
        /// How far into the `Stage2` loop the frames after the call end.
        in_the_loop: f32,
    }

    impl SpousePodAfterItsOpening {
        fn run() -> Self {
            const MODEL: &str = "furniture/cryopod/cryopod02.nif";
            const SECONDS_IN_THE_LOOP: f32 = 0.5;
            let mut objects = real_graph_object(MODEL, SPOUSE_POD);
            let rig = installed_rig(MODEL);
            let opening = clip_seconds(&rig, "Stage2Transition");
            let called = script_calls_and_frames_run(
                &mut objects,
                SPOUSE_POD,
                "Stage2",
                opening + SECONDS_IN_THE_LOOP,
            );
            let in_the_loop = (called.elapsed - opening) % clip_seconds(&rig, "Stage2");
            Self {
                objects,
                rig,
                called,
                opening,
                in_the_loop,
            }
        }

        /// The joints that show what the transition left because the loop keys none of what
        /// moves them: the joints the pose differs in whether the transition played first or not.
        fn joints_the_loop_leaves_to_the_transition(&self) -> Vec<usize> {
            use crate::rendering::real_install_gear_door::END_POSE_UNITS;

            let held = joints_off(
                &played_pose(&self.rig, &[("Stage2", self.in_the_loop)]),
                &played_pose(
                    &self.rig,
                    &[
                        ("Stage2Transition", self.opening),
                        ("Stage2", self.in_the_loop),
                    ],
                ),
                END_POSE_UNITS,
            );
            assert!(
                !held.is_empty(),
                "the loop keys every channel the transition keys"
            );
            held
        }

        /// The largest difference of any matrix entry of the held joints over the last tick of
        /// the transition: the pose they show may be that of any tick before the switch, so it
        /// differs no more than this from the one at the transition's end.
        fn largest_entry_change_of_the_held_joints_in_one_tick(&self) -> f32 {
            use crate::rendering::real_install_gear_door::END_POSE_UNITS;

            let after_the_transition_at = |seconds: f32| {
                played_pose(
                    &self.rig,
                    &[("Stage2Transition", seconds), ("Stage2", self.in_the_loop)],
                )
            };
            let end = after_the_transition_at(self.opening);
            let tick_before = after_the_transition_at(self.opening - SCRIPT_CALL_FRAME_SECONDS);
            let moved = self
                .joints_the_loop_leaves_to_the_transition()
                .into_iter()
                .flat_map(|joint| {
                    end[joint]
                        .to_cols_array()
                        .into_iter()
                        .zip(tick_before[joint].to_cols_array())
                        .map(|(end, before)| (end - before).abs())
                })
                .fold(0.0, f32::max);
            moved + END_POSE_UNITS
        }
    }
    mod the_engines_toggle_of_an_object {
        use super::*;
        use crate::anim::Cycle;
        use crate::rendering::activation;
        use crate::rendering::animated_objects::tests::{placed, rig};

        #[test]
        fn a_refused_toggle_leaves_the_scripts_waiting_on_the_object() {
            let (mut link, _, token) = waiting();
            let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
            link.animation_wait_started(token, playing(5.3));

            activation::toggle(
                &mut objects,
                &mut link,
                WAITER,
                refr_entity_id(WAITER),
                Some("player".to_owned()),
            );

            assert_eq!(
                run(&mut link),
                [],
                "the graph owns the animation: no toggle"
            );
        }

        #[test]
        fn a_toggle_that_started_ends_the_waits_on_the_object_with_false() {
            let (mut link, _, token) = waiting();
            let mut objects = AnimatedObjects::default();
            objects.apply_events(vec![placed(WAITER, &rig(&[("Open", Cycle::Clamp)]), true)]);
            link.animation_wait_started(token, playing(5.3));

            activation::toggle(
                &mut objects,
                &mut link,
                WAITER,
                refr_entity_id(WAITER),
                Some("player".to_owned()),
            );

            assert_eq!(run(&mut link), [message("False")]);
        }
    }

    mod the_frame_of_the_animated_objects {
        use super::*;
        use crate::anim::Cycle;
        use crate::anim::behavior::tests::pod::pod_sequences_lasting;
        use crate::anim::object_graph::ObjectGraphs;
        use crate::anim::object_graph::test_support::{rig_of, write_pod_unit};
        use crate::rendering::animated_objects::ActivatorKind;
        use crate::rendering::animated_objects::tests::graphs::placed_pod_on;
        use crate::rendering::auto_anim::AutoAnim;
        use crate::sim::pipboy::PipBoyAction;
        use crate::sim::{EyeHeights, PlayerMovement, SimCommand, WorldClock};

        fn sim_sending(reference: &str, name: &str) -> SimWorld {
            let mut sim = SimWorld::new(
                PlayerMovement::default(),
                EyeHeights::default(),
                WorldClock::fixture(),
            );
            for event in from_the_player(reference, name) {
                sim.send_graph_event(event);
            }
            sim
        }

        /// One frame of dt seconds.
        fn frame(
            streamed: Vec<AnimatedObjectEvent>,
            sim: &mut SimWorld,
            objects: &mut AnimatedObjects,
            dt: f32,
        ) {
            let (mut link, _, _) = waiting();
            advance_animated_objects(
                streamed,
                sim,
                objects,
                &mut link,
                &mut AutoAnim::from_env(),
                true,
                whole_frame(dt),
                tick_by_the_world_step,
            );
        }

        #[test]
        fn an_event_the_player_sent_advances_its_graph_in_the_frame_that_delivers_it() {
            let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
            let mut sim = sim_sending(WAITER, "Stage2");

            frame(vec![], &mut sim, &mut objects, CAPPED_STEP);

            let raised: Vec<String> = objects
                .take_markers()
                .into_iter()
                .map(|marker| marker.name)
                .collect();
            assert_eq!(
                raised,
                ["SoundPlay.FixtureOpen"],
                "the event started its clip and advanced it in the frame that delivered it"
            );
            assert_eq!(
                objects.graph_state_path(refr_entity_id(WAITER)).as_deref(),
                Some("stage2Transition")
            );
            assert_eq!(sim.drain_graph_events(), [], "the queue was taken");
        }

        /// A frame of the capped step moves the clip the event started past its end, which is
        /// shorter than the step: the tick follows the delivery within the frame.
        #[test]
        fn an_event_the_player_sent_advances_the_clip_it_started_by_the_frame_that_delivers_it() {
            const OPENING_SECONDS: f32 = 0.05;
            let root = tempfile::tempdir().unwrap();
            write_pod_unit(root.path());
            let mut objects =
                AnimatedObjects::with_graphs(ObjectGraphs::new(root.path().to_str().unwrap()));
            objects.apply_events(vec![placed_pod_on(
                WAITER,
                Some(POD_PROJECT.to_owned()),
                ActivatorKind::Other,
                rig_of(pod_sequences_lasting(OPENING_SECONDS, 2.0)),
            )]);
            let mut sim = sim_sending(WAITER, "Stage2");

            frame(vec![], &mut sim, &mut objects, CAPPED_STEP);

            let raised: Vec<String> = objects
                .take_markers()
                .into_iter()
                .map(|marker| marker.name)
                .collect();
            assert_eq!(
                raised,
                ["SoundPlay.FixtureOpen", "TransitionComplete", "Entered"],
                "the clip the event started ran to its end in the frame that delivered the event"
            );
            assert_eq!(
                objects.graph_state_path(refr_entity_id(WAITER)).as_deref(),
                Some("stage2State")
            );
        }

        #[test]
        fn an_event_the_player_sent_runs_the_clip_it_started_to_its_end_over_the_frames_that_follow()
         {
            let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
            let mut sim = sim_sending(WAITER, "Stage2");

            let mut raised: Vec<String> = Vec::new();
            for _ in 0..FRAMES_OF_THIRTY_SECONDS {
                frame(vec![], &mut sim, &mut objects, CAPPED_STEP);
                raised.extend(objects.take_markers().into_iter().map(|marker| marker.name));
            }

            assert_eq!(
                raised,
                ["SoundPlay.FixtureOpen", "TransitionComplete", "Entered"],
                "the clip the event started ran to its end"
            );
            assert_eq!(
                objects.graph_state_path(refr_entity_id(WAITER)).as_deref(),
                Some("stage2State")
            );
            assert_eq!(sim.drain_graph_events(), [], "the queue was taken");
        }

        /// 30 s of frames at the cap.
        const FRAMES_OF_THIRTY_SECONDS: usize = 450;

        /// The markers a spouse pod of the install raises over `seconds` of frames at the cap,
        /// the first of which delivers the player's `Stage2` to it, and over `then` seconds of
        /// such frames after them.
        fn real_cryopod_markers(seconds: f32, then: f32) -> (Vec<String>, Vec<String>) {
            let mut objects = real_graph_object("furniture/cryopod/cryopod02.nif", WAITER);
            let mut sim = sim_sending(WAITER, "Stage2");
            let mut raised = |seconds: f32, sim: &mut SimWorld| {
                let mut names = Vec::new();
                for _ in 0..(seconds / CAPPED_STEP).round() as usize {
                    frame(vec![], sim, &mut objects, CAPPED_STEP);
                    names.extend(objects.take_markers().into_iter().map(|marker| marker.name));
                }
                names
            };
            let first = raised(seconds, &mut sim);
            (first, raised(then, &mut sim))
        }

        /// The open of the spouse pod's `StagesCycle` has its sound key at the start of the clip,
        /// which the frame that delivers `Stage2` carries: the event is delivered before the
        /// tick, a tick first would leave the clip to the next frame.
        #[test]
        #[ignore = "needs the converted cryopod02 model, the StagesCycle graph unit and the behavior graph index"]
        fn real_install_the_player_event_opens_a_cryopod_in_the_frame_that_delivers_it() {
            let (delivering, _) = real_cryopod_markers(CAPPED_STEP, 0.0);

            assert!(
                delivering
                    .iter()
                    .any(|raised| raised == "SoundPlay.DRSVault111CryopodOpen"),
                "the sound key in the delivering frame: {delivering:?}"
            );
        }

        /// `TransitionComplete` is keyed at the end of the open in the converted clip. The frames
        /// of the 6 s after the event carry it and the sound key. Only what the frames contain is
        /// asserted, not the order within them.
        #[test]
        #[ignore = "needs the converted cryopod02 model, the StagesCycle graph unit and the behavior graph index"]
        fn real_install_the_player_event_opens_a_cryopod_over_the_six_seconds_of_frames_after_it() {
            let (frames, _) = real_cryopod_markers(6.0, 0.0);

            for marker in ["SoundPlay.DRSVault111CryopodOpen", "TransitionComplete"] {
                assert!(
                    frames.iter().any(|raised| raised == marker),
                    "{marker} in the frames after the event: {frames:?}"
                );
            }
        }

        #[test]
        #[ignore = "needs the converted cryopod02 model, the StagesCycle graph unit and the behavior graph index"]
        fn real_install_a_cryopod_completes_its_open_between_five_and_five_point_four_seconds() {
            let (before, after) = real_cryopod_markers(5.0, 0.4);

            let sound = "SoundPlay.DRSVault111CryopodOpen";
            assert!(before.iter().any(|raised| raised == sound), "{before:?}");
            assert!(
                !before.iter().any(|raised| raised == "TransitionComplete"),
                "{before:?}"
            );
            assert!(
                after.iter().any(|raised| raised == "TransitionComplete"),
                "{after:?}"
            );
            assert!(!after.iter().any(|raised| raised == sound), "{after:?}");
        }
        #[test]
        fn an_object_streamed_in_during_the_frame_takes_the_event_of_that_frame() {
            let root = tempfile::tempdir().unwrap();
            write_pod_unit(root.path());
            let mut objects =
                AnimatedObjects::with_graphs(ObjectGraphs::new(root.path().to_str().unwrap()));
            let mut sim = sim_sending(WAITER, "Stage2");

            frame(
                vec![placed_pod(WAITER, Some(POD_PROJECT.to_owned()))],
                &mut sim,
                &mut objects,
                0.1,
            );

            assert_eq!(
                objects.take_markers(),
                [MarkerReached {
                    key: WAITER.to_owned(),
                    name: "SoundPlay.FixtureOpen".to_owned()
                }]
            );
        }

        #[test]
        fn a_frame_without_events_moves_nothing() {
            let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
            let mut sim = sim_sending(WAITER, "Stage2");
            sim.drain_graph_events();
            let before = objects.graph_state_path(refr_entity_id(WAITER));
            frame(vec![], &mut sim, &mut objects, 30.0);

            assert_eq!(objects.take_markers(), []);
            assert_eq!(objects.graph_state_path(refr_entity_id(WAITER)), before);
        }

        const PICKUP: &str =
            crate::rendering::script_link::furniture_annotations::FORWARD_TARGET_PROJECTS[0];
        /// Past the annotation at 0.3 s of the one second seat clip.
        const SEAT_SECONDS_PAST_THE_MARKER: f32 = 0.4;
        const MARKER_SECONDS: f32 = 0.3;

        /// A sim whose animated player sits in `reference`, its seat clip raising `text` at 0.3 s,
        /// run for `seconds` of fixed steps.
        fn player_seated_in(reference: &str, text: &str, seconds: f32) -> SimWorld {
            use crate::anim::actor::tests::chime_animator_raising;
            use crate::sim::mouse_look::tests::original_settings;
            use crate::sim::player_anim::PlayerAnimation;
            use crate::sim::test_world::{SPAWN_AT, spawned_at, tick};

            let mut sim = spawned_at(flat_world(), SPAWN_AT);
            sim.install_player_animation(Box::new(PlayerAnimation::new(
                Box::new(chime_animator_raising(&[(MARKER_SECONDS, text)])),
                HashMap::new(),
                original_settings(),
            )));
            tick(&mut sim, 2);
            sim.apply(SimCommand::SitInFurniture {
                reference: reference.to_owned(),
            });
            sim.begin_furniture_animation(&[]);
            tick(&mut sim, (seconds / crate::sim::FIXED_DT).round() as u32);
            sim
        }

        /// One frame under a log; the lines it logged.
        fn frame_logged(sim: &mut SimWorld, objects: &mut AnimatedObjects) -> Vec<String> {
            let log = LinkLog::default();
            let subscriber = tracing_subscriber::layer::SubscriberExt::with(
                tracing_subscriber::registry(),
                log.clone(),
            );
            tracing::subscriber::with_default(subscriber, || {
                frame(vec![], sim, objects, CAPPED_STEP);
            });
            log.lines()
        }

        fn raised_markers(objects: &mut AnimatedObjects) -> Vec<String> {
            objects.take_markers().into_iter().map(|m| m.name).collect()
        }

        #[test]
        fn an_annotation_of_the_seated_player_drives_the_pickup_graph_in_the_next_frame() {
            let (_root, mut objects) = chime_objects(WAITER, Some(PICKUP));
            let mut sim = player_seated_in(WAITER, "Ring", SEAT_SECONDS_PAST_THE_MARKER);

            let log = frame_logged(&mut sim, &mut objects);

            assert_eq!(raised_markers(&mut objects), ["SoundPlay.Chime"]);
            assert_eq!(
                objects.graph_state_path(refr_entity_id(WAITER)).as_deref(),
                Some("Ringing")
            );
            assert!(
                log.iter().any(|line| line.contains("took it")),
                "the object's graph took the event: {log:?}"
            );
            assert_eq!(sim.drain_furniture_annotations(), [], "the queue was taken");
        }

        #[test]
        fn an_annotation_of_a_graph_that_is_no_forward_target_moves_nothing() {
            let (_root, mut objects) = chime_objects(WAITER, Some(CHIME_PROJECT));
            let mut sim = player_seated_in(WAITER, "Ring", SEAT_SECONDS_PAST_THE_MARKER);
            let before = objects.graph_state_path(refr_entity_id(WAITER));

            frame_logged(&mut sim, &mut objects);

            assert_eq!(raised_markers(&mut objects), Vec::<String>::new());
            assert_eq!(objects.graph_state_path(refr_entity_id(WAITER)), before);
        }

        #[test]
        fn an_annotation_that_is_no_event_of_the_pickup_graph_moves_nothing() {
            let (_root, mut objects) = chime_objects(WAITER, Some(PICKUP));
            let mut sim = player_seated_in(WAITER, "Nope", SEAT_SECONDS_PAST_THE_MARKER);
            let before = objects.graph_state_path(refr_entity_id(WAITER));

            let log = frame_logged(&mut sim, &mut objects);

            assert_eq!(raised_markers(&mut objects), Vec::<String>::new());
            assert_eq!(objects.graph_state_path(refr_entity_id(WAITER)), before);
            assert!(
                !log.iter().any(|line| line.contains("ignored the event")),
                "the name is never sent to the graph: {log:?}"
            );
        }

        #[test]
        fn the_explicit_events_of_the_frame_reach_the_graph_before_the_annotations() {
            let (_root, mut objects) = chime_objects(WAITER, Some(PICKUP));
            let mut sim = player_seated_in(WAITER, "Settle", SEAT_SECONDS_PAST_THE_MARKER);
            for event in from_the_player(WAITER, "Ring") {
                sim.send_graph_event(event);
            }

            frame_logged(&mut sim, &mut objects);

            assert_eq!(
                objects.graph_state_path(refr_entity_id(WAITER)).as_deref(),
                Some("Rung"),
                "Ring first, then the annotation that settles"
            );
        }

        #[test]
        fn scripts_waiting_on_the_furniture_end_when_its_graph_takes_the_annotation() {
            let (mut link, _, token) = waiting_for("Ring", "ChimeKey");
            link.animation_wait_started(token, playing(5.3));
            let (_root, mut objects) = chime_objects(WAITER, Some(PICKUP));
            let mut sim = player_seated_in(WAITER, "Ring", SEAT_SECONDS_PAST_THE_MARKER);

            advance_animated_objects(
                vec![],
                &mut sim,
                &mut objects,
                &mut link,
                &mut AutoAnim::from_env(),
                true,
                whole_frame(CAPPED_STEP),
                tick_by_the_world_step,
            );

            assert_eq!(run(&mut link), [message("False")]);
        }

        #[test]
        fn the_graph_takes_the_event_before_its_own_tick_of_that_frame() {
            let (mut link, _, _) = waiting_for("Ring", "ChimeKey");
            let (_root, mut objects) = chime_objects(WAITER, Some(PICKUP));
            let mut sim = player_seated_in(WAITER, "Ring", SEAT_SECONDS_PAST_THE_MARKER);

            advance_animated_objects(
                vec![],
                &mut sim,
                &mut objects,
                &mut link,
                &mut AutoAnim::from_env(),
                true,
                whole_frame(CAPPED_STEP),
                |objects, _| (0..30).for_each(|_| objects.tick(0.1)),
            );

            assert_eq!(
                raised_markers(&mut objects),
                ["SoundPlay.Chime", "ChimeKey"],
                "the frame's own tick ran the clip the event started to its end"
            );
        }

        /// Notifies the name of each event it hears: `SoundPlay.Chime` of itself and `Ring` of the
        /// player.
        fn chime_order_watcher() -> ObjectBuilder {
            script("ChimeOrderWatcher")
                .parent("ObjectReference")
                .function(
                    func("OnInit")
                        .local("player", "Actor")
                        .global_call("Game", "GetPlayer", "player", vec![])
                        .method(
                            "RegisterForAnimationEvent",
                            id("self"),
                            "::nonevar",
                            vec![id("self"), string("SoundPlay.Chime")],
                        )
                        .method(
                            "RegisterForAnimationEvent",
                            id("self"),
                            "::nonevar",
                            vec![id("player"), string("Ring")],
                        ),
                )
                .function(
                    func("OnAnimationEvent")
                        .param("akSource", "ObjectReference")
                        .param("asEventName", "String")
                        .global_call(
                            "Debug",
                            "Notification",
                            "::nonevar",
                            vec![id("asEventName")],
                        ),
                )
        }

        #[test]
        fn the_scripts_hear_the_graphs_marker_before_the_players_name_in_that_frame() {
            let mut link = link_with(base_types().add(chime_order_watcher()));
            load(
                &mut link,
                &cell(&[WAITER], &[(WAITER, "ChimeOrderWatcher")]),
            );
            run(&mut link);
            let (_root, mut objects) = chime_objects(WAITER, Some(PICKUP));
            let mut sim = player_seated_in(WAITER, "Ring", SEAT_SECONDS_PAST_THE_MARKER);

            advance_animated_objects(
                vec![],
                &mut sim,
                &mut objects,
                &mut link,
                &mut AutoAnim::from_env(),
                true,
                whole_frame(CAPPED_STEP),
                tick_by_the_world_step,
            );
            let lost = objects.take_lost();
            let markers = objects.take_markers();
            link.link.follow_frame(&mut sim, lost, markers);

            assert_eq!(
                run(&mut link),
                [message("SoundPlay.Chime"), message("Ring")]
            );
        }

        /// What `graph_events_for` logged for `candidates`, called once per entry of `calls`.
        fn filter_log(
            objects: &AnimatedObjects,
            calls: &[Vec<GraphEvent>],
            level: tracing::Level,
        ) -> Vec<String> {
            use crate::rendering::script_link::furniture_annotations::graph_events_for;
            let log = LinkLog::default();
            let subscriber = tracing_subscriber::layer::SubscriberExt::with(
                tracing_subscriber::registry(),
                log.clone(),
            );
            tracing::subscriber::with_default(subscriber, || {
                for candidates in calls {
                    graph_events_for(candidates.clone(), objects, &[PICKUP]);
                }
            });
            log.lines_at(level)
        }

        #[test]
        fn a_dropped_candidate_for_furniture_without_a_graph_is_said_once_per_reference() {
            let (_root, objects) = chime_objects(WAITER, None);
            let asked = from_the_player(WAITER, "Ring");

            let lines = filter_log(&objects, &[asked.clone(), asked], tracing::Level::DEBUG);

            let said: Vec<_> = lines
                .iter()
                .filter(|line| line.contains("runs no behavior graph"))
                .collect();
            assert_eq!(said.len(), 1, "{lines:?}");
            assert!(said[0].contains(WAITER), "{said:?}");
        }

        #[test]
        fn a_dropped_candidate_for_a_graph_that_is_no_forward_target_is_said_once_per_reference() {
            let (_root, objects) = chime_objects(WAITER, Some(CHIME_PROJECT));
            let asked = from_the_player(WAITER, "Ring");

            let lines = filter_log(&objects, &[asked.clone(), asked], tracing::Level::INFO);

            let said: Vec<_> = lines
                .iter()
                .filter(|line| line.contains("is no forward target"))
                .collect();
            assert_eq!(said.len(), 1, "{lines:?}");
            assert!(said[0].contains(CHIME_PROJECT), "{said:?}");
        }

        #[test]
        fn a_dropped_name_that_is_no_event_of_the_graph_is_said_once_per_reference_and_name() {
            let (_root, objects) = chime_objects(WAITER, Some(PICKUP));

            let lines = filter_log(
                &objects,
                &[
                    from_the_player(WAITER, "Nope"),
                    from_the_player(WAITER, "Nope"),
                    from_the_player(WAITER, "Other"),
                ],
                tracing::Level::DEBUG,
            );

            let said: Vec<_> = lines
                .iter()
                .filter(|line| line.contains("is no event of its graph"))
                .collect();
            assert_eq!(said.len(), 2, "{lines:?}");
            assert!(
                said[0].contains("Nope") && said[1].contains("Other"),
                "{said:?}"
            );
        }

        /// 0.9 s of fixed steps: past the marker, inside the one second seat clip.
        const STEPS_INSIDE_THE_SEAT_CLIP: usize = 54;

        #[test]
        fn a_marker_raised_once_reaches_the_furniture_graph_exactly_once() {
            use crate::sim::test_world::tick;
            let (_root, mut objects) = chime_objects(WAITER, Some(PICKUP));
            let mut sim = player_seated_in(WAITER, "Ring", 0.0);

            let mut log = Vec::new();
            for _ in 0..STEPS_INSIDE_THE_SEAT_CLIP {
                tick(&mut sim, 1);
                log.extend(frame_logged(&mut sim, &mut objects));
            }

            let deliveries: Vec<_> = log
                .iter()
                .filter(|line| {
                    line.contains("took the event 'Ring'")
                        || line.contains("ignored the event 'Ring'")
                })
                .collect();
            assert_eq!(deliveries.len(), 1, "{log:?}");
            assert!(deliveries[0].contains("took"), "{deliveries:?}");
        }

        /// A frame longer than the simulation's cap of 4 fixed steps of 1/60 s.
        const LONG_FRAME: f32 = 0.3;
        const LONG_FRAME_UNDER_THE_CLIP_CAP: f32 = 0.09;
        const CAPPED_STEP: f32 = 4.0 / 60.0;
        const FRAME_UNDER_THE_CAP: f32 = 0.05;
        /// A frame that brings the dev hook's interval of 3 s in two frames, not in 45.
        const AUTO_ANIM_FRAME: f32 = 1.6;
        /// The length a wait is told its clip has. With the wait's slack of one second the
        /// deadline is 2.99 s of clip time: 45 frames of the capped step 4/60 s, 34 of 0.09 s, 30
        /// of the clip clamp of 0.1 s.
        const TOLD_CLIP_SECONDS: f32 = 1.99;
        const FRAMES_BEFORE_THE_CAPPED_WAIT_ENDS: usize = 44;
        /// 33 x 0.09 s = 2.97 s is short of the deadline of 2.99 s.
        const FRAMES_UNDER_THE_CLAMP_BEFORE_THE_WAIT_ENDS: usize = 33;
        /// A frame over the clip clamp moves a clip by the clamp: 29 x 0.1 s = 2.9 s is short of
        /// the deadline of 2.99 s, 30 x 0.1 s = 3.0 s is past it.
        const FRAME_OVER_THE_CLIP_CLAMP: f32 = 0.15;
        const FRAMES_OVER_THE_CLAMP_BEFORE_THE_WAIT_ENDS: usize = 29;
        /// A clip of 3 s with its marker at 2.95 s: the capped step reaches the marker in the 45th
        /// frame (44 x 4/60 s = 2.933 s, 45 x 4/60 s = 3.0 s). The deadline of the wait is 3 s and
        /// its slack, 4 s, which 0.1 s per frame reaches in the 40th.
        const LONG_CLIP_SECONDS: f32 = 3.0;
        const LONG_CLIP_MARKER_SECONDS: f32 = 2.95;
        const LONG_CLIP_MARKER: &str = "TransitionComplete";
        const FRAMES_BEFORE_THE_LONG_CLIP_REACHES_ITS_MARKER: usize = 44;
        /// 30 frames of 0.3 s are 9 s, three times the deadline of 2.99 s.
        const FRAMES_OF_A_PAUSE: usize = 30;

        fn whole_frame(dt: f32) -> FrameTimes {
            FrameTimes {
                world: dt,
                frame: dt,
            }
        }

        fn tick_by_the_world_step(objects: &mut AnimatedObjects, times: FrameTimes) {
            objects.tick(times.world);
        }

        fn animated_player() -> SimWorld {
            use crate::anim::actor::tests::test_animator;
            use crate::sim::mouse_look::tests::original_settings;
            use crate::sim::player_anim::PlayerAnimation;
            use crate::sim::test_world::{SPAWN_AT, spawned_at, tick};

            let mut sim = spawned_at(flat_world(), SPAWN_AT);
            sim.install_player_animation(Box::new(PlayerAnimation::new(
                Box::new(test_animator()),
                HashMap::new(),
                original_settings(),
            )));
            tick(&mut sim, 2);
            sim
        }

        /// One object that has a clip `Open` of one second in `cycle`, and plays nothing.
        fn placed_object(cycle: Cycle) -> AnimatedObjects {
            use crate::rendering::animated_objects::tests::{placed, rig};

            let mut objects = AnimatedObjects::default();
            objects.apply_events(vec![placed(WAITER, &rig(&[("Open", cycle)]), true)]);
            objects
        }

        /// One object that plays its clip `Open` of one second in `cycle`, and nothing else.
        fn playing_object(cycle: Cycle) -> AnimatedObjects {
            let mut objects = placed_object(cycle);
            objects.play_named(refr_entity_id(WAITER), "Open").unwrap();
            objects
        }

        fn playing_clip_object() -> AnimatedObjects {
            playing_object(Cycle::Clamp)
        }

        /// How far the one clip of `objects` has played, in seconds.
        fn clip_seconds_played(objects: &AnimatedObjects) -> f32 {
            let skeleton = objects.skeletons().next().expect("one resident object");
            skeleton.model_pose[0].w_axis.x
        }

        fn player_clip_times(sim: &SimWorld) -> Vec<f32> {
            let times: Vec<f32> = sim
                .player_active_clip_states()
                .iter()
                .map(|clip| clip.time)
                .collect();
            assert!(!times.is_empty(), "the player's animation plays no clip");
            times
        }

        /// One frame as the game runs it: the objects take the world's time of the frame, then the
        /// simulation ticks.
        fn game_frame(sim: &mut SimWorld, objects: &mut AnimatedObjects, frame_dt: f32) {
            let world_dt = sim.world_dt(frame_dt);
            frame(vec![], sim, objects, world_dt);
            sim.tick(frame_dt);
        }

        fn assert_seconds(actual: f32, expected: f32) {
            assert!(
                (actual - expected).abs() < 1e-4,
                "advanced by {actual} s, expected {expected} s"
            );
        }

        /// The seconds the clip of the object and each clip of the player's animation advance in
        /// one game frame of `frame_dt` seconds.
        fn advances_in_a_frame(
            sim: &mut SimWorld,
            objects: &mut AnimatedObjects,
            frame_dt: f32,
        ) -> (f32, Vec<f32>) {
            let (object_before, player_before) =
                (clip_seconds_played(objects), player_clip_times(sim));
            game_frame(sim, objects, frame_dt);
            let player_after = player_clip_times(sim);
            let player = player_before
                .iter()
                .zip(&player_after)
                .map(|(before, after)| after - before)
                .collect();
            (clip_seconds_played(objects) - object_before, player)
        }

        #[test]
        fn a_lid_on_frame_time_takes_the_whole_frame_while_another_clip_takes_the_capped_step() {
            use crate::rendering::animated_objects::tests::{placed, rig};
            use crate::rendering::container_menu::LidsOnFrameTime;

            const LID: &str = "0A0000:Fallout4.esm";
            const DOOR: &str = "0A0001:Fallout4.esm";
            let rig = rig(&[("Open", Cycle::Clamp)]);
            let mut objects = AnimatedObjects::default();
            objects.apply_events(vec![placed(LID, &rig, true), placed(DOOR, &rig, true)]);
            for key in [LID, DOOR] {
                objects.play_named(refr_entity_id(key), "Open").unwrap();
            }
            let mut lids = LidsOnFrameTime::default();
            lids.set_moving([refr_entity_id(LID)]);
            let (mut link, _, _) = waiting();

            advance_animated_objects(
                vec![],
                &mut flat_world(),
                &mut objects,
                &mut link,
                &mut AutoAnim::from_env(),
                true,
                whole_frame(LONG_FRAME_UNDER_THE_CLIP_CAP),
                |objects, times| lids.advance_clips(objects, times),
            );

            let mut played: Vec<f32> = objects
                .skeletons()
                .map(|skeleton| skeleton.model_pose[0].w_axis.x)
                .collect();
            played.sort_by(f32::total_cmp);
            assert_eq!(played.len(), 2);
            assert_seconds(played[0], CAPPED_STEP);
            assert_seconds(played[1], LONG_FRAME_UNDER_THE_CLIP_CAP);
        }

        #[test]
        fn a_wait_on_a_plain_clip_gives_up_in_the_frame_the_clip_has_moved_its_length_and_the_slack()
         {
            let (mut link, _, token) = waiting();
            link.animation_wait_started(token, playing(TOLD_CLIP_SECONDS));
            let (mut sim, mut objects) = (animated_player(), playing_object(Cycle::Loop));
            let mut frame = || {
                advance_animated_objects(
                    vec![],
                    &mut sim,
                    &mut objects,
                    &mut link,
                    &mut AutoAnim::from_env(),
                    true,
                    whole_frame(LONG_FRAME),
                    tick_by_the_world_step,
                );
                frames(&mut link, LONG_FRAME, 1)
            };

            for _ in 0..FRAMES_BEFORE_THE_CAPPED_WAIT_ENDS {
                assert_eq!(
                    frame(),
                    [],
                    "the clip has not moved its length and the slack"
                );
            }
            assert_eq!(frame(), [message("False")]);
        }

        /// A wait told `TOLD_CLIP_SECONDS` on a looping clip of a lid on frame time, in frames of
        /// `frame_dt`: quiet for `frames_before`, then it gives up in the next frame.
        fn assert_a_lid_wait_gives_up_after(frames_before: usize, frame_dt: f32) {
            use crate::rendering::container_menu::LidsOnFrameTime;

            let (mut link, _, token) = waiting();
            link.animation_wait_started(token, playing(TOLD_CLIP_SECONDS));
            let (mut sim, mut objects) = (animated_player(), playing_object(Cycle::Loop));
            let mut lids = LidsOnFrameTime::default();
            lids.set_moving([refr_entity_id(WAITER)]);
            let mut frame = || {
                advance_animated_objects(
                    vec![],
                    &mut sim,
                    &mut objects,
                    &mut link,
                    &mut AutoAnim::from_env(),
                    true,
                    whole_frame(frame_dt),
                    |objects, times| lids.advance_clips(objects, times),
                );
                frames(&mut link, frame_dt, 1)
            };

            for _ in 0..frames_before {
                assert_eq!(
                    frame(),
                    [],
                    "the lid has not moved its length and the slack"
                );
            }
            assert_eq!(frame(), [message("False")]);
        }

        #[test]
        fn a_wait_on_a_lid_on_frame_time_gives_up_in_the_frame_the_lid_has_moved_its_length_and_the_slack()
         {
            assert_a_lid_wait_gives_up_after(
                FRAMES_UNDER_THE_CLAMP_BEFORE_THE_WAIT_ENDS,
                LONG_FRAME_UNDER_THE_CLIP_CAP,
            );
        }

        #[test]
        fn a_wait_on_a_lid_on_a_frame_over_the_clip_clamp_counts_the_clamp_and_not_the_frame() {
            assert_a_lid_wait_gives_up_after(
                FRAMES_OVER_THE_CLAMP_BEFORE_THE_WAIT_ENDS,
                FRAME_OVER_THE_CLIP_CLAMP,
            );
        }

        #[test]
        fn a_wait_on_a_clip_over_two_seconds_resumes_with_the_event_in_the_frame_the_clip_reaches_its_marker()
         {
            use crate::rendering::animated_objects::tests::{placed, rig_of_length};

            let (mut link, _, token) = waiting_for("Open", LONG_CLIP_MARKER);
            let rig = rig_of_length(
                &[("Open", Cycle::Clamp)],
                &[(LONG_CLIP_MARKER_SECONDS, LONG_CLIP_MARKER)],
                LONG_CLIP_SECONDS,
            );
            let mut objects = AnimatedObjects::default();
            objects.apply_events(vec![placed(WAITER, &rig, true)]);
            play_for_script(
                &mut objects,
                &mut link,
                WAITER,
                "Open",
                Some(AwaitedEvent {
                    token,
                    event: LONG_CLIP_MARKER,
                }),
            );
            let mut sim = animated_player();
            let mut frame = || {
                advance_animated_objects(
                    vec![],
                    &mut sim,
                    &mut objects,
                    &mut link,
                    &mut AutoAnim::from_env(),
                    true,
                    whole_frame(LONG_FRAME),
                    tick_by_the_world_step,
                );
                hand_over(&mut objects, &mut link);
                frames(&mut link, LONG_FRAME, 1)
            };

            for _ in 0..FRAMES_BEFORE_THE_LONG_CLIP_REACHES_ITS_MARKER {
                assert_eq!(
                    frame(),
                    [],
                    "the clip has not reached its marker, and the wait has not given up"
                );
            }
            assert_eq!(frame(), [message("True")]);
        }

        #[test]
        fn a_wait_on_a_clip_that_is_not_ticked_gives_up_after_its_length_and_the_slack_on_the_frames()
         {
            let (mut link, _, token) = waiting();
            link.animation_wait_started(token, playing(TOLD_CLIP_SECONDS));
            let (mut sim, mut objects) = (animated_player(), placed_object(Cycle::Clamp));
            let mut frame = || {
                advance_animated_objects(
                    vec![],
                    &mut sim,
                    &mut objects,
                    &mut link,
                    &mut AutoAnim::from_env(),
                    true,
                    whole_frame(LONG_FRAME_UNDER_THE_CLIP_CAP),
                    tick_by_the_world_step,
                );
                frames(&mut link, LONG_FRAME_UNDER_THE_CLIP_CAP, 1)
            };

            for _ in 0..FRAMES_UNDER_THE_CLAMP_BEFORE_THE_WAIT_ENDS {
                assert_eq!(frame(), [], "the slack of the clip has not passed");
            }
            assert_eq!(frame(), [message("False")]);
        }

        #[test]
        fn a_wait_on_a_plain_clip_stands_still_while_the_pipboy_pauses_the_world() {
            let (mut link, _, token) = waiting();
            link.animation_wait_started(token, playing(TOLD_CLIP_SECONDS));
            let (mut sim, mut objects) = (animated_player(), playing_object(Cycle::Loop));
            sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
            assert!(sim.paused_by_menu(), "the Pip-Boy did not pause the world");
            let before = clip_seconds_played(&objects);

            for _ in 0..FRAMES_OF_A_PAUSE {
                let world_dt = sim.world_dt(LONG_FRAME);
                advance_animated_objects(
                    vec![],
                    &mut sim,
                    &mut objects,
                    &mut link,
                    &mut AutoAnim::from_env(),
                    true,
                    FrameTimes {
                        world: world_dt,
                        frame: LONG_FRAME,
                    },
                    tick_by_the_world_step,
                );
                assert_eq!(
                    frames(&mut link, world_dt, 1),
                    [],
                    "the wait moved in a pause"
                );
            }

            assert_seconds(clip_seconds_played(&objects) - before, 0.0);
        }

        #[test]
        fn the_auto_anim_hook_waits_while_the_world_is_not_revealed() {
            let (mut sim, mut objects) = (animated_player(), placed_object(Cycle::Clamp));
            assert!(sim.player_eye().is_some(), "the player is placed");
            let (mut link, _, _) = waiting();
            let mut auto_anim = AutoAnim::toggling(&[WAITER]);
            let mut frame = |objects: &mut AnimatedObjects, world_revealed: bool| {
                advance_animated_objects(
                    vec![],
                    &mut sim,
                    objects,
                    &mut link,
                    &mut auto_anim,
                    world_revealed,
                    whole_frame(AUTO_ANIM_FRAME),
                    tick_by_the_world_step,
                );
                objects.is_playing(refr_entity_id(WAITER))
            };

            assert!(!frame(&mut objects, false), "1.6 s behind the black screen");
            assert!(!frame(&mut objects, false), "3.2 s behind the black screen");
            assert!(!frame(&mut objects, true), "1.6 s of the 3 s interval");
            assert!(frame(&mut objects, true), "3.2 s of the 3 s interval");
        }

        #[test]
        fn the_auto_anim_hook_waits_while_the_player_is_not_placed() {
            use crate::sim::test_world::{SPAWN_AT, spawned_at};

            let (mut sim, mut objects) = (flat_world(), placed_object(Cycle::Clamp));
            assert!(sim.player_eye().is_none(), "the player is not placed");
            let (mut link, _, _) = waiting();
            let mut auto_anim = AutoAnim::toggling(&[WAITER]);
            let mut frame = |sim: &mut SimWorld, objects: &mut AnimatedObjects| {
                advance_animated_objects(
                    vec![],
                    sim,
                    objects,
                    &mut link,
                    &mut auto_anim,
                    true,
                    whole_frame(AUTO_ANIM_FRAME),
                    tick_by_the_world_step,
                );
                objects.is_playing(refr_entity_id(WAITER))
            };

            assert!(!frame(&mut sim, &mut objects), "1.6 s without a player");
            assert!(!frame(&mut sim, &mut objects), "3.2 s without a player");
            let mut sim = spawned_at(sim, SPAWN_AT);
            assert!(!frame(&mut sim, &mut objects), "1.6 s of the 3 s interval");
            assert!(frame(&mut sim, &mut objects), "3.2 s of the 3 s interval");
        }

        /// Two frames of `times` against the hook's interval of 3 s (`auto_anim.rs:13`): a world
        /// time of 1.6 s per frame toggles in the second frame and not in the first.
        fn assert_the_auto_anim_hook_toggles_in_the_second_frame_of(times: FrameTimes) {
            let (mut sim, mut objects) = (animated_player(), placed_object(Cycle::Clamp));
            let (mut link, _, _) = waiting();
            let mut auto_anim = AutoAnim::toggling(&[WAITER]);
            let mut frame = |objects: &mut AnimatedObjects| {
                advance_animated_objects(
                    vec![],
                    &mut sim,
                    objects,
                    &mut link,
                    &mut auto_anim,
                    true,
                    times,
                    tick_by_the_world_step,
                );
                objects.is_playing(refr_entity_id(WAITER))
            };

            assert!(!frame(&mut objects), "1.6 s of the 3 s interval");
            assert!(frame(&mut objects), "3.2 s of the 3 s interval");
        }

        #[test]
        fn the_auto_anim_hook_counts_the_raw_frame_while_the_clips_take_the_capped_step() {
            assert_the_auto_anim_hook_toggles_in_the_second_frame_of(whole_frame(AUTO_ANIM_FRAME));
        }

        #[test]
        fn the_auto_anim_hook_counts_the_world_time_and_not_the_frames_own_time() {
            assert_the_auto_anim_hook_toggles_in_the_second_frame_of(FrameTimes {
                world: AUTO_ANIM_FRAME,
                frame: FRAME_UNDER_THE_CAP,
            });
        }

        #[test]
        fn the_capped_frame_times_cap_the_world_and_keep_the_frames_own_time() {
            let capped = FrameTimes {
                world: AUTO_ANIM_FRAME,
                frame: LONG_FRAME,
            }
            .world_capped();

            assert_seconds(capped.world, CAPPED_STEP);
            assert_seconds(capped.frame, LONG_FRAME);
        }

        #[test]
        fn a_long_frame_advances_a_clip_object_and_the_players_animation_by_the_same_capped_step() {
            let (mut sim, mut objects) = (animated_player(), playing_clip_object());

            let (object, player) = advances_in_a_frame(&mut sim, &mut objects, LONG_FRAME);

            assert_seconds(object, CAPPED_STEP);
            for advance in player {
                assert_seconds(advance, CAPPED_STEP);
            }
        }

        #[test]
        fn a_frame_under_the_cap_advances_a_clip_object_and_the_players_animation_by_the_frame() {
            let (mut sim, mut objects) = (animated_player(), playing_clip_object());

            let (object, player) = advances_in_a_frame(&mut sim, &mut objects, FRAME_UNDER_THE_CAP);

            assert_seconds(object, FRAME_UNDER_THE_CAP);
            for advance in player {
                assert_seconds(advance, FRAME_UNDER_THE_CAP);
            }
        }

        #[test]
        fn a_clip_object_stands_still_while_the_pipboy_pauses_the_world() {
            let (mut sim, mut objects) = (animated_player(), playing_clip_object());
            sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
            assert!(sim.paused_by_menu(), "the Pip-Boy did not pause the world");
            let before = clip_seconds_played(&objects);

            game_frame(&mut sim, &mut objects, LONG_FRAME);

            assert_seconds(clip_seconds_played(&objects) - before, 0.0);
        }

        #[test]
        fn a_clip_object_advances_by_the_capped_step_while_a_load_holds_the_simulation() {
            let (mut sim, mut objects) = (animated_player(), playing_clip_object());
            sim.set_fold_hold(true);
            let before = clip_seconds_played(&objects);

            game_frame(&mut sim, &mut objects, LONG_FRAME);

            assert_seconds(clip_seconds_played(&objects) - before, CAPPED_STEP);
        }

        /// The frames of `LONG_FRAME` that bring the capped steps just short of, and just past,
        /// the two seconds of the pod's opening clip.
        const FRAMES_SHORT_OF_THE_OPENING: usize = 29;
        const FRAMES_PAST_THE_OPENING: usize = 31;

        fn pod_after_long_frames(frames: usize) -> Option<String> {
            let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
            let mut sim = sim_sending(WAITER, "Stage2");
            for _ in 0..frames {
                frame(vec![], &mut sim, &mut objects, LONG_FRAME);
            }
            objects.graph_state_path(refr_entity_id(WAITER))
        }

        #[test]
        fn a_graph_object_is_still_opening_after_long_frames_whose_capped_steps_fall_short_of_the_clip()
         {
            assert_eq!(
                pod_after_long_frames(FRAMES_SHORT_OF_THE_OPENING).as_deref(),
                Some("stage2Transition")
            );
        }

        #[test]
        fn a_graph_object_has_opened_after_long_frames_whose_capped_steps_pass_the_clip() {
            assert_eq!(
                pod_after_long_frames(FRAMES_PAST_THE_OPENING).as_deref(),
                Some("stage2State")
            );
        }
    }

    /// What the frame does for the wait requests among `actions`, in order.
    fn engine_plays(objects: &mut AnimatedObjects, link: &mut Linked, actions: Vec<EngineAction>) {
        for (reference, clip, event, token) in wait_requests(actions) {
            play_for_script(
                objects,
                link,
                &reference,
                &clip,
                Some(AwaitedEvent {
                    token,
                    event: &event,
                }),
            );
        }
    }

    #[test]
    fn two_waits_asked_in_one_frame_are_each_decided_by_their_own_request() {
        let cell = Arc::new(CellScripts {
            placements: vec![placement(WAITER, true)],
            scripts: HashMap::from([(
                WAITER.to_owned(),
                vec![attached("FirstWaiter"), attached("SecondWaiter")],
            )]),
            ..CellScripts::default()
        });
        let mut link = link_with(
            base_types()
                .add(waiter_named(
                    "FirstWaiter",
                    "first ",
                    "Stage2",
                    "TransitionComplete",
                ))
                .add(waiter_named(
                    "SecondWaiter",
                    "second ",
                    "Stage2",
                    "TransitionComplete",
                )),
        );
        load(&mut link, &cell);
        run(&mut link);
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
        let log = LinkLog::default();
        let subscriber = tracing_subscriber::layer::SubscriberExt::with(
            tracing_subscriber::registry(),
            log.clone(),
        );

        let (at_once, later) = tracing::subscriber::with_default(subscriber, || {
            link.activate(WAITER, Some(&player_form().identity));
            let actions = run(&mut link);
            assert_eq!(wait_requests(actions.clone()).len(), 2, "{actions:?}");
            engine_plays(&mut objects, &mut link, actions);
            (run(&mut link), pump(&mut objects, &mut link, 0.1, 25))
        });

        assert_eq!(
            at_once,
            [message("second False")],
            "the graph took the first request and ignored the second"
        );
        assert_eq!(later, [message("first True")]);
        let errors = log.lines_at(tracing::Level::ERROR);
        assert_eq!(
            errors,
            [
                "PlayAnimationAndWait(\"Stage2\", \"TransitionComplete\") by SecondWaiter.OnActivate on W ends without the event: its behavior graph ignored it"
            ],
        );
    }

    #[test]
    fn a_graph_that_ignores_the_event_ends_the_wait_at_once_and_leaves_the_other_waits_alone() {
        let (mut link, _, first) = waiting();
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "Stage2",
            Some(await_marker(first)),
        );
        link.activate(WAITER, Some(&player_form().identity));
        let second = token_of(run(&mut link));

        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "Stage2",
            Some(await_marker(second)),
        );

        assert_eq!(run(&mut link), [message("False")], "the second wait");
        assert_eq!(pump(&mut objects, &mut link, 0.1, 24), [message("True")]);
    }

    #[test]
    fn a_plain_event_a_graph_ignores_replaces_nothing_and_one_it_takes_ends_the_waits() {
        let (mut link, _, token) = waiting();
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "Stage2",
            Some(await_marker(token)),
        );

        play_for_script(&mut objects, &mut link, WAITER, "Stage1", None);
        assert_eq!(run(&mut link), [], "the graph ignored it");

        objects.tick(2.5);
        play_for_script(&mut objects, &mut link, WAITER, "Stage1", None);
        assert_eq!(run(&mut link), [message("False")], "the graph took it");
    }

    #[test]
    fn an_object_without_a_graph_plays_the_clip_and_the_wait_ends_true_on_its_marker() {
        let (mut link, _, token) = waiting();
        let (_root, mut objects) = pod_objects_for(WAITER, &[]);

        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "Stage2Transition",
            Some(await_marker(token)),
        );

        assert_eq!(pump(&mut objects, &mut link, 0.1, 19), []);
        assert_eq!(pump(&mut objects, &mut link, 0.1, 5), [message("True")]);
    }

    #[test]
    fn an_object_without_a_graph_whose_clip_lacks_the_marker_ends_the_wait_at_once() {
        let (mut link, _, token) = waiting();
        let (_root, mut objects) = pod_objects_for(WAITER, &[]);

        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "Stage2",
            Some(await_marker(token)),
        );

        assert_eq!(run(&mut link), [message("False")]);
    }

    #[test]
    fn a_clip_a_script_plays_on_an_object_without_a_graph_ends_the_waits_on_it() {
        let (mut link, _, token) = waiting();
        let (_root, mut objects) = pod_objects_for(WAITER, &[]);
        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "Stage2Transition",
            Some(await_marker(token)),
        );

        play_for_script(&mut objects, &mut link, WAITER, "Stage2", None);

        assert_eq!(run(&mut link), [message("False")]);
    }

    #[test]
    fn a_graph_that_fails_ends_the_wait_with_false_and_is_logged_as_an_error_once() {
        let (mut link, _, token) = waiting();
        let (_root, mut objects) = objects_with_a_failing_graph(WAITER);
        let log = LinkLog::default();
        let subscriber = tracing_subscriber::layer::SubscriberExt::with(
            tracing_subscriber::registry(),
            log.clone(),
        );

        tracing::subscriber::with_default(subscriber, || {
            play_for_script(
                &mut objects,
                &mut link,
                WAITER,
                "Stage2",
                Some(await_marker(token)),
            );
        });

        assert_eq!(run(&mut link), [message("False")]);
        let errors = log.lines_at(tracing::Level::ERROR);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with(&format!(
                "PlayAnimationAndWait(\"Stage2\", \"TransitionComplete\") by Waiter.OnActivate on W ends without the event: its behavior graph {POD_PROJECT} could not take the event 'Stage2': its behavior graph posed "
            )),
            "{errors:?}"
        );
    }

    /// What `body` gave, and what was logged while it ran.
    pub(super) fn log_while<T>(body: impl FnOnce() -> T) -> (T, LinkLog) {
        let log = LinkLog::default();
        let subscriber = tracing_subscriber::layer::SubscriberExt::with(
            tracing_subscriber::registry(),
            log.clone(),
        );
        let result = tracing::subscriber::with_default(subscriber, body);
        (result, log)
    }

    /// What `body` gave, and what was logged at error level while it ran.
    fn errors_while<T>(body: impl FnOnce() -> T) -> (T, Vec<String>) {
        let (result, log) = log_while(body);
        (result, log.lines_at(tracing::Level::ERROR))
    }

    #[test]
    fn a_graph_that_stops_while_the_script_waits_ends_the_wait_with_false_and_an_error() {
        let (mut link, _, token) = waiting();
        let (_root, mut objects) = objects_whose_graph_stops(WAITER);
        link.animation_wait_started(token, WaitStart::Playing { clip_length: None });

        let (resumed, errors) = errors_while(|| pump(&mut objects, &mut link, 0.1, 1));

        assert_eq!(resumed, [message("False")]);
        assert!(
            errors.iter().any(|line| line.starts_with(
                "PlayAnimationAndWait(\"Stage2\", \"TransitionComplete\") by Waiter.OnActivate on W ends without the event: its behavior graph genericbehaviors/stagescycle/stagescycle.hkx stopped: "
            )),
            "{errors:?}"
        );
        assert!(
            matches!(objects.send_event(refr_entity_id(WAITER), "Stage2"), GraphReply::Failed(reason) if reason.contains("is unavailable")),
            "the graph is unavailable from then on"
        );
    }

    #[test]
    fn a_reference_placed_anew_over_its_running_graph_ends_the_wait_with_false_and_an_error() {
        let (mut link, _, token) = waiting();
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "Stage2",
            Some(await_marker(token)),
        );

        let (resumed, errors) = errors_while(|| {
            objects.apply_events(vec![placed_pod(WAITER, Some(POD_PROJECT.to_owned()))]);
            pump(&mut objects, &mut link, 0.1, 30)
        });

        assert_eq!(
            resumed,
            [message("False")],
            "the new graph starts in stage1State"
        );
        assert_eq!(
            errors,
            [
                "PlayAnimationAndWait(\"Stage2\", \"TransitionComplete\") by Waiter.OnActivate on W ends without the event: it was placed anew, and its behavior graph genericbehaviors/stagescycle/stagescycle.hkx starts over"
            ]
        );
    }

    #[test]
    fn a_graph_that_took_an_event_but_cannot_pose_it_ends_the_earlier_wait_with_false_and_an_error()
    {
        let (mut link, _, token) = waiting();
        let (_root, mut objects) = objects_with_a_failing_graph(WAITER);
        link.animation_wait_started(token, WaitStart::Playing { clip_length: None });

        let ((), errors) =
            errors_while(|| play_for_script(&mut objects, &mut link, WAITER, "Stage2", None));

        assert_eq!(run(&mut link), [message("False")]);
        assert!(
            errors.iter().any(|line| line.starts_with(
                "PlayAnimationAndWait(\"Stage2\", \"TransitionComplete\") by Waiter.OnActivate on W ends without the event: its behavior graph genericbehaviors/stagescycle/stagescycle.hkx could not take the event 'Stage2': "
            )),
            "{errors:?}"
        );
    }

    #[test]
    fn a_wait_whose_request_is_unanswered_when_its_object_is_placed_anew_is_decided_by_its_request()
    {
        let (mut link, _, token) = waiting();
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
        objects.apply_events(vec![placed_pod(WAITER, Some(POD_PROJECT.to_owned()))]);
        hand_over(&mut objects, &mut link);
        assert_eq!(run(&mut link), [], "nothing played for it yet");

        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "Stage2",
            Some(await_marker(token)),
        );

        assert_eq!(pump(&mut objects, &mut link, 0.1, 25), [message("True")]);
    }

    fn detach(link: &mut Linked, key: &str) {
        link.vm
            .as_mut()
            .unwrap()
            .detach(&crate::rendering::script_link::identity(key));
    }

    #[test]
    fn a_wait_whose_script_was_detached_while_it_waits_goes_with_its_stack() {
        let (mut link, _, token) = waiting();
        link.animation_wait_started(token, playing(5.3));

        detach(&mut link, WAITER);
        let (resumed, errors) = errors_while(|| {
            let first = run(&mut link);
            link.animation_event(WAITER, "TransitionComplete".to_owned());
            (first, run(&mut link))
        });

        assert_eq!(resumed, (vec![], vec![]));
        assert_eq!(
            errors,
            Vec::<String>::new(),
            "nothing completes the gone stack"
        );
    }

    #[test]
    fn a_wait_that_ended_but_was_not_resumed_yet_goes_with_its_detached_stack() {
        let (mut link, _, token) = waiting();
        link.animation_wait_started(token, WaitStart::NotPlayed("no clip".to_owned()));

        detach(&mut link, WAITER);
        let (resumed, errors) = errors_while(|| run(&mut link));

        assert_eq!(resumed, []);
        assert_eq!(errors, Vec::<String>::new());
    }

    #[test]
    fn completing_a_wait_no_script_stack_waits_on_is_an_error() {
        let (mut link, _, _) = waiting();
        let orphan = LatentToken(999);
        link.apply(vec![crate::papyrus::ScriptEffect::PlayAnimationAndWait {
            target: crate::rendering::script_link::identity(WAITER),
            name: "Stage2".to_owned(),
            event: "TransitionComplete".to_owned(),
            token: orphan,
            caller: "Nobody.Waits".to_owned(),
        }]);
        link.animation_wait_started(orphan, WaitStart::NotPlayed("no clip".to_owned()));

        let (_, errors) = errors_while(|| run(&mut link));

        assert_eq!(
            errors,
            ["no script waits on the latent token LatentToken(999)"]
        );
    }

    #[test]
    fn the_script_resumes_with_false_when_every_cell_is_cleared_while_it_waits() {
        let (mut link, _, token) = waiting();
        link.animation_wait_started(token, playing(5.3));

        link.apply_cell_events(vec![ScriptCellEvent::Cleared]);

        assert_eq!(run(&mut link), [message("False")]);
    }

    #[test]
    fn a_clip_without_the_awaited_marker_ends_an_earlier_wait_on_the_same_object() {
        let (mut link, _, first) = waiting();
        let (_root, mut objects) = pod_objects_for(WAITER, &[]);
        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "Stage2Transition",
            Some(await_marker(first)),
        );
        link.activate(WAITER, Some(&player_form().identity));
        let second = token_of(run(&mut link));

        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "Stage2",
            Some(await_marker(second)),
        );

        assert_eq!(run(&mut link), [message("False"), message("False")]);
        assert_eq!(pump(&mut objects, &mut link, 0.1, 30), []);
    }

    #[test]
    fn an_event_another_object_raises_does_not_end_the_wait() {
        const OTHER: &str = "OTHER";
        let (mut link, _, token) = waiting_for("Stage1", "Entered");
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
        objects.apply_events(vec![placed_pod(OTHER, Some(POD_PROJECT.to_owned()))]);
        play_for_script(&mut objects, &mut link, WAITER, "Stage2", None);
        assert_eq!(pump(&mut objects, &mut link, 0.1, 25), []);
        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "Stage1",
            Some(AwaitedEvent {
                token,
                event: "Entered",
            }),
        );

        play_for_script(&mut objects, &mut link, OTHER, "Stage2", None);

        assert_eq!(
            pump(&mut objects, &mut link, 0.1, 25),
            [],
            "the other pod raised Entered"
        );
    }

    /// `Stage2` raises `SoundPlay.FixtureOpen` as the graph takes it; `TransitionComplete` then moves on
    /// at once and raises `Entered`. The earlier request's event is not the waiting one's.
    #[test]
    fn an_event_an_earlier_request_of_the_frame_raised_does_not_end_a_later_wait() {
        let (mut link, _, token) = waiting_for("TransitionComplete", "SoundPlay.FixtureOpen");
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);

        play_for_script(&mut objects, &mut link, WAITER, "Stage2", None);
        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "TransitionComplete",
            Some(AwaitedEvent {
                token,
                event: "SoundPlay.FixtureOpen",
            }),
        );

        assert_eq!(pump(&mut objects, &mut link, 0.1, 1), []);
        assert_eq!(
            pump(&mut objects, &mut link, 0.1, 30),
            [],
            "the wait stays open"
        );
    }

    #[test]
    fn a_graph_wait_on_an_object_whose_graph_is_unavailable_ends_with_false_and_one_error() {
        let (mut link, _, token) = waiting();
        let (mut objects, _) = pods_without_their_unit(&[WAITER]);

        let ((), errors) = errors_while(|| {
            play_for_script(
                &mut objects,
                &mut link,
                WAITER,
                "Stage2",
                Some(await_marker(token)),
            );
        });

        assert_eq!(run(&mut link), [message("False")]);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with(&format!(
                "PlayAnimationAndWait(\"Stage2\", \"TransitionComplete\") by Waiter.OnActivate on W ends without the event: its behavior graph {POD_PROJECT} is unavailable: the graph cannot be loaded: "
            )),
            "{errors:?}"
        );
    }

    #[test]
    fn an_event_for_an_object_whose_graph_is_unavailable_is_one_error_also_without_a_wait() {
        let (mut link, _, _) = waiting();
        let (mut objects, _) = pods_without_their_unit(&[WAITER]);

        let ((), errors) =
            errors_while(|| play_for_script(&mut objects, &mut link, WAITER, "Stage2", None));

        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with(&format!(
                "PlayAnimation(\"Stage2\") on W: its behavior graph {POD_PROJECT} is unavailable: the graph cannot be loaded: "
            )),
            "{errors:?}"
        );
    }

    #[test]
    fn a_request_that_fails_ends_an_earlier_wait_for_an_event_it_raised_with_false() {
        let (mut link, _, token) = waiting_for("Stage2", "SoundPlay.FixtureOpen");
        let (_root, mut objects) = objects_with_a_failing_graph(WAITER);
        link.animation_wait_started(token, WaitStart::Playing { clip_length: None });

        let ((), errors) =
            errors_while(|| play_for_script(&mut objects, &mut link, WAITER, "Stage2", None));

        assert_eq!(run(&mut link), [message("False")], "the graph raised it");
        assert!(
            errors.iter().any(|line| line.starts_with(&format!(
                "PlayAnimationAndWait(\"Stage2\", \"SoundPlay.FixtureOpen\") by Waiter.OnActivate on W ends without the event: its behavior graph {POD_PROJECT} could not take the event 'Stage2': "
            ))),
            "{errors:?}"
        );
    }

    #[test]
    fn an_event_a_graph_raises_in_a_tick_whose_pose_fails_ends_the_wait_with_false_not_true() {
        let (mut link, _, token) = waiting();
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "Stage2",
            Some(await_marker(token)),
        );
        assert_eq!(pump(&mut objects, &mut link, 0.1, 19), []);
        break_the_pose_of(&mut objects, WAITER);

        let (resumed, errors) = errors_while(|| pump(&mut objects, &mut link, 0.5, 1));

        assert_eq!(resumed, [message("False")], "the tick crossed the key");
        assert!(
            errors.iter().any(|line| line.starts_with(&format!(
                "PlayAnimationAndWait(\"Stage2\", \"TransitionComplete\") by Waiter.OnActivate on W ends without the event: its behavior graph {POD_PROJECT} stopped: "
            ))),
            "{errors:?}"
        );
        assert!(matches!(
            objects.send_event(refr_entity_id(WAITER), "Stage1"),
            GraphReply::Failed(_)
        ));
    }

    #[test]
    fn a_marker_the_new_state_of_an_object_placed_anew_raises_does_not_end_a_wait_on_the_old_one() {
        let (mut link, _, token) = waiting_for("Spin", "Key");
        let keys_every_twentieth: Vec<_> =
            (0..20).map(|step| (step as f32 / 20.0, "Key")).collect();
        let spinner = crate::rendering::animated_objects::tests::rig_with_markers(
            &[("Spin", crate::anim::Cycle::Loop)],
            &keys_every_twentieth,
        );
        let place = || crate::rendering::animated_objects::tests::placed(WAITER, &spinner, false);
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![place()]);
        link.animation_wait_started(token, playing(5.0));
        assert_eq!(
            pump(&mut objects, &mut link, 0.0, 1),
            [],
            "the loop still waits"
        );

        objects.apply_events(vec![place()]);
        let resumed = pump(&mut objects, &mut link, 0.1, 1);

        assert_eq!(
            resumed,
            [message("False")],
            "the loop the new placement starts passes a Key in every frame"
        );
    }

    #[test]
    fn a_graph_wait_for_a_name_the_graph_can_never_raise_ends_with_false_and_an_error_at_once() {
        let (mut link, _, token) = waiting_for("Stage2", "Stage3");
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);

        let ((), errors) = errors_while(|| {
            play_for_script(
                &mut objects,
                &mut link,
                WAITER,
                "Stage2",
                Some(AwaitedEvent {
                    token,
                    event: "Stage3",
                }),
            );
        });

        assert_eq!(run(&mut link), [message("False")]);
        assert_eq!(
            errors,
            [format!(
                "PlayAnimationAndWait(\"Stage2\", \"Stage3\") by Waiter.OnActivate on W ends without the event: its behavior graph {POD_PROJECT} has no event or text key \"Stage3\""
            )]
        );
    }

    #[test]
    fn a_request_the_graph_takes_but_whose_name_it_cannot_raise_still_ends_the_earlier_waits() {
        let (mut link, _, first) = waiting_for("TransitionComplete", "Stage3");
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);
        play_for_script(&mut objects, &mut link, WAITER, "Stage2", None);
        link.animation_wait_started(first, WaitStart::Playing { clip_length: None });
        link.activate(WAITER, Some(&player_form().identity));
        let second = token_of(run(&mut link));

        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "TransitionComplete",
            Some(AwaitedEvent {
                token: second,
                event: "Stage3",
            }),
        );

        assert_eq!(
            run(&mut link),
            [message("False"), message("False")],
            "the graph took the event, which replaces what the first waited on"
        );
    }

    #[test]
    fn a_graph_wait_finds_its_event_in_another_case_and_with_blanks_around_it() {
        const AWAITED: &str = " transitioncomplete ";
        let (mut link, _, token) = waiting_for("Stage2", AWAITED);
        let (_root, mut objects) = pod_objects_for(WAITER, &[POD_PROJECT]);

        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "Stage2",
            Some(AwaitedEvent {
                token,
                event: AWAITED,
            }),
        );

        assert_eq!(pump(&mut objects, &mut link, 0.1, 25), [message("True")]);
    }

    #[test]
    fn a_clip_wait_whose_object_is_placed_anew_ends_with_false_and_a_warning() {
        let (mut link, _, token) = waiting();
        let (_root, mut objects) = pod_objects_for(WAITER, &[]);
        play_for_script(
            &mut objects,
            &mut link,
            WAITER,
            "Stage2Transition",
            Some(await_marker(token)),
        );

        let (resumed, log) = log_while(|| {
            objects.apply_events(vec![placed_pod(WAITER, None)]);
            pump(&mut objects, &mut link, 0.1, 1)
        });

        assert_eq!(resumed, [message("False")]);
        assert_eq!(log.lines_at(tracing::Level::ERROR), Vec::<String>::new());
        assert!(
            log.lines_at(tracing::Level::WARN).contains(
                &"PlayAnimationAndWait(\"Stage2\", \"TransitionComplete\") by Waiter.OnActivate on W ends without the event: it was placed anew and starts over".to_owned()
            ),
            "{:?}",
            log.lines()
        );
    }

    #[test]
    fn a_wait_whose_reference_unloads_ends_with_false_and_a_warning() {
        let (mut link, cell, token) = waiting();
        link.animation_wait_started(token, playing(5.3));

        let (resumed, log) = log_while(|| {
            link.apply_cell_events(vec![ScriptCellEvent::Unloaded(cell)]);
            run(&mut link)
        });

        assert_eq!(resumed, [message("False")]);
        assert_eq!(log.lines_at(tracing::Level::ERROR), Vec::<String>::new());
        assert!(
            log.lines_at(tracing::Level::WARN)
                .iter()
                .any(|line| line.contains("by Waiter.OnActivate on W ends without the event")),
            "{:?}",
            log.lines()
        );
    }

    #[test]
    fn an_activation_that_moves_the_object_ends_the_wait_with_false() {
        let (mut link, _, token) = waiting();
        link.animation_wait_started(token, playing(5.3));

        link.animation_replaced(WAITER);

        assert_eq!(run(&mut link), [message("False")]);
    }

    #[test]
    fn a_marker_before_the_engine_started_the_clip_does_not_resume_the_script() {
        let (mut link, _, token) = waiting();

        link.animation_event(WAITER, "TransitionComplete".to_owned());
        assert_eq!(run(&mut link), []);

        link.animation_wait_started(token, playing(5.3));
        link.animation_event(WAITER, "TransitionComplete".to_owned());
        assert_eq!(run(&mut link), [message("True")]);
    }

    #[test]
    fn a_wait_ends_with_false_when_the_clip_and_its_slack_have_passed_to_the_instant() {
        let (mut link, _, token) = waiting();
        link.animation_wait_started(token, playing(0.5));

        // 1.5 s of clip time and slack, in frames of 1/16 s: 24 of them, in whole binary fractions.
        assert_eq!(frames(&mut link, 0.0625, 23), []);
        assert_eq!(frames(&mut link, 0.0625, 1), [message("False")]);
    }
    fn token_of(actions: Vec<EngineAction>) -> LatentToken {
        actions
            .into_iter()
            .find_map(|action| match action {
                EngineAction::PlayAnimationAndWait { token, .. } => Some(token),
                _ => None,
            })
            .expect("the call asks the engine to play the clip")
    }

    #[test]
    fn a_wait_that_ended_with_the_marker_does_not_resume_again_on_timeout_or_unload() {
        let (mut link, cell, token) = waiting();
        link.animation_wait_started(token, playing(0.5));
        link.animation_event(WAITER, "TransitionComplete".to_owned());
        assert_eq!(run(&mut link), [message("True")]);

        let later = link.tick_with_budget(5.0, &mut InstructionBudget::new(100_000));
        link.apply_cell_events(vec![ScriptCellEvent::Unloaded(cell)]);

        assert_eq!(later, []);
        assert_eq!(run(&mut link), []);
    }

    #[test]
    fn ticks_of_no_time_never_time_a_wait_out() {
        let (mut link, _, token) = waiting();
        link.animation_wait_started(token, playing(0.0));

        for _ in 0..50 {
            assert_eq!(run(&mut link), []);
        }

        link.animation_event(WAITER, "TransitionComplete".to_owned());
        assert_eq!(run(&mut link), [message("True")]);
    }

    #[test]
    fn a_marker_that_comes_in_the_frame_of_the_deadline_beats_the_deadline() {
        let (mut link, _, token) = waiting();
        link.animation_wait_started(token, playing(2.0));

        link.animation_event(WAITER, "TransitionComplete".to_owned());

        assert_eq!(
            link.tick_with_budget(3.0, &mut InstructionBudget::new(100_000)),
            [message("True")]
        );
    }

    #[test]
    fn a_marker_names_surrounding_whitespace_does_not_stop_the_wait_from_resuming() {
        let (mut link, _, token) = waiting();
        link.animation_wait_started(token, playing(5.3));

        link.animation_event(WAITER, " TransitionComplete ".to_owned());

        assert_eq!(run(&mut link), [message("True")]);
    }

    #[test]
    fn a_second_wait_on_the_reference_ends_the_first_with_false() {
        let (mut link, _, first) = waiting();
        link.animation_wait_started(first, playing(5.3));
        link.activate(WAITER, Some(&player_form().identity));
        let second = token_of(run(&mut link));
        link.animation_wait_started(second, playing(5.3));

        link.animation_event(WAITER, "TransitionComplete".to_owned());

        assert_eq!(run(&mut link), [message("False"), message("True")]);
    }

    #[test]
    fn a_wait_whose_start_comes_after_its_reference_unloaded_resumes_nothing_twice() {
        let (mut link, cell, token) = waiting();
        link.apply_cell_events(vec![ScriptCellEvent::Unloaded(cell)]);
        assert_eq!(run(&mut link), [message("False")]);

        link.animation_wait_started(token, playing(5.3));
        link.animation_event(WAITER, "TransitionComplete".to_owned());

        assert_eq!(run(&mut link), []);
    }
}

const SEAT: &str = "0A0001:Test.esm";
const OTHER_SEAT: &str = "0A0002:Test.esm";

/// Reports the player's `GetSitState` as a HUD line, then "in use" when this reference is the
/// furniture someone is in.
fn sit_reporter() -> ObjectBuilder {
    script("SitReporter").parent("ObjectReference").function(
        func("OnInit")
            .local("::player", "Actor")
            .local("::state", "Int")
            .local("::text", "String")
            .local("::used", "Bool")
            .global_call("Game", "GetPlayer", "::player", vec![])
            .method("GetSitState", id("::player"), "::state", vec![])
            .op(Opcode::Cast, [id("::text"), id("::state")])
            .global_call("Debug", "Notification", "::nonevar", vec![id("::text")])
            .method(
                "IsFurnitureInUse",
                id("self"),
                "::used",
                vec![boolean(false)],
            )
            .op(Opcode::JmpF, [id("::used"), int(2)])
            .global_call("Debug", "Notification", "::nonevar", vec![string("in use")]),
    )
}

fn furniture(reference: &str, phase: FurniturePhase) -> PlayerFurniture {
    PlayerFurniture {
        reference: reference.to_owned(),
        phase,
    }
}

fn reported_with_player_in(furniture: Option<PlayerFurniture>) -> Vec<EngineAction> {
    let mut link = link_with(base_types().add(sit_reporter()));
    link.set_player_furniture(furniture);
    load(&mut link, &cell(&[SEAT], &[(SEAT, "SitReporter")]));
    run(&mut link)
}

#[test]
fn a_script_sees_the_sit_state_and_the_use_of_the_furniture_the_player_is_in() {
    assert_eq!(reported_with_player_in(None), [message("0")]);
    for (phase, state) in [
        (FurniturePhase::Entering, "0"),
        (FurniturePhase::Seated, "2"),
        (FurniturePhase::Leaving, "4"),
    ] {
        assert_eq!(
            reported_with_player_in(Some(furniture(SEAT, phase))),
            [message(state), message("in use")],
            "{phase:?}"
        );
    }
}

#[test]
fn furniture_the_player_is_not_in_is_not_in_use() {
    assert_eq!(
        reported_with_player_in(Some(furniture(OTHER_SEAT, FurniturePhase::Seated))),
        [message("2")]
    );
}

#[test]
fn the_world_answers_the_sit_state_of_the_furniture_the_sim_last_reported() {
    let mut link = link_with(base_types());
    let player = player_form().identity;

    link.set_player_furniture(Some(furniture(SEAT, FurniturePhase::Seated)));
    assert_eq!(link.world.sit_state(&player), SitState::SittingDown);
    assert!(link.world.is_furniture_in_use(&identity(SEAT)));

    link.set_player_furniture(None);
    assert_eq!(link.world.sit_state(&player), SitState::NotSitting);
    assert!(!link.world.is_furniture_in_use(&identity(SEAT)));
}

#[test]
fn another_actor_is_not_sitting_whatever_the_player_does() {
    let mut link = link_with(base_types());
    link.set_player_furniture(Some(furniture(SEAT, FurniturePhase::Seated)));

    assert_eq!(
        link.world.sit_state(&identity("0B0001:Test.esm")),
        SitState::NotSitting
    );
}

#[test]
fn the_frame_replaces_the_furniture_the_scripts_know_with_the_one_the_sim_reports() {
    let mut link = link_with(base_types());
    link.set_player_furniture(Some(furniture(SEAT, FurniturePhase::Seated)));

    link.link
        .follow_frame(&mut link.sim, Vec::new(), Vec::new());

    assert_eq!(
        link.world.sit_state(&player_form().identity),
        SitState::NotSitting
    );
    assert!(!link.world.is_furniture_in_use(&identity(SEAT)));
}

#[test]
fn the_sit_state_of_an_actor_is_reported_on_the_first_ask_only() {
    let link = link_with(base_types());

    assert!(link.world.first_sit_state_ask("0B0001:Test.esm"));
    assert!(!link.world.first_sit_state_ask("0B0001:Test.esm"));
    assert!(link.world.first_sit_state_ask("0B0002:Test.esm"));
    assert!(!link.world.first_sit_state_ask("0B0002:Test.esm"));
}

mod lever_chain {
    //! The alias forward of the spouse pod: its script blocks the pod's own activation and, on
    //! `OnActivate`, activates the lever linked to it for the same activator.

    use super::*;
    use crate::anim::Cycle;
    use crate::rendering::animated_objects::tests::rig;
    use crate::rendering::animated_objects::{AnimatedObjectEvent, AnimatedObjects, Settled};
    use crate::sim::refr_entity_id;

    const POD: &str = "04A012:Fallout4.esm";
    const SPOUSE_LEVER: &str = "0A179F:Fallout4.esm";

    /// `MQ102SpousePodScript`: blocks the pod, and forwards its activation to the linked lever.
    fn pod_forward() -> ObjectBuilder {
        script("PodForward")
            .parent("ObjectReference")
            .function(func("OnInit").method(
                "BlockActivation",
                id("self"),
                "::nonevar",
                vec![boolean(true), boolean(false)],
            ))
            .function(
                func("OnActivate")
                    .param("akActionRef", "ObjectReference")
                    .local("::lever", "ObjectReference")
                    .method("GetLinkedRef", id("self"), "::lever", vec![none()])
                    .method(
                        "Activate",
                        id("::lever"),
                        "::nonevar",
                        vec![id("akActionRef"), boolean(false)],
                    ),
            )
    }

    fn chain() -> Linked {
        let cell = Arc::new(CellScripts {
            placements: vec![placement(POD, true), placement(SPOUSE_LEVER, true)],
            scripts: HashMap::from([
                (POD.to_owned(), vec![attached("PodForward")]),
                (SPOUSE_LEVER.to_owned(), vec![attached("DoorReporter")]),
            ]),
            linked: HashMap::from([(POD.to_owned(), link(SPOUSE_LEVER))]),
            ..CellScripts::default()
        });
        let mut link = link_with(base_types().add(pod_forward()).add(door_reporter()));
        load(&mut link, &cell);
        run(&mut link);
        link
    }

    /// What the frame does for the actions the link asks of the engine: the activation of an
    /// animated object, then the objects' settled events handed back to the scripts.
    fn engine_frame(
        link: &mut Linked,
        objects: &mut AnimatedObjects,
        actions: Vec<EngineAction>,
    ) -> Vec<Settled> {
        for action in actions {
            if let EngineAction::DefaultActivation { key, activator } = action {
                objects
                    .toggle(refr_entity_id(&key), activator)
                    .expect("the lever opens");
            }
        }
        for _ in 0..15 {
            objects.tick(0.1);
        }
        let settled = objects.take_settled();
        for done in &settled {
            link.door_settled(&done.key, done.state, done.cause.clone());
        }
        settled
    }

    #[test]
    fn a_script_activating_the_lever_opens_it_for_the_player_while_the_pod_stays_blocked() {
        let mut link = chain();
        let mut objects = AnimatedObjects::default();
        objects.apply_events(vec![AnimatedObjectEvent::Added(
            crate::rendering::animated_objects::AnimatedRefr {
                entity: refr_entity_id(SPOUSE_LEVER),
                model_path: "lever.glb".to_owned(),
                form_key: SPOUSE_LEVER.to_owned(),
                world: glam::Mat4::IDENTITY,
                rig: rig(&[("Open", Cycle::Clamp)]),
                activatable: true,
                kind: crate::rendering::animated_objects::ActivatorKind::Other,
                graph_project: None,
            },
        )]);
        let player = player_form().identity;

        let outcome = link.activate(POD, Some(&player));
        let actions = run(&mut link);

        assert_eq!(
            outcome,
            Activation::Blocked,
            "the pod does nothing of its own"
        );
        assert_eq!(
            actions,
            [EngineAction::DefaultActivation {
                key: SPOUSE_LEVER.to_owned(),
                activator: Some(player.key.clone()),
            }],
            "the script activates the lever, for the player"
        );
        let settled = engine_frame(&mut link, &mut objects, actions);
        assert_eq!(settled.len(), 1);
        assert_eq!(settled[0].cause.as_deref(), Some(player.key.as_str()));
        assert_eq!(
            run(&mut link),
            [message("opened by the player")],
            "the lever's scripts hear OnOpen with the player as the activator"
        );
    }
}

mod sound_wait {
    //! `Sound.PlayAndWait`: the script resumes with true once the sound has played for its length
    //! and with false when it was cut short or could not start; `Sound.Play` does not wait.

    use super::*;

    use super::animation_wait::log_while;
    use crate::rendering::script_link::SoundSeam;
    use crate::rendering::script_link::sound_fixture::{self, SOUND};

    const WAITER: &str = "W";
    const STOPPER: &str = "S";

    /// Its activation stops the first instance the user starts.
    fn sound_stopper() -> ObjectBuilder {
        script("SoundStopper").parent("ObjectReference").function(
            func("OnActivate")
                .param("akActionRef", "ObjectReference")
                .global_call("Sound", "StopInstance", "::nonevar", vec![int(1)]),
        )
    }

    fn frames(link: &mut Linked, dt: f32, count: usize) -> Vec<EngineAction> {
        (0..count)
            .flat_map(|_| link.tick_with_budget(dt, &mut InstructionBudget::new(100_000)))
            .collect()
    }

    fn sound_user(call: &str) -> ObjectBuilder {
        let body = func("OnActivate")
            .param("akActionRef", "ObjectReference")
            .local("result", "String");
        let body = if call == "PlayAndWait" {
            body.local("done", "Bool")
                .method(
                    "PlayAndWait",
                    id("::TheSound_var"),
                    "done",
                    vec![id("self")],
                )
                .op(Opcode::Cast, [id("result"), id("done")])
        } else {
            body.local("playing", "Int")
                .method("Play", id("::TheSound_var"), "playing", vec![id("self")])
                .op(Opcode::Cast, [id("result"), id("playing")])
        };
        script("SoundUser")
            .parent("ObjectReference")
            .variable("::TheSound_var", "Sound", none())
            .auto_property("TheSound", "Sound", "::TheSound_var")
            .function(body.global_call("Debug", "Notification", "::nonevar", vec![id("result")]))
    }

    /// What the host does with the sound of the user.
    #[derive(Clone, Copy)]
    enum Host {
        PlaysForASecond,
        PlaysFor(f32),
        Loops,
        Refuses,
    }

    /// The user has loaded and is about to be activated.
    fn user(call: &str, host: Host) -> Linked {
        let mut link = link_with(base_types().add(sound_user(call)).add(sound_stopper()));
        match host {
            Host::PlaysForASecond => {}
            Host::PlaysFor(seconds) => {
                link.sounds.lengths.insert(SOUND.to_owned(), Some(seconds));
            }
            Host::Loops => {
                link.sounds.lengths.insert(SOUND.to_owned(), None);
            }
            Host::Refuses => {
                link.sounds.refused.insert(SOUND.to_owned());
            }
        }
        let cell = Arc::new(CellScripts {
            placements: vec![placement(WAITER, true), placement(STOPPER, true)],
            scripts: HashMap::from([
                (
                    WAITER.to_owned(),
                    vec![AttachedScript {
                        name: "SoundUser".to_owned(),
                        properties: vec![object_property("TheSound", SOUND, None)],
                    }],
                ),
                (
                    STOPPER.to_owned(),
                    vec![AttachedScript {
                        name: "SoundStopper".to_owned(),
                        properties: vec![],
                    }],
                ),
            ]),
            ..CellScripts::default()
        });
        load(&mut link, &cell);
        run(&mut link);
        link
    }

    fn activate(link: &mut Linked) -> Vec<EngineAction> {
        link.activate(WAITER, Some(&player_form().identity));
        run(link)
    }

    #[test]
    fn play_starts_the_sound_at_the_reference_and_answers_its_id_without_waiting() {
        let mut link = user("Play", Host::PlaysForASecond);

        let actions = activate(&mut link);

        assert_eq!(actions, [message("1")]);
        assert_eq!(
            link.sounds.played,
            [(
                "SoundUser".to_owned(),
                SOUND.to_owned(),
                Some(WAITER.to_owned()),
                1
            )]
        );
    }

    #[test]
    fn play_answers_zero_when_the_sound_cannot_start() {
        let mut link = user("Play", Host::Refuses);

        assert_eq!(activate(&mut link), [message("0")]);
    }

    #[test]
    fn the_script_resumes_with_true_when_the_length_of_the_sound_has_passed() {
        let mut link = user("PlayAndWait", Host::PlaysFor(2.0));
        assert_eq!(activate(&mut link), []);

        assert_eq!(frames(&mut link, 0.0625, 31), []);
        assert_eq!(frames(&mut link, 0.0625, 1), [message("True")]);
        assert_eq!(frames(&mut link, 1.0, 5), [], "it resumes once");
    }

    #[test]
    fn the_script_resumes_with_false_at_once_when_the_sound_cannot_start() {
        let mut link = user("PlayAndWait", Host::Refuses);

        assert_eq!(activate(&mut link), [message("False")]);
    }

    #[test]
    fn completing_a_sound_wait_no_script_stack_waits_on_is_a_warning() {
        let mut link = user("PlayAndWait", Host::Loops);
        link.apply(vec![ScriptEffect::SoundWait {
            token: crate::papyrus::LatentToken(999),
            id: 1,
            seconds: None,
        }]);
        link.sounds_cut();

        let (_, log) = log_while(|| run(&mut link));

        assert_eq!(
            log.lines_at(tracing::Level::WARN),
            ["no script waits on the latent token LatentToken(999)"]
        );
        assert_eq!(log.lines_at(tracing::Level::ERROR), Vec::<String>::new());
    }

    #[test]
    fn a_looping_sound_holds_the_script_until_the_sounds_are_cut() {
        let mut link = user("PlayAndWait", Host::Loops);
        activate(&mut link);

        assert_eq!(frames(&mut link, 1.0, 600), []);

        link.sounds_cut();
        assert_eq!(run(&mut link), [message("False")]);
    }

    #[test]
    fn another_script_stopping_the_instance_ends_the_wait_with_false() {
        let mut link = user("PlayAndWait", Host::Loops);
        activate(&mut link);
        assert_eq!(frames(&mut link, 1.0, 5), []);

        link.activate(STOPPER, Some(&player_form().identity));

        assert_eq!(run(&mut link), []);
        assert_eq!(run(&mut link), [message("False")]);
        assert_eq!(link.sounds.stopped, [1]);
    }

    #[test]
    fn cutting_the_sounds_ends_the_wait_for_a_sound_that_would_have_ended_with_false() {
        let mut link = user("PlayAndWait", Host::PlaysFor(30.0));
        activate(&mut link);
        assert_eq!(frames(&mut link, 1.0, 5), []);

        link.sounds_cut();

        assert_eq!(run(&mut link), [message("False")]);
    }

    /// A frame of `dt` game seconds with the sounds going to `sounds`.
    fn tick_with(
        link: &mut Linked,
        sounds: &mut dyn crate::papyrus::SoundHost,
        dt: f32,
    ) -> Vec<EngineAction> {
        link.link.tick_with_budget(
            link.vm.as_mut(),
            dt,
            &mut InstructionBudget::new(100_000),
            None,
            &mut link.sim,
            sounds,
        )
    }

    #[test]
    fn a_stop_of_a_sound_timed_without_an_audio_device_ends_the_wait_with_false() {
        let mut link = user("PlayAndWait", Host::Loops);
        let (_root, mut timing) = sound_fixture::timing(true);
        let lookup = |_: &str| None;
        let mut seam = SoundSeam::<kira::backend::mock::MockBackend>::new(
            None,
            Some(&mut timing),
            &lookup,
            "player",
            glam::Vec3::ZERO,
        );
        link.activate(WAITER, Some(&player_form().identity));
        assert_eq!(tick_with(&mut link, &mut seam, 0.0), []);
        assert_eq!(tick_with(&mut link, &mut seam, 1.0), []);

        link.activate(STOPPER, Some(&player_form().identity));

        assert_eq!(tick_with(&mut link, &mut seam, 0.0), []);
        assert_eq!(tick_with(&mut link, &mut seam, 0.0), [message("False")]);
    }

    #[test]
    fn a_sound_timed_without_an_audio_device_ends_the_wait_with_true_after_its_length() {
        let mut link = user("PlayAndWait", Host::PlaysForASecond);
        let (_root, mut timing) = sound_fixture::timing(false);
        let lookup = |_: &str| None;
        let mut seam = SoundSeam::<kira::backend::mock::MockBackend>::new(
            None,
            Some(&mut timing),
            &lookup,
            "player",
            glam::Vec3::ZERO,
        );
        link.activate(WAITER, Some(&player_form().identity));

        assert_eq!(tick_with(&mut link, &mut seam, 0.0), []);
        assert_eq!(tick_with(&mut link, &mut seam, 0.25), []);
        assert_eq!(tick_with(&mut link, &mut seam, 0.25), [message("True")]);
    }

    #[test]
    fn a_wait_whose_script_was_detached_while_it_waits_goes_with_its_stack() {
        let mut link = user("PlayAndWait", Host::Loops);
        activate(&mut link);
        link.vm
            .as_mut()
            .unwrap()
            .detach(&crate::rendering::script_link::identity(WAITER));

        let (resumed, log) = log_while(|| {
            let first = run(&mut link);
            link.sounds_cut();
            (first, run(&mut link))
        });

        assert_eq!(resumed, (vec![], vec![]));
        assert_eq!(
            log.lines_at(tracing::Level::WARN),
            Vec::<String>::new(),
            "nothing completes the gone stack"
        );
    }
}

mod startup_hold;
