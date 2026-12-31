//! The seam between the engine and the Papyrus virtual machine: scripted references stream in
//! and out, the player activates them, and the effects scripts make come back as engine actions.
//!
//! The machine is `Rc`-based and never leaves the thread that runs the frame: `State` holds the
//! [`ScriptLink`], which is `Send` and moves with `State` from the startup thread, and the platform
//! app builds the [`ScriptVm`] on its own thread from the link's [`ScriptSetup`] and lends it to
//! every update. Everything the engine tells the scripts between two updates waits in the link's
//! queue; the update feeds the queue into the machine within the frame's script budget.
//!
//! Script state lives for the session. A reference's scripts are attached the first time its
//! cell is drawn and stay attached when the cell leaves: leaving posts `OnUnload` and
//! `OnCellDetach`, coming back posts `OnCellAttach` and `OnLoad` again without a second `OnInit`.
//! A persistent reference's scripts are attached at session start instead, before its cell is
//! ever drawn (as the original does, seen in its console); their attaches wait in a start-up
//! queue that is served only while no other work waits, and anything that addresses such a
//! reference first moves its attach ahead of that work.
//!
//! The player crossing a trigger volume of a drawn scripted reference posts `OnTriggerEnter` or
//! `OnTriggerLeave` with the player as the action reference; only the player can set off a
//! trigger today (see [`crate::rendering::trigger_volumes`]).

mod activation_order;
mod animation_play;
mod animation_waits;
mod budget;
mod furniture_exit;
mod host;
mod new_game_gate;
mod panel;
mod placed_positions;
mod quest_events;
mod quest_scripts;
mod quests;
mod scenes;
mod script_doors;
mod script_move;
mod sound_waits;
mod sounds;
mod stage_calls;
mod state_hooks;
mod variables;

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::assets::db::scripts::ScriptFragment;
use crate::assets::script_files::{QUEST_SCRIPTS, REFERENCE_SCRIPTS, SCRIPT_REACH};
use crate::papyrus::{
    Budget, ControlSet, HostForm, HostIdentity, LOG_TARGET, LatentToken, Origin, ScreenFadeRequest,
    ScriptEffect, ScriptSource, ScriptVm, SoundHost, TimeBudget, Value, VmStats,
};
use crate::random::RandomSource;
use crate::rendering::animated_objects::{AnimationLost, DoorState, MarkerReached};
use crate::rendering::trigger_volumes::{PlayerCapsule, TriggerOccupancy};
use crate::rendering::world_streamer::{
    CellScripts, EnableIndex, EnableOverlay, PersistentScripts, QuestScriptsRead, ScriptCellEvent,
};
use crate::sim::{AliasKind, PlayerFurniture, QuestKey, ScriptObject, SimWorld};

pub(super) use animation_play::advance_animated_objects;
use budget::RunAllowance;
pub(crate) use budget::update_budget;

const ON_ACTIVATE: &str = "OnActivate";
const ON_OPEN: &str = "OnOpen";
const ON_CLOSE: &str = "OnClose";
use animation_waits::AnimationWaits;
pub(crate) use animation_waits::WaitStart;
use host::ScriptWorld;
use new_game_gate::Gate;
pub(super) use panel::scripts_section;
pub(in crate::rendering) use placed_positions::PlacedPositions;
use quest_events::{Holder, MIN_TRANSLATED_PER_FRAME, QuestEvents, StageFragments};
use quest_scripts::QuestAttachPass;
pub(crate) use quest_scripts::QuestScripts;
use quests::{QuestSeam, resolve_properties};
use sound_waits::SoundWaits;
pub(in crate::rendering) use sounds::{SoundSeam, SoundTiming};
use stage_calls::{StageCall, StageCalls};

/// The engine's quest wiring, the installed quest world and the enable state scripts keep, for
/// tests outside the machine.
#[cfg(test)]
pub(crate) mod test_access {
    pub(crate) use super::host::ScriptWorld;
    pub(crate) use super::quests::{QuestSeam, resolve_properties};
    pub(crate) use super::tests::installed_new_game_world;
}
pub(super) use state_hooks::PickupGate;
pub(crate) use variables::VmVariables;

/// What the engine does for an activation the scripts were told about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Activation {
    /// Destroyed or disabled: nothing happens and no script hears of it.
    Inert,
    /// The engine runs its default activation of the reference.
    Default,
    /// A script blocked activation: the engine does nothing of its own.
    Blocked,
}

/// What the engine does because of a script effect.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum EngineAction {
    /// A HUD line.
    Message(String),
    PlayAnimation {
        reference: String,
        clip: String,
    },
    /// Like `PlayAnimation`, for a script that waits for the clip's marker `event`; the engine says
    /// how the clip started with [`ScriptLink::animation_wait_started`].
    PlayAnimationAndWait {
        reference: String,
        clip: String,
        event: String,
        token: LatentToken,
    },
    /// Take the reference's rows out of the world.
    Hide(String),
    /// Draw the reference again.
    Show(String),
    /// Run the engine's default activation of the reference for `activator`, if any.
    DefaultActivation {
        key: String,
        activator: Option<String>,
    },
    /// The player controls scripts have switched off now.
    SetDisabledControls(ControlSet),
    /// The screen fades as the script asked.
    FadeScreen(ScreenFadeRequest),
    /// The sky weather named by its form key becomes the weather now; `hold` is set when the script
    /// wants it kept until released.
    ForceWeather {
        weather: String,
        hold: bool,
    },
    SetOpen {
        reference: String,
        open: bool,
    },
    MoveReference(script_move::MoveReference),
}

/// What the machine is built from: `Send`, so it can travel with `State` and be turned into a
/// machine on the thread that runs the frame.
pub(crate) struct ScriptSetup {
    source: Box<dyn ScriptSource + Send>,
    random: Box<dyn RandomSource + Send>,
}

impl ScriptSetup {
    pub(crate) fn start(self) -> ScriptVm {
        let mut vm = ScriptVm::with_boxed_source(self.source, self.random);
        for name in REFERENCE_SCRIPTS.into_iter().chain(QUEST_SCRIPTS) {
            if let Err(error) = vm.preload(name) {
                tracing::warn!(target: LOG_TARGET, "the script {name} cannot be preloaded: {error}");
            }
        }
        vm
    }
}

/// An event or call argument the machine turns into a value when the work reaches it. The
/// machine does not cast event arguments to the handler's parameter types, so each variant is
/// already the type the handler declares.
#[derive(Debug, Clone, PartialEq)]
enum EventArg {
    /// The reference with this key, typed as the scripts know it.
    Form(String),
    /// A form of a type the sender knows better than the scripts' own record of it: a quest, an
    /// alias, a location, a keyword, or a reference whose type the quest system gave.
    Typed {
        key: String,
        native_type: String,
    },
    Int(i32),
    /// The numeric and text kinds no bound handler takes yet; built as the type the handler
    /// declares, as the others are.
    #[allow(dead_code)]
    Float(f32),
    #[allow(dead_code)]
    Bool(bool),
    #[allow(dead_code)]
    String(String),
    None,
}

impl EventArg {
    fn typed(key: impl Into<String>, native_type: impl Into<String>) -> Self {
        Self::Typed {
            key: key.into(),
            native_type: native_type.into(),
        }
    }
}

/// The persistent references taken at session start, handed to the start-up queue a slice of
/// placements at a time.
struct HandOver {
    cell: Arc<CellScripts>,
    /// The placements handed over so far.
    next: usize,
    /// The keys of the scripted placements not handed over yet.
    unhanded: HashSet<String>,
    /// The attaches queued so far.
    queued: usize,
}

impl HandOver {
    /// Placements handed over per frame: about 0.2 ms of bookkeeping.
    const SLICE: usize = 256;

    fn new(cell: Arc<CellScripts>) -> Self {
        let unhanded = cell
            .placements
            .iter()
            .filter(|placement| cell.scripts.contains_key(&placement.key))
            .map(|placement| placement.key.clone())
            .collect();
        Self {
            cell,
            next: 0,
            unhanded,
            queued: 0,
        }
    }

    fn remaining(&self) -> usize {
        self.cell.placements.len() - self.next
    }

    /// The range of the next slice; it counts as handed over.
    fn next_slice(&mut self) -> std::ops::Range<usize> {
        let start = self.next;
        self.next = (start + Self::SLICE).min(self.cell.placements.len());
        for placement in &self.cell.placements[start..self.next] {
            self.unhanded.remove(&placement.key);
        }
        start..self.next
    }

    fn tally(&mut self, unattached: &[String]) {
        self.queued += unattached.len();
    }
}

/// Which queue a piece of work waits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lane {
    /// What the engine asked for: cells, events, activations.
    Foreground,
    /// The persistent references' attaches at session start.
    Startup,
}

/// Who hears a posted event besides the scripts of the form it names.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Route {
    /// The scripts of the form only.
    Direct,
    /// The scripts of the form, then those of the aliases that held it when the event was posted
    /// or hold it when the event is served.
    Held(Vec<Holder>),
    /// The scripts of those aliases only; the form has none attached.
    HeldOnly(Vec<Holder>),
}

/// Who caused a piece of work for the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cause {
    /// A script stack, by script means: until the scripts are released the stacks it starts
    /// belong to the game start and keep the clock.
    Script,
    /// The engine, served as it comes.
    Engine,
    /// The world as the engine raises it: held until the scripts are released.
    World,
}

impl Cause {
    fn origin(self) -> Origin {
        match self {
            Self::Script => Origin::GameStart,
            Self::Engine | Self::World => Origin::Engine,
        }
    }
}

/// Work for the machine, in the order the engine asked for it.
enum Work {
    /// Attach the scripts the cell names for `key`; their `OnInit` runs next. Before it is
    /// `prepared`, the scripts it needs that the read-ahead knows are linked in steps of their own.
    Attach {
        cell: Arc<CellScripts>,
        key: String,
        prepared: bool,
    },
    /// Load and link one script (its parents were linked in earlier steps).
    Preload(String),
    Post {
        event: &'static str,
        key: String,
        args: Vec<EventArg>,
        route: Route,
        cause: Cause,
    },
    /// Sends the animation event `name` of the reference `key` to the scripts registered for it.
    AnimationEvent { key: String, name: String },
    /// Runs `function` of the instance of `script` on the form `form` on a stack of its own.
    Call {
        form: String,
        script: String,
        function: String,
        args: Vec<EventArg>,
        cause: Cause,
        /// The stage set this is a fragment of.
        stage_of: Option<StageCall>,
    },
    /// Removes the scripts of a quest and its aliases and attaches them again, once none of them
    /// runs or waits: the shutdown work of the quest's stop comes before it.
    Reset {
        quest: QuestKey,
        objects: Vec<ScriptObject>,
    },
    /// The engine answered the latent wait `token` with `value` before the scripts were released.
    LatentDone {
        token: LatentToken,
        value: bool,
        wait: LatentWait,
    },
}

/// The kind of wait a latent completion ends: a failed completion of an animation wait is an
/// error, one of a sound wait a warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LatentWait {
    /// `PlayAnimationAndWait`.
    Animation,
    /// `PlayAndWait`.
    Sound,
}

/// The seconds of game time a reset waits for the scripts of its quest to finish before it
/// removes them anyway. ASSUMED: the engine's own bound is not known. A shutdown handler that
/// waits a few seconds still finishes; a script that waits for ever (a polling loop, a long
/// `Utility.Wait`) must not keep the quest from restarting.
const RESET_PATIENCE: f32 = 5.0;

/// A reset waiting for the scripts of its quest to finish, and the work queued behind it that
/// addresses those scripts: it must reach the instances attached after the reset.
struct PendingReset {
    objects: Vec<ScriptObject>,
    held: Vec<Work>,
    /// The seconds of game time the reset has waited so far.
    waited: f32,
}

impl PendingReset {
    fn addresses(&self, work: &Work) -> bool {
        let target = match work {
            Work::Post { key, .. } => key,
            Work::Call { form, .. } => form,
            _ => return false,
        };
        self.objects
            .iter()
            .any(|object| object.host_key() == *target)
    }
}

pub(crate) struct ScriptLink {
    /// `false` when the install has no script data: scripts stay off.
    enabled: bool,
    gate: Gate,
    /// Game seconds ticked while the scripts were not released (see `watch_the_hold`).
    unreleased_for: f32,
    /// Game seconds ticked since the new game began while the scripts were not released.
    begun_for: f32,
    /// Taken by the platform app, which builds the machine from it.
    setup: Option<ScriptSetup>,
    world: ScriptWorld,
    /// The trigger volumes of the drawn cells and which of them the player is in.
    triggers: TriggerOccupancy,
    /// Foreground work, always served first.
    queue: VecDeque<Work>,
    /// What the world raised before the scripts were released, in the order it was raised; it
    /// joins the back of `queue` at the release.
    held: VecDeque<Work>,
    /// The attaches of the persistent references at session start (and the preloads they
    /// need), served only while `queue` is empty, so a drawn cell never waits behind them.
    startup: VecDeque<Work>,
    /// The persistent references whose attach still waits in `startup`, with their script
    /// data: work that addresses one moves its attach into `queue` first (see `promote`).
    pending_startup: HashMap<String, Arc<CellScripts>>,
    /// The persistent references' script data until its background read is done and taken.
    persistent: Option<PersistentScripts>,
    /// The taken persistent references still to hand over to the start-up queue, a slice of
    /// placements per frame.
    handing_over: Option<HandOver>,
    /// The attach of the scripts of every quest and alias the quest system lists.
    quest_pass: QuestAttachPass,
    /// Whether the quests' scripts are read ahead; the pass starts when they are. `None`: no
    /// read-ahead runs, the pass starts at once.
    quest_scripts_read: Option<QuestScriptsRead>,
    /// The quest system's events as work, and the aliases that hold references.
    quest_events: QuestEvents,
    /// The fragment calls of stage sets and their stacks, until they end.
    stage_calls: StageCalls,
    /// The resets that wait for their quests' scripts to finish.
    resets: Vec<PendingReset>,
    /// The scripts waiting in `PlayAnimationAndWait`.
    animation_waits: AnimationWaits,
    scenes: scenes::SceneLink,
    /// The scripts waiting in `Sound.PlayAndWait`.
    sound_waits: SoundWaits,
    /// Frames served since the start-up queue was filled, while it holds work.
    startup_frames: Option<u32>,
    budget: Duration,
    /// The machine's statistics as of the last update, for the developer menu, refreshed only
    /// after someone read them.
    stats: Option<VmStats>,
    stats_read: Cell<bool>,
}

impl ScriptLink {
    pub(crate) fn new(
        source: impl ScriptSource + Send + 'static,
        random: Box<dyn RandomSource + Send>,
        enables: (EnableOverlay, EnableIndex),
        budget: Duration,
    ) -> Self {
        Self {
            enabled: true,
            gate: Gate::NotBegun,
            unreleased_for: 0.0,
            begun_for: 0.0,
            setup: Some(ScriptSetup {
                source: Box::new(source),
                random,
            }),
            world: ScriptWorld::new(enables.0, enables.1),
            triggers: TriggerOccupancy::default(),
            queue: VecDeque::new(),
            held: VecDeque::new(),
            startup: VecDeque::new(),
            pending_startup: HashMap::new(),
            persistent: None,
            handing_over: None,
            quest_pass: QuestAttachPass::new(QuestScripts::default()),
            quest_scripts_read: None,
            quest_events: QuestEvents::default(),
            stage_calls: StageCalls::default(),
            resets: Vec::new(),
            animation_waits: AnimationWaits::default(),
            scenes: scenes::SceneLink::default(),
            sound_waits: SoundWaits::default(),
            startup_frames: None,
            budget,
            stats: None,
            stats_read: Cell::new(true),
        }
    }

    /// Scripts off: references keep their default activation and nothing is attached.
    pub(crate) fn off(overlay: EnableOverlay) -> Self {
        Self {
            enabled: false,
            gate: Gate::Released,
            unreleased_for: 0.0,
            begun_for: 0.0,
            setup: None,
            world: ScriptWorld::new(overlay, EnableIndex::default()),
            triggers: TriggerOccupancy::default(),
            queue: VecDeque::new(),
            held: VecDeque::new(),
            startup: VecDeque::new(),
            pending_startup: HashMap::new(),
            persistent: None,
            handing_over: None,
            quest_pass: QuestAttachPass::new(QuestScripts::default()),
            quest_scripts_read: None,
            quest_events: QuestEvents::default(),
            stage_calls: StageCalls::default(),
            resets: Vec::new(),
            animation_waits: AnimationWaits::default(),
            scenes: scenes::SceneLink::default(),
            sound_waits: SoundWaits::default(),
            startup_frames: None,
            budget: Duration::ZERO,
            stats: None,
            stats_read: Cell::new(false),
        }
    }

    /// Attaches the scripts of every persistent reference this data names at session start,
    /// once its background read is done (see [`PersistentScripts`]).
    pub(crate) fn with_persistent_scripts(mut self, persistent: PersistentScripts) -> Self {
        self.persistent = Some(persistent);
        self
    }

    /// Attaches these scripts to the quests and aliases the quest system lists, before anything
    /// that reads their variables runs (see [`Self::quests_ready`]).
    pub(crate) fn with_quest_scripts(mut self, scripts: QuestScripts) -> Self {
        self.quest_pass = QuestAttachPass::new(scripts);
        self
    }

    /// Starts the attach of the quests' and aliases' scripts only once `read` says the
    /// background read-ahead of them is done, so the pass reads no file on the frame thread.
    pub(crate) fn with_quest_scripts_read(mut self, read: QuestScriptsRead) -> Self {
        self.quest_scripts_read = Some(read);
        self
    }

    /// Runs these fragment rows when the quest system sets the stages they belong to.
    pub(crate) fn with_stage_fragments(mut self, rows: Vec<ScriptFragment>) -> Self {
        self.scenes = scenes::SceneLink::from_rows(&rows);
        self.quest_events = QuestEvents::new(StageFragments::from_rows(rows));
        self
    }

    /// Whether the quests and aliases have their scripts and those ran their `OnInit`, so the
    /// quest system may evaluate conditions that read script variables: always with scripts off, which attach nothing.
    pub(crate) fn quests_ready(&self) -> bool {
        !self.enabled || self.quest_pass.is_done()
    }

    /// What the machine is built from, once; `None` with scripts off.
    pub(crate) fn take_setup(&mut self) -> Option<ScriptSetup> {
        self.setup.take()
    }

    /// The machine's statistics as of the last update; `None` with scripts off or before the
    /// first update.
    pub(crate) fn stats(&self) -> Option<&VmStats> {
        self.stats_read.set(true);
        self.stats.as_ref()
    }

    pub(crate) fn budget(&self) -> Duration {
        self.budget
    }

    /// The overview the developer menu shows besides the machine's statistics.
    pub(crate) fn world_counts(&self) -> host::WorldCounts {
        self.world.counts()
    }

    /// Work waiting for the machine, foreground and start-up.
    #[cfg(test)]
    pub(crate) fn queued(&self) -> usize {
        let unhanded = self.handing_over.as_ref().map_or(0, HandOver::remaining);
        self.queue.len() + self.held.len() + self.startup.len() + unhanded
    }

    /// Follows cells in and out of the world. Returns the references a script disabled whose
    /// cell came back drawn with them anyway (loaded before the change), to be hidden now.
    pub(crate) fn apply_cell_events(&mut self, events: Vec<ScriptCellEvent>) -> Vec<String> {
        let mut stale = Vec::new();
        for event in events {
            match event {
                ScriptCellEvent::Loaded(cell) => stale.extend(self.cell_loaded(&cell)),
                ScriptCellEvent::Unloaded(cell) => {
                    let keys: Vec<String> = cell.placements.iter().map(|p| p.key.clone()).collect();
                    let left = self.triggers.remove(keys.iter().map(String::as_str));
                    self.left_with_cell(&left);
                    self.unload(&keys);
                }
                ScriptCellEvent::Cleared => {
                    let left = self.triggers.clear();
                    self.left_with_cell(&left);
                    let keys = self.world.loaded_keys();
                    self.unload(&keys);
                }
            }
        }
        stale
    }

    /// ASSUMED: `OnCellAttach` comes before `OnLoad`, both after `OnInit` on first attach, and
    /// only for references that are enabled (their 3D is in the world).
    fn cell_loaded(&mut self, cell: &Arc<CellScripts>) -> Vec<String> {
        let stale = self.world.cell_loaded(cell);
        if !self.enabled {
            return stale;
        }
        self.triggers.add(&cell.triggers);
        let scripted: Vec<&str> = cell
            .placements
            .iter()
            .map(|placement| placement.key.as_str())
            .filter(|key| cell.scripts.contains_key(*key))
            .collect();
        for key in &scripted {
            if self.world.state(key).is_some_and(|state| state.attached) {
                self.promote(key);
                continue;
            }
            self.world.mark_attached(key);
            self.forget_unhanded(key);
            self.queue.push_back(Work::Attach {
                cell: Arc::clone(cell),
                key: (*key).to_owned(),
                prepared: false,
            });
        }
        for key in scripted {
            if self.world.is_enabled(key) {
                self.post("OnCellAttach", key, Vec::new(), Cause::World);
                self.set_drawn(key, true, Cause::World);
                if let Some(state) = self.world.state_mut(key) {
                    state.cell_attached = true;
                }
            }
        }
        stale
    }

    /// ASSUMED: `OnUnload` comes before `OnCellDetach`, and `OnCellDetach` reaches the references
    /// that got `OnCellAttach`, also one disabled since.
    fn unload(&mut self, keys: &[String]) {
        for key in keys {
            self.animation_waits
                .release(key, "the reference left the world");
            self.set_drawn(key, false, Cause::World);
            if self
                .world
                .state(key)
                .is_some_and(|state| state.cell_attached)
            {
                self.post("OnCellDetach", key, Vec::new(), Cause::World);
            }
        }
        self.world.unload(keys);
    }

    /// ASSUMED: a trigger whose cell leaves the world with the player inside it tells its scripts
    /// `OnTriggerLeave`, before its `OnUnload`.
    fn left_with_cell(&mut self, left: &[String]) {
        for key in left {
            self.post_trigger("OnTriggerLeave", key);
        }
    }

    /// Tests the player, where the last simulation step left it, against the trigger volumes of
    /// the drawn cells, and posts `OnTriggerEnter` or `OnTriggerLeave` for every volume the
    /// player crossed into or out of since the last test. A disabled or destroyed reference has
    /// no volume.
    pub(crate) fn detect_triggers(&mut self, player: &PlayerCapsule) {
        if !self.enabled {
            return;
        }
        let world = &self.world;
        let crossings = self.triggers.detect(player, |key| !world.is_inert(key));
        for crossing in crossings {
            let event = if crossing.entered {
                "OnTriggerEnter"
            } else {
                "OnTriggerLeave"
            };
            self.post_trigger(event, &crossing.key);
        }
    }

    /// The furniture the player is in, where the sim has it now: what `GetSitState` and
    /// `IsFurnitureInUse` answer from until the next call.
    pub(crate) fn set_player_furniture(&mut self, furniture: Option<PlayerFurniture>) {
        self.world.set_player_furniture(furniture);
    }

    /// How many trigger volumes the drawn cells hold.
    #[cfg(test)]
    pub(crate) fn trigger_volume_count(&self) -> usize {
        self.triggers.volume_count()
    }

    fn post_trigger(&mut self, event: &'static str, key: &str) {
        self.post(
            event,
            key,
            vec![EventArg::Form(PLAYER_REF.to_owned())],
            Cause::World,
        );
    }

    /// The 3D of `key` enters or leaves the world: `OnLoad` or `OnUnload` when that changes
    /// whether it is there. Only a placed reference (see `RefState::placed`) can be drawn: the
    /// engine draws a reference enabled after its cell loaded without it only when the cell loads
    /// again, and a taken one not at all.
    fn set_drawn(&mut self, key: &str, drawn: bool, cause: Cause) {
        let Some(state) = self.world.state_mut(key) else {
            return;
        };
        if state.drawn == drawn || (drawn && !state.placed) {
            return;
        }
        state.drawn = drawn;
        let event = if drawn { "OnLoad" } else { "OnUnload" };
        self.post(event, key, Vec::new(), cause);
    }

    /// The engine has no 3D of `key` in its drawn cell (it was not built when the cell loaded):
    /// it is not placed, and a script that was told its 3D loaded hears it unload.
    pub(crate) fn engine_cannot_draw(&mut self, key: &str) {
        self.set_drawn(key, false, Cause::World);
        if let Some(state) = self.world.state_mut(key) {
            state.placed = false;
        }
    }

    /// Whether the reference's cell is drawn.
    pub(crate) fn is_resident(&self, key: &str) -> bool {
        self.world.state(key).is_some_and(|state| state.loaded)
    }

    /// Whether the crosshair treats the reference as something to activate on behalf of its
    /// scripts, whatever the engine's own default for it: a scripted reference the original lets
    /// the player activate. Scripts never change what a reference is: a scripted item is still
    /// taken and a scripted movable static still grabbed.
    /// A reference that only an alias script handles `OnActivate` for counts as well.
    pub(crate) fn is_scripted_target(&self, key: &str) -> bool {
        let own = self
            .world
            .state(key)
            .is_some_and(|state| state.attached && state.activated);
        self.enabled && (own || self.quest_events.is_activation_target(key)) && !self.is_inert(key)
    }

    /// The key of a reference of a drawn cell, by its entity.
    pub(crate) fn key_of(&self, entity: crate::sim::EntityId) -> Option<&str> {
        self.world.key_of(entity)
    }

    /// The form key of the base of a reference of a cell the scripts follow, when the data names
    /// one.
    pub(crate) fn base_of(&self, key: &str) -> Option<&str> {
        let base = self.world.state(key)?.base.as_ref()?;
        Some(&base.key)
    }

    /// `taker` took the item `key` into its inventory: its 3D leaves the world, and its scripts
    /// get `OnContainerChanged` with the taker as the new container and no old one.
    ///
    /// ASSUMED: a pick-up sends `OnActivate` (before the item moves), then `OnUnload` (its 3D
    /// leaves), then `OnContainerChanged`.
    pub(crate) fn taken(&mut self, key: &str, taker: &HostIdentity) {
        self.set_drawn(key, false, Cause::Engine);
        if let Some(state) = self.world.state_mut(key) {
            state.placed = false;
        }
        self.post(
            "OnContainerChanged",
            key,
            vec![EventArg::Form(taker.key.clone()), EventArg::None],
            Cause::Engine,
        );
    }

    /// Destroyed or disabled: never a target, activation does nothing.
    pub(crate) fn is_inert(&self, key: &str) -> bool {
        self.world.is_inert(key)
    }

    /// Whether the activation prompt of `key` shows: not when a script blocked activation and
    /// asked to hide the text, nor for a destroyed or disabled reference.
    pub(crate) fn shows_prompt(&self, key: &str) -> bool {
        self.world.blocked(key) != Some(true) && !self.is_inert(key)
    }

    /// The player or a script activates `key`: tells the reference's scripts (`OnActivate` with
    /// the activator) unless it is inert, and says what the engine does itself.
    pub(crate) fn activate(&mut self, key: &str, activator: Option<&HostIdentity>) -> Activation {
        self.activate_by(key, activator, Cause::Engine)
    }

    fn activate_by(
        &mut self,
        key: &str,
        activator: Option<&HostIdentity>,
        cause: Cause,
    ) -> Activation {
        if self.is_inert(key) {
            tracing::info!(target: LOG_TARGET, "activate {key}: destroyed or disabled, nothing happens");
            return Activation::Inert;
        }
        let argument = activator.map(|activator| EventArg::Form(activator.key.clone()));
        self.post(ON_ACTIVATE, key, argument.into_iter().collect(), cause);
        if self.world.blocked(key).is_some() {
            tracing::info!(target: LOG_TARGET, "activate {key}: blocked by its scripts, no default action");
            Activation::Blocked
        } else {
            Activation::Default
        }
    }

    /// The activated object `key` finished opening or closing: its scripts, and those of the
    /// aliases holding it, hear `OnOpen` or `OnClose` with the reference that activated it; a
    /// destroyed or disabled one hears nothing, as it hears no activation.
    pub(crate) fn door_settled(&mut self, key: &str, state: DoorState, cause: Option<String>) {
        if !self.enabled || self.is_inert(key) {
            return;
        }
        let event = match state {
            DoorState::Open => ON_OPEN,
            DoorState::Closed => ON_CLOSE,
            DoorState::Opening | DoorState::Closing => return,
        };
        let activator = cause.map_or(EventArg::None, EventArg::Form);
        self.post(event, key, vec![activator], Cause::World);
    }

    /// The clip of the reference `key` passed the marker `name`: the scripts registered for that
    /// animation event of the reference hear `OnAnimationEvent`, and no others; until the
    /// scripts are released they hear it after the release.
    pub(crate) fn animation_event(&mut self, key: &str, name: String) {
        if !self.enabled {
            return;
        }
        self.animation_waits.marker(key, &name);
        self.queue_for(Cause::World)
            .push_back(Work::AnimationEvent {
                key: key.to_owned(),
                name,
            });
    }

    /// What the frame's simulation and animated objects tell the scripts before they run: the
    /// furniture the player is in, what the animations of references can no longer raise and
    /// what they raised ([`Self::hear_object_animation`]), and the names the player's own animation raised
    /// since the last frame, which reach the scripts registered for them on the player through
    /// the same path as any other marker.
    pub(crate) fn follow_frame(
        &mut self,
        sim: &mut SimWorld,
        lost: Vec<AnimationLost>,
        markers: Vec<MarkerReached>,
    ) {
        self.set_player_furniture(sim.player_furniture());
        self.hear_object_animation(lost, markers);
        for name in sim.drain_player_raised_names() {
            self.animation_event(PLAYER_REF, name);
        }
    }

    /// The seconds the animated objects were handed in this frame's tick, which the waits on
    /// their clips count.
    pub(crate) fn follow_steps(&mut self, steps: &[(crate::sim::EntityId, f32)]) {
        self.animation_waits.follow_steps(steps);
    }

    /// Queues `event` for the scripts of an attached reference, behind its attach, and for the
    /// scripts of the aliases holding the reference. The aliases are read when the event is
    /// served (see `serve`), not now: an alias filled since the last frame is not known yet. What
    /// the world raises before the scripts are released waits in `held` instead.
    fn post(&mut self, event: &'static str, key: &str, args: Vec<EventArg>, cause: Cause) {
        self.hand_over_now(key);
        let attached = self.world.state(key).is_some_and(|state| state.attached);
        if attached {
            self.promote(key);
        }
        let holders = self.quest_events.holders_of(key).to_vec();
        self.queue_for(cause).push_back(Work::Post {
            event,
            key: key.to_owned(),
            args,
            route: if attached {
                Route::Held(holders)
            } else {
                Route::HeldOnly(holders)
            },
            cause,
        });
    }

    /// Where work of `cause` waits: what the world raises before the scripts are released is
    /// held, everything else is queued.
    fn queue_for(&mut self, cause: Cause) -> &mut VecDeque<Work> {
        if cause == Cause::World && !self.is_released() {
            &mut self.held
        } else {
            &mut self.queue
        }
    }

    /// Feeds the queued work into the machine and runs the scripts for `dt` seconds of game time,
    /// together within the frame's budget, and turns their effects into engine actions. The
    /// budget counts from `started`, the moment the frame began its script work, so following
    /// cells in and out (`apply_cell_events`) is charged too; that rule is our own. A frame whose
    /// budget is already spent when the quest attach pass or the machine first asks for a step
    /// gives the pass and the stacks' runs a budget of their own of the same length, counted from
    /// that step, so that work before them cannot keep the pass from attaching or any stack from
    /// starting. That holds only until the scripts are released: afterwards a spent frame runs
    /// nothing, as before the hold existed. Scenes, translating and feeding stay on the frame's
    /// budget. The scripts' quest, alias and global variable natives change
    /// `sim`'s quest system at once, and the sound natives start their sounds in `sounds`.
    pub(crate) fn tick(
        &mut self,
        vm: Option<&mut ScriptVm>,
        dt: f32,
        started: Instant,
        sim: &mut SimWorld,
        sounds: &mut dyn SoundHost,
    ) -> Vec<EngineAction> {
        let mut budget = TimeBudget::until(started + self.budget);
        self.tick_with_budget(vm, dt, &mut budget, self.run_slice(), sim, sounds)
    }

    /// The length of the budget the stacks' runs of a spent frame get: the frame's own length
    /// until the scripts are released, none afterwards.
    fn run_slice(&self) -> Option<Duration> {
        (!self.is_released()).then_some(self.budget)
    }

    /// Runs the ready stacks for `step` seconds on the budget the frame's allowance gives them.
    fn run_stacks(
        &self,
        vm: &mut ScriptVm,
        step: f32,
        allowance: &mut RunAllowance,
        budget: &mut dyn Budget,
        sim: &mut SimWorld,
        sounds: &mut dyn SoundHost,
    ) -> Vec<ScriptEffect> {
        vm.run_with_host(
            step,
            &mut allowance.over(budget),
            &self.world,
            &mut QuestSeam::new(sim),
            sounds,
        )
    }

    /// `own_run_budget` is the length of the budget the runs get when the frame's is spent before
    /// them; `None` leaves them on the frame's.
    pub(crate) fn tick_with_budget(
        &mut self,
        vm: Option<&mut ScriptVm>,
        dt: f32,
        budget: &mut dyn Budget,
        own_run_budget: Option<Duration>,
        sim: &mut SimWorld,
        sounds: &mut dyn SoundHost,
    ) -> Vec<EngineAction> {
        if !self.enabled {
            return Vec::new();
        }
        let Some(vm) = vm else {
            return Vec::new();
        };
        self.count_since_the_begin(dt);
        self.watch_the_hold(vm, dt);
        sim.set_quest_script_events(true);
        self.release_when_translated(sim);
        let scene_dt = if self.is_released() { dt } else { 0.0 };
        self.take_persistent();
        self.resume_animation_waits(vm, dt);
        self.advance_scenes(vm, scene_dt, budget, sim);
        self.resume_sound_waits(vm, dt);
        let mut run_allowance = RunAllowance::new(own_run_budget);
        if self
            .quest_scripts_read
            .as_ref()
            .is_none_or(|read| read.get().is_some())
        {
            self.quest_pass
                .advance(vm, &mut run_allowance.over(&mut *budget), sim);
        }
        self.scope_the_clock(vm);
        let mut effects = Vec::new();
        let mut step = dt;
        let mut minimum = MIN_TRANSLATED_PER_FRAME;
        loop {
            let translated = self.queue_quest_events(budget, sim, minimum);
            minimum = 0;
            let fed = self.feed(vm, budget, Lane::Foreground, sim);
            effects.extend(self.run_stacks(vm, step, &mut run_allowance, budget, sim, sounds));
            // Counted once the frame ran, so a shutdown that ends within a long frame is not
            // given up on before it ran.
            for reset in &mut self.resets {
                reset.waited += step;
            }
            step = 0.0;
            if !(translated || fed || sim.has_queued_quest_script_events()) {
                break;
            }
        }
        if self.feed(vm, budget, Lane::Startup, sim) {
            effects.extend(self.run_stacks(vm, 0.0, &mut run_allowance, budget, sim, sounds));
        }
        self.count_startup_frame();
        self.quest_pass.settle(vm, dt);
        self.quest_events.refresh_activation_targets(vm);
        if self.stats_read.replace(false) {
            self.stats = Some(vm.stats());
        }
        let mut actions = Vec::new();
        let late_changes = self.world.propagate_waiting();
        self.enable_changes(late_changes, &mut actions);
        self.stage_calls.finished(&vm.take_finished_stacks());
        let ended = vm.take_ended_latents();
        actions.extend(self.apply(without_waits_of_ended_stacks(effects, &ended)));
        self.abandon_waits(ended);
        actions
    }

    /// Resumes the scripts whose `PlayAnimationAndWait` ended since the last frame. A wait whose
    /// script stack ended is forgotten first, so a completion that finds no stack is a bug. Until
    /// the scripts are released the waits do not time out and their completions are held.
    fn resume_animation_waits(&mut self, vm: &mut ScriptVm, dt: f32) {
        self.abandon_waits(vm.take_ended_latents());
        if self.is_released() {
            self.animation_waits.advance(dt);
        }
        for (token, event_came) in self.animation_waits.take_completed() {
            self.complete_latent(vm, token, event_came, LatentWait::Animation);
        }
    }

    /// Forgets the animation and sound waits of the script stacks the machine ended, and the
    /// completions held for them.
    fn abandon_waits(&mut self, ended: Vec<LatentToken>) {
        for token in ended {
            self.animation_waits.abandon(token);
            self.sound_waits.abandon(token);
            let held = self.held.len();
            self.held.retain(
                |work| !matches!(work, Work::LatentDone { token: done, .. } if *done == token),
            );
            if self.held.len() < held {
                tracing::debug!(target: LOG_TARGET, "the held completion of {token:?} is dropped: its stack ended");
            }
        }
    }

    /// Resumes the scripts whose `PlayAndWait` ended since the last frame. A wait whose script
    /// stack ended was forgotten before, see `abandon_waits`. Until the scripts are released the
    /// sounds' lengths do not count and their completions are held.
    fn resume_sound_waits(&mut self, vm: &mut ScriptVm, dt: f32) {
        if self.is_released() {
            self.sound_waits.advance(dt);
        }
        for (token, played_to_the_end) in self.sound_waits.take_completed() {
            self.complete_latent(vm, token, played_to_the_end, LatentWait::Sound);
        }
    }

    /// Hands the engine's answer to a latent wait to the machine, or holds it until the scripts
    /// are released.
    fn complete_latent(
        &mut self,
        vm: &mut ScriptVm,
        token: LatentToken,
        value: bool,
        wait: LatentWait,
    ) {
        if self.is_released() {
            hand_completion(vm, token, value, wait);
        } else {
            self.held.push_back(Work::LatentDone { token, value, wait });
        }
    }

    /// The sounds were cut: the scripts that wait for one resume with false.
    pub(crate) fn sounds_cut(&mut self) {
        self.sound_waits.cut();
    }

    /// The engine's own motion (an activation), a clip a script played, or an event a behavior
    /// graph took for a script that does not wait, replaced what played on `key`: the scripts
    /// waiting on that end with false.
    pub(crate) fn animation_replaced(&mut self, key: &str) {
        self.animation_waits.replaced(key);
    }

    /// The animation of an object can no longer raise what scripts wait for: the scripts waiting
    /// on it end with false.
    pub(crate) fn animation_lost(&mut self, lost: &AnimationLost) {
        self.animation_waits.lost(lost);
    }

    /// Which animations of references can no longer raise what scripts wait for (`lost`), then
    /// what they raised (`markers`), since the last call. The losses go first: an object placed
    /// anew loses its old state before the new one can raise anything in that frame, so a marker
    /// of the new state never ends a wait on the old one.
    pub(crate) fn hear_object_animation(
        &mut self,
        lost: Vec<AnimationLost>,
        markers: Vec<MarkerReached>,
    ) {
        for lost in lost {
            self.animation_lost(&lost);
        }
        for marker in markers {
            self.animation_event(&marker.key, marker.name);
        }
    }

    /// The engine answered the request of a `PlayAnimationAndWait`; see [`WaitStart`].
    pub(crate) fn animation_wait_started(&mut self, token: LatentToken, start: WaitStart) {
        self.animation_waits.started(token, start);
    }

    /// What still keeps a command on quest from running: its startup fragments queued or
    /// running, or events of the quest system not yet translated into work (which may hold one
    /// of them). None when nothing does, and always when the scripts are off, as nothing is
    /// recorded or queued then.
    pub(crate) fn startup_hold(&self, quest: &QuestKey, sim: &SimWorld) -> Option<String> {
        let mut reasons = Vec::new();
        if !self.stage_calls.is_settled(quest) {
            reasons.push(self.stage_calls.describe(quest));
        }
        if sim.has_queued_quest_script_events() || self.quest_events.has_pending() {
            reasons.push("quest events not yet turned into work".to_owned());
        }
        (!reasons.is_empty()).then(|| reasons.join("; "))
    }

    /// Whether work a stage set caused is still on its way: a fragment call of any stage queued or
    /// running, or events of the quest system not yet turned into work.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the reveal hold that calls it lives on the route lineage"
        )
    )]
    pub(crate) fn stage_work_in_flight(&self, sim: &SimWorld) -> bool {
        !self.stage_calls.is_idle()
            || sim.has_queued_quest_script_events()
            || self.quest_events.has_pending()
    }

    /// Queues the quest system's events the budget lets the frame translate behind the work
    /// already waiting; whether there were any.
    fn queue_quest_events(
        &mut self,
        budget: &mut dyn Budget,
        sim: &mut SimWorld,
        minimum: usize,
    ) -> bool {
        let work = self.quest_events.drain(sim, budget, minimum);
        self.stage_calls.queued_from(&work);
        let any = !work.is_empty();
        self.queue.extend(work);
        any
    }

    /// The engine side of enable changes: the reference is shown or hidden, and its scripts
    /// hear that its 3D came or went.
    fn enable_changes(&mut self, changes: Vec<(String, bool)>, actions: &mut Vec<EngineAction>) {
        for (key, now_enabled) in changes {
            if !now_enabled {
                self.animation_waits
                    .release(&key, "the reference was disabled");
            }
            self.set_drawn(&key, now_enabled, Cause::Engine);
            actions.push(if now_enabled {
                EngineAction::Show(key)
            } else {
                EngineAction::Hide(key)
            });
        }
    }

    /// Takes the persistent references once their script data is read, then queues the attach
    /// of those not attached yet in the start-up queue, one slice of placements per frame: all
    /// at once the bookkeeping of thousands of references (4,026 on the real install) took
    /// several milliseconds of one frame. The start-up attaches take that many frames anyway;
    /// a reference not handed over yet is treated like one whose attach still waits.
    fn take_persistent(&mut self) {
        if let Some(persistent) = self
            .persistent
            .as_ref()
            .and_then(|data| data.get())
            .cloned()
        {
            self.persistent = None;
            self.world.know_persistent_links(&persistent);
            self.handing_over = Some(HandOver::new(persistent));
            self.startup_frames = Some(0);
        }
        let Some(mut hand_over) = self.handing_over.take() else {
            return;
        };
        let slice = hand_over.next_slice();
        let unattached = self
            .world
            .know_persistent_placements(&hand_over.cell, &hand_over.cell.placements[slice]);
        hand_over.tally(&unattached);
        for key in unattached {
            self.pending_startup
                .insert(key.clone(), Arc::clone(&hand_over.cell));
            self.startup.push_back(Work::Attach {
                cell: Arc::clone(&hand_over.cell),
                key,
                prepared: false,
            });
        }
        if hand_over.remaining() > 0 {
            self.handing_over = Some(hand_over);
            return;
        }
        tracing::info!(
            target: LOG_TARGET,
            "session start: {} persistent references with scripts queued",
            hand_over.queued
        );
    }

    /// A persistent reference whose slice is not handed over yet attaches now, in the foreground
    /// queue, so the event that addresses it reaches its scripts. Its slice later skips it: it
    /// counts as attached.
    fn hand_over_now(&mut self, key: &str) {
        let Some(hand_over) = self.handing_over.as_mut() else {
            return;
        };
        if !hand_over.unhanded.remove(key) {
            return;
        }
        let Some(placement) = hand_over
            .cell
            .placements
            .iter()
            .find(|placement| placement.key == key)
        else {
            return;
        };
        let unattached = self
            .world
            .know_persistent_placements(&hand_over.cell, std::slice::from_ref(placement));
        hand_over.tally(&unattached);
        let cell = &hand_over.cell;
        self.queue
            .extend(unattached.into_iter().map(|key| Work::Attach {
                cell: Arc::clone(cell),
                key,
                prepared: false,
            }));
    }

    fn forget_unhanded(&mut self, key: &str) {
        if let Some(hand_over) = self.handing_over.as_mut() {
            hand_over.unhanded.remove(key);
        }
    }

    /// Counts the frames the start-up queue takes and says when it is done.
    fn count_startup_frame(&mut self) {
        let Some(frames) = self.startup_frames.as_mut() else {
            return;
        };
        *frames += 1;
        if self.startup.is_empty() && self.handing_over.is_none() {
            tracing::info!(
                target: LOG_TARGET,
                "session start: the start-up queue emptied after {frames} frames (every persistent reference attached or moved ahead)"
            );
            self.startup_frames = None;
        }
    }

    /// Moves the attach of `key`, while it waits in the start-up queue, to the back of the
    /// foreground queue, so it runs before the work for `key` queued next.
    fn promote(&mut self, key: &str) {
        if let Some(cell) = self.pending_startup.remove(key) {
            self.queue.push_back(Work::Attach {
                cell,
                key: key.to_owned(),
                prepared: false,
            });
        }
    }

    fn lane(&mut self, lane: Lane) -> &mut VecDeque<Work> {
        match lane {
            Lane::Foreground => &mut self.queue,
            Lane::Startup => &mut self.startup,
        }
    }

    /// Hands the work queued in `lane` to the machine in order, one budget step each, until the
    /// lane is empty or the budget is spent. Attaching reads and links the scripts it needs for
    /// the first time, the costliest step.
    ///
    /// A frame feeds the foreground lane, runs the machine, feeds the start-up lane with what
    /// the run left, and runs the machine again for the start-up attaches' `OnInit`. The start-up
    /// attaches, which take many frames, therefore never starve the events already queued; what
    /// the second run cannot finish waits in the machine for the next frame's first run.
    ///
    /// Returns whether it handed any work over.
    fn feed(
        &mut self,
        vm: &mut ScriptVm,
        budget: &mut dyn Budget,
        lane: Lane,
        sim: &SimWorld,
    ) -> bool {
        let mut fed = lane == Lane::Foreground && self.release_resets(vm, budget, sim);
        while let Some(work) = self.lane(lane).pop_front() {
            match work {
                Work::Attach { ref key, .. }
                    if lane == Lane::Startup && !self.pending_startup.contains_key(key) =>
                {
                    // Promoted: the attach runs from the foreground queue.
                }
                Work::Attach {
                    cell,
                    key,
                    prepared: false,
                } => self.prepare_attach(vm, lane, cell, key),
                work => {
                    if let Some(work) = self.hold_behind_reset(work) {
                        if !budget.take_step() {
                            self.lane(lane).push_front(work);
                            break;
                        }
                        self.serve(vm, work, sim);
                        fed = true;
                    }
                }
            }
        }
        fed
    }

    /// Keeps `work` behind the reset it must come after, when it addresses the scripts of a quest
    /// whose reset still waits; hands it back otherwise.
    fn hold_behind_reset(&mut self, work: Work) -> Option<Work> {
        match self.resets.iter_mut().find(|reset| reset.addresses(&work)) {
            Some(reset) => {
                reset.held.push(work);
                None
            }
            None => Some(work),
        }
    }

    /// Resets the quests whose scripts finished, in the order they were queued: their scripts are
    /// removed and attached again, and the work held behind them goes to the front of the
    /// foreground queue. Returns whether any reset was done.
    fn release_resets(
        &mut self,
        vm: &mut ScriptVm,
        budget: &mut dyn Budget,
        sim: &SimWorld,
    ) -> bool {
        let mut released = false;
        let mut index = 0;
        while index < self.resets.len() {
            let reset = &self.resets[index];
            let busy = reset.waited < RESET_PATIENCE
                && reset
                    .objects
                    .iter()
                    .any(|object| vm.is_busy(&identity(&object.host_key())));
            if busy || !budget.take_step() {
                index += 1;
                continue;
            }
            let reset = self.resets.remove(index);
            for object in &reset.objects {
                vm.detach(&identity(&object.host_key()));
            }
            self.quest_pass.reattach(vm, sim, &reset.objects);
            for work in reset.held.into_iter().rev() {
                self.queue.push_front(work);
            }
            released = true;
        }
        released
    }

    fn serve(&mut self, vm: &mut ScriptVm, work: Work, sim: &SimWorld) {
        match work {
            Work::Attach { cell, key, .. } => {
                self.pending_startup.remove(&key);
                self.attach(vm, &cell, &key, sim);
            }
            Work::Preload(name) => {
                if let Err(error) = vm.preload(&name) {
                    tracing::debug!(target: LOG_TARGET, "the script {name} cannot be preloaded: {error}");
                }
            }
            Work::Post {
                event,
                key,
                args,
                route,
                cause,
            } => {
                if !matches!(route, Route::HeldOnly(_)) {
                    let values = self.values(vm, &args);
                    tracing::debug!(target: LOG_TARGET, "event {event} -> {key}");
                    vm.post_event(event, &identity(&key), &values, cause.origin());
                }
                if let Route::Held(posted) | Route::HeldOnly(posted) = route {
                    self.forward_to_holders(event, &key, &args, posted, cause);
                }
            }
            Work::AnimationEvent { key, name } => {
                vm.post_animation_event(&identity(&key), &name);
            }
            Work::Reset { quest, objects } => {
                tracing::debug!(target: LOG_TARGET, "reset of {quest} waits for its scripts");
                self.resets.push(PendingReset {
                    objects,
                    held: Vec::new(),
                    waited: 0.0,
                });
            }
            Work::LatentDone { token, value, wait } => hand_completion(vm, token, value, wait),
            Work::Call {
                form,
                script,
                function,
                args,
                cause,
                stage_of,
            } => {
                let args = self.values(vm, &args);
                tracing::debug!(target: LOG_TARGET, "call {script}.{function} on {form}");
                match vm.call_function(&identity(&form), &script, &function, &args, cause.origin())
                {
                    Ok(stack) => {
                        if let Some(call) = stage_of {
                            self.stage_calls.spawned(&call, stack);
                        }
                    }
                    Err(error) => {
                        tracing::warn!(target: LOG_TARGET, "call {script}.{function} on {form}: {error}");
                        if let Some(call) = stage_of {
                            self.stage_calls.dropped(&call);
                        }
                    }
                }
            }
        }
    }

    /// Queues `event` of the reference `key` for the aliases that held it when it was posted and
    /// those holding it now, behind the work queued so far: an alias filled in the same frame
    /// hears its `OnAliasInit` first, and one cleared since still hears an event posted while it
    /// held the reference, as it heard no `OnAliasShutdown` before it. A collection alias hears
    /// it with the reference as the sender in front of the arguments.
    fn forward_to_holders(
        &mut self,
        event: &'static str,
        key: &str,
        args: &[EventArg],
        mut holders: Vec<Holder>,
        cause: Cause,
    ) {
        for holder in self.quest_events.holders_of(key) {
            if !holders.contains(holder) {
                holders.push(holder.clone());
            }
        }
        for holder in holders {
            let mut alias_args = args.to_vec();
            if holder.kind == AliasKind::Collection {
                alias_args.insert(0, EventArg::Form(key.to_owned()));
            }
            self.queue.push_back(Work::Post {
                event,
                key: holder.alias.to_string(),
                args: alias_args,
                route: Route::Direct,
                cause,
            });
        }
    }

    fn values(&self, vm: &mut ScriptVm, args: &[EventArg]) -> Vec<Value> {
        args.iter()
            .map(|arg| match arg {
                EventArg::Form(key) => vm.form_value(&self.world.host_form(key)),
                EventArg::Typed { key, native_type } => vm.form_value(&HostForm {
                    identity: identity(key),
                    native_type: native_type.clone(),
                }),
                EventArg::Int(value) => Value::Int(*value),
                EventArg::Float(value) => Value::Float(*value),
                EventArg::Bool(value) => Value::Bool(*value),
                EventArg::String(text) => Value::Str(Rc::from(text.as_str())),
                EventArg::None => Value::None,
            })
            .collect()
    }

    /// Puts the attach of `key` back at the front of its lane behind one preload step for every
    /// script it needs that is not loaded yet and that the read-ahead holds: parents before
    /// children, and the scripts their code reaches as far as the read-ahead followed them, so
    /// the attach itself and the scripts' first calls link nothing inside one step.
    fn prepare_attach(&mut self, vm: &ScriptVm, lane: Lane, cell: Arc<CellScripts>, key: String) {
        let mut order = Vec::new();
        let mut seen = HashMap::new();
        for script in cell.scripts.get(&key).into_iter().flatten() {
            preload_order(vm, &script.name, SCRIPT_REACH, &mut seen, &mut order);
        }
        let queue = self.lane(lane);
        queue.push_front(Work::Attach {
            cell,
            key,
            prepared: true,
        });
        for name in order.into_iter().rev() {
            queue.push_front(Work::Preload(name));
        }
    }

    fn attach(&self, vm: &mut ScriptVm, cell: &CellScripts, key: &str, sim: &SimWorld) {
        let form = self.world.host_form(key);
        vm.register_form(&form);
        for script in cell.scripts.get(key).into_iter().flatten() {
            let properties = resolve_properties(vm, sim, &script.properties);
            match vm.attach(&form, &script.name, &properties) {
                Ok(()) => tracing::debug!(target: LOG_TARGET, "attach {} to {key}", script.name),
                Err(error) => tracing::warn!(target: LOG_TARGET, "on {key}: {error}"),
            }
        }
    }

    fn apply(&mut self, effects: Vec<ScriptEffect>) -> Vec<EngineAction> {
        let mut actions = Vec::new();
        for effect in effects {
            tracing::debug!(target: LOG_TARGET, "effect {effect:?}");
            match effect {
                ScriptEffect::Notify(text) => actions.push(EngineAction::Message(text)),
                ScriptEffect::MessageBox(text) => {
                    tracing::info!(target: LOG_TARGET, "message box (shown as a HUD line): {text}");
                    actions.push(EngineAction::Message(text));
                }
                ScriptEffect::Trace { text, severity } => trace(&text, severity),
                ScriptEffect::PlayAnimation { target, name } => {
                    actions.push(EngineAction::PlayAnimation {
                        reference: target.key,
                        clip: name,
                    });
                }
                ScriptEffect::PlayAnimationAndWait {
                    target,
                    name,
                    event,
                    token,
                    caller,
                } => {
                    self.animation_waits
                        .begin(token, &target.key, &name, &event, &caller);
                    actions.push(EngineAction::PlayAnimationAndWait {
                        reference: target.key,
                        clip: name,
                        event,
                        token,
                    });
                }
                ScriptEffect::SoundWait { token, id, seconds } => {
                    self.sound_waits.begin(token, id, seconds);
                }
                ScriptEffect::SoundStopped { id } => self.sound_waits.stopped(id),
                ScriptEffect::SetEnabled { target, enabled } => {
                    let changes = self.world.set_enabled(&target.key, enabled);
                    self.enable_changes(changes, &mut actions);
                }
                ScriptEffect::BlockActivation {
                    target,
                    blocked,
                    hide_text,
                } => self.world.set_blocked(&target.key, blocked, hide_text),
                ScriptEffect::SetDestroyed { target, destroyed } => {
                    self.world.set_destroyed(&target.key, destroyed);
                }
                ScriptEffect::SetDisabledControls(disabled) => {
                    actions.push(EngineAction::SetDisabledControls(disabled));
                }
                ScriptEffect::FadeScreen(request) => {
                    actions.push(EngineAction::FadeScreen(request));
                }
                ScriptEffect::ForceWeather { weather, hold } => {
                    actions.push(EngineAction::ForceWeather {
                        weather: weather.key,
                        hold,
                    });
                }
                ScriptEffect::SetOpen { target, open } => {
                    actions.push(EngineAction::SetOpen {
                        reference: target.key,
                        open,
                    });
                }
                ScriptEffect::MoveReference {
                    subject,
                    target,
                    offset,
                    match_rotation,
                } => actions.push(EngineAction::MoveReference(script_move::MoveReference {
                    subject: subject.key,
                    target: target.key,
                    offset,
                    match_rotation,
                })),
                ScriptEffect::Activate {
                    target,
                    activator,
                    default_processing_only,
                } => {
                    let outcome = if default_processing_only {
                        self.default_only(&target.key)
                    } else {
                        self.activate_by(&target.key, activator.as_ref(), Cause::Script)
                    };
                    if outcome == Activation::Default {
                        actions.push(EngineAction::DefaultActivation {
                            key: target.key,
                            activator: activator.map(|activator| activator.key),
                        });
                    }
                }
            }
        }
        actions
    }

    /// `Activate` with `abDefaultProcessingOnly`: the default action without telling scripts, a
    /// blocked reference included. The Creation Kit wiki, `Activate - ObjectReference`: "no
    /// `OnActivate` event will be sent to any scripts and the object will ignore the blocked flag".
    fn default_only(&self, key: &str) -> Activation {
        if self.is_inert(key) {
            Activation::Inert
        } else {
            Activation::Default
        }
    }
}

/// Appends `name` and what it needs to `order`, needed ones first: every script the read-ahead
/// holds that `name` reaches through parents and, `reach` steps deep, the scripts their code
/// names (the read-ahead's own bound, `script_files::SCRIPT_REACH`, so an attach never queues a
/// chain of scripts other cells read ahead). The machine's own scripts and the ones nobody read
/// ahead end the walk. `seen` holds the greatest reach each name was walked with: a name met
/// again with more reach left is walked again, as a shorter path may reach further from it,
/// but enters `order` once.
fn preload_order(
    vm: &ScriptVm,
    name: &str,
    reach: usize,
    seen: &mut HashMap<String, usize>,
    order: &mut Vec<String>,
) {
    let lower = name.to_ascii_lowercase();
    let walked = seen.get(&lower).copied();
    if vm.is_known(name) || walked.is_some_and(|walked| walked >= reach) {
        return;
    }
    seen.insert(lower, reach);
    let Some(outline) = vm.outline(name) else {
        return;
    };
    if let Some(parent) = &outline.parent {
        preload_order(vm, parent, reach, seen, order);
    }
    if let Some(further) = reach.checked_sub(1) {
        for reached in &outline.references {
            preload_order(vm, reached, further, seen, order);
        }
    }
    if walked.is_none() {
        order.push(name.to_owned());
    }
}

/// `Debug.Trace` into the log, its severity (0 info, 1 warning, 2 error) as the level.
fn trace(text: &str, severity: i32) {
    match severity {
        severity if severity >= 2 => tracing::error!(target: LOG_TARGET, "trace: {text}"),
        1 => tracing::warn!(target: LOG_TARGET, "trace: {text}"),
        _ => tracing::info!(target: LOG_TARGET, "trace: {text}"),
    }
}

/// Resumes the stack waiting on `token` with the engine's answer (see [`LatentWait`]).
fn hand_completion(vm: &mut ScriptVm, token: LatentToken, value: bool, wait: LatentWait) {
    if let Err(error) = vm.complete_latent(token, Value::Bool(value)) {
        match wait {
            LatentWait::Animation => tracing::error!(target: LOG_TARGET, "{error}"),
            LatentWait::Sound => tracing::warn!(target: LOG_TARGET, "{error}"),
        }
    }
}
/// Turns the animation requests of the script stacks that ended in the frame they asked in into
/// plain ones: the native call was made, so the animation plays, but nothing waits for it.
fn without_waits_of_ended_stacks(
    effects: Vec<ScriptEffect>,
    ended: &[LatentToken],
) -> Vec<ScriptEffect> {
    effects
        .into_iter()
        .map(|effect| match effect {
            ScriptEffect::PlayAnimationAndWait {
                target,
                name,
                token,
                caller,
                ..
            } if ended.contains(&token) => {
                tracing::info!(
                    target: LOG_TARGET,
                    "PlayAnimationAndWait({name:?}) by {caller} on {}: the script stack ended in the frame it asked, the animation plays without a wait",
                    target.key
                );
                ScriptEffect::PlayAnimation { target, name }
            }
            other => other,
        })
        .collect()
}

fn identity(key: &str) -> HostIdentity {
    HostIdentity {
        host_id: None,
        key: key.to_owned(),
    }
}

/// The player reference.
pub(crate) const PLAYER_REF: &str = "000014:Fallout4.esm";

/// The player as the scripts see it.
pub(crate) fn player_form() -> HostForm {
    HostForm {
        identity: identity(PLAYER_REF),
        native_type: "Actor".to_owned(),
    }
}

#[cfg(test)]
mod sound_fixture;
#[cfg(test)]
mod tests;
