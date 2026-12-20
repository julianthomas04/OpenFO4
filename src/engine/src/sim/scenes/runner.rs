//! One run per playing scene, driven by game time. Starts and stops are requests that the next
//! advance carries out in order; the advance hands each stage to set and phase fragment to run to
//! the world as it happens, ends a run whose quest a step ended, and plays the lines itself through
//! the line port.
//!
//! Order within a scene (INFERRED, the records do not state it): at the scene's start its On Begin
//! stage; at a phase's start its On Start stage, then its start fragment; at a phase's end its end
//! fragment, then its On Completion stage; after the last phase the scene's On End stage.

use std::collections::{BTreeMap, HashSet, VecDeque};

use super::dialogue::{Silence, line_requests, pick_info};
use super::lines::{LinePlayer, SoundWaitEnd, SoundWaitToken, VoiceLineRequest};
use super::world::SceneWorld;
use crate::assets::db::scenes::{
    DialogueAction, Scene, SceneAction, SceneActionKind, SceneCatalog, StartSceneTarget,
    TimerAction,
};
use crate::random::{RandomSource, SplitMix64};
use crate::utils::{info_once, warn_once};

/// The seed of the loop pauses and random INFO picks. ASSUMED: any fixed seed; the original's
/// draws are not reproducible anyway.
const RANDOM_SEED: u64 = 0x5CE7_E5EE_D000_0001;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PhaseEdge {
    Start,
    End,
}

/// What the script side carries out for a scene, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SceneStep {
    SetStage {
        quest: String,
        stage: u16,
    },
    /// The `script_fragments` row of kind `scene_phase` of this scene and phase, for this edge.
    Fragment {
        scene: String,
        quest: String,
        phase: usize,
        edge: PhaseEdge,
    },
}

impl SceneStep {
    /// The quest the step belongs to: the one its stage is set on, or its scene's.
    pub fn quest(&self) -> &str {
        match self {
            Self::SetStage { quest, .. } | Self::Fragment { quest, .. } => quest,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SceneError {
    #[error("unknown scene {0}")]
    UnknownScene(String),
    #[error("scene {0} names no quest")]
    NoQuest(String),
    /// PUBLIC: the original refuses with "cannot start scene because its parent quest was not
    /// running".
    #[error("scene {scene} cannot start: its quest {quest} is not running")]
    QuestNotRunning { scene: String, quest: String },
    #[error("scene {0} cannot start: its conditions do not hold")]
    ConditionsFailed(String),
    #[error("scene {scene} has no phase {phase}")]
    NoSuchPhase { scene: String, phase: usize },
    #[error("scene {0} cannot start: it is playing already")]
    AlreadyPlaying(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Request {
    Start { scene: String, phase: usize },
    Stop(String),
}

#[derive(Debug)]
enum ActionState {
    Timer {
        left: f32,
    },
    /// A looping Dialogue action between two lines.
    Pause {
        left: f32,
    },
    Speaking {
        token: SoundWaitToken,
        stops_on_scene_end: bool,
        rest: VecDeque<Line>,
    },
    Done,
}

/// One response's line, with whether its scene's end stops it (`WZMD`).
#[derive(Debug)]
struct Line {
    request: VoiceLineRequest,
    stops_on_scene_end: bool,
}

fn play(line: Line, rest: VecDeque<Line>, lines: &mut dyn LinePlayer) -> ActionState {
    ActionState::Speaking {
        token: lines.play_line(line.request),
        stops_on_scene_end: line.stops_on_scene_end,
        rest,
    }
}

#[derive(Debug)]
struct ActionRun {
    ord: u32,
    state: ActionState,
}

#[derive(Debug)]
struct SceneRun {
    quest: String,
    phase: usize,
    entered: bool,
    actions: Vec<ActionRun>,
}

#[derive(Debug)]
pub struct SceneRunner {
    runs: BTreeMap<String, SceneRun>,
    /// The scene whose run is out of `runs` while the advance moves it.
    advancing: Option<String>,
    requests: Vec<Request>,
    /// The Say Once INFOs said this session.
    said: HashSet<String>,
    random: SplitMix64,
}

impl Default for SceneRunner {
    fn default() -> Self {
        Self::with_seed(RANDOM_SEED)
    }
}

/// The catalog and the world of one advance.
struct Context<'a> {
    catalog: &'a SceneCatalog,
    world: &'a mut dyn SceneWorld,
}

impl SceneRunner {
    pub fn with_seed(seed: u64) -> Self {
        Self {
            runs: BTreeMap::new(),
            advancing: None,
            requests: Vec::new(),
            said: HashSet::new(),
            random: SplitMix64::new(seed),
        }
    }

    /// `Scene.Start`: a scene of a running quest whose conditions hold starts at the next advance.
    /// A scene that is playing already refuses to start again.
    pub fn start(
        &mut self,
        catalog: &SceneCatalog,
        scene: &str,
        world: &dyn SceneWorld,
    ) -> Result<(), SceneError> {
        self.request_start(catalog, scene, 0, world)
    }

    /// `Scene.Stop`: the run ends at the next advance without its On End stage, its lines cut.
    pub fn stop(&mut self, catalog: &SceneCatalog, scene: &str) -> Result<(), SceneError> {
        catalog
            .scene(scene)
            .ok_or_else(|| SceneError::UnknownScene(scene.to_owned()))?;
        self.requests.retain(
            |request| !matches!(request, Request::Start { scene: started, .. } if started == scene),
        );
        if self.has_run(scene) {
            self.requests.push(Request::Stop(scene.to_owned()));
        }
        Ok(())
    }

    /// `Scene.IsPlaying`: from the start request until the scene ends or a stop is requested.
    pub fn is_playing(&self, scene: &str) -> bool {
        let requested = self
            .requests
            .iter()
            .rev()
            .find_map(|request| match request {
                Request::Start { scene: started, .. } if started == scene => Some(true),
                Request::Stop(stopped) if stopped == scene => Some(false),
                _ => None,
            });
        requested.unwrap_or_else(|| self.has_run(scene))
    }

    fn has_run(&self, scene: &str) -> bool {
        self.runs.contains_key(scene) || self.advancing.as_deref() == Some(scene)
    }

    fn request_start(
        &mut self,
        catalog: &SceneCatalog,
        key: &str,
        phase: usize,
        world: &dyn SceneWorld,
    ) -> Result<(), SceneError> {
        let scene = catalog
            .scene(key)
            .ok_or_else(|| SceneError::UnknownScene(key.to_owned()))?;
        if self.is_playing(key) {
            return Err(SceneError::AlreadyPlaying(scene.label()));
        }
        let quest = scene_quest(scene)?;
        if !world.quest_running(quest) {
            return Err(SceneError::QuestNotRunning {
                scene: scene.label(),
                quest: quest.to_owned(),
            });
        }
        if phase >= scene.phases.len() {
            return Err(SceneError::NoSuchPhase {
                scene: scene.label(),
                phase,
            });
        }
        if !world.conditions_hold(
            quest,
            &scene.conditions,
            &format!("scene {}", scene.label()),
        ) {
            return Err(SceneError::ConditionsFailed(scene.label()));
        }
        self.requests.push(Request::Start {
            scene: key.to_owned(),
            phase,
        });
        Ok(())
    }

    /// Takes the line ends, carries out the requests, then moves every run on by `dt` game
    /// seconds, through as many phases as end within it.
    pub fn advance(
        &mut self,
        catalog: &SceneCatalog,
        dt: f32,
        world: &mut dyn SceneWorld,
        lines: &mut dyn LinePlayer,
    ) {
        let mut context = Context { catalog, world };
        for request in std::mem::take(&mut self.requests) {
            match request {
                Request::Start { scene, phase } => self.begin(&mut context, scene, phase),
                Request::Stop(scene) => self.end_stopped(&scene, lines),
            }
        }
        self.end_runs_of_ended_quests(&mut context, lines);
        for (token, end) in lines.take_line_ends() {
            self.line_ended(&mut context, token, end, lines);
        }
        let keys: Vec<String> = self.runs.keys().cloned().collect();
        for key in keys {
            self.advancing = Some(key.clone());
            self.advance_run(&mut context, &key, dt, lines);
            self.advancing = None;
        }
    }
    fn begin(&mut self, context: &mut Context<'_>, key: String, phase: usize) {
        if self.runs.contains_key(&key) {
            tracing::error!("scenes: scene {key} was asked to begin while it plays; it goes on");
            return;
        }
        let Some(scene) = context.catalog.scene(&key) else {
            tracing::error!("scenes: scene {key} left the catalog before it started");
            return;
        };
        let quest = match scene_quest(scene) {
            Ok(quest) => quest.to_owned(),
            Err(error) => {
                tracing::error!("scenes: {error}; it does not begin");
                return;
            }
        };
        if !context.world.quest_running(&quest) {
            warn_once(&format!("scenes: begin on stopped {key}"), || {
                format!(
                    "scene {}: its quest {quest} stopped before the scene began; it ends as stopped",
                    scene.label()
                )
            });
            return;
        }
        for (bit, name) in scene.flags_outside(Scene::STOP_ON_QUEST_END) {
            warn_once(&format!("scenes: flag {bit} of {key}"), || {
                format!(
                    "scene {}: flag {bit} \"{name}\" is set but not honoured",
                    scene.label()
                )
            });
        }
        for (index, phase) in scene.phases.iter().enumerate() {
            for (bit, name) in phase.set_flags() {
                warn_once(
                    &format!("scenes: phase flag {bit} of {key} {index}"),
                    || {
                        format!(
                            "scene {} phase {index}: flag {bit} \"{name}\" is set but not honoured",
                            scene.label()
                        )
                    },
                );
            }
        }
        if emit_stage(context, &quest, scene.stage_on_begin).is_err() {
            tracing::info!(
                "scenes: the On Begin stage of scene {} ended its quest {quest}; it ends as stopped",
                scene.label()
            );
            return;
        }
        self.runs.insert(
            key,
            SceneRun {
                quest,
                phase,
                entered: false,
                actions: Vec::new(),
            },
        );
    }

    /// Ends as stopped every run of a scene flagged Stop on Quest End whose quest no longer runs.
    fn end_runs_of_ended_quests(&mut self, context: &mut Context<'_>, lines: &mut dyn LinePlayer) {
        let ended: Vec<String> = self
            .runs
            .iter()
            .filter(|(key, run)| {
                context
                    .catalog
                    .scene(key)
                    .is_some_and(Scene::stops_on_quest_end)
                    && !context.world.quest_running(&run.quest)
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in ended {
            self.end_stopped(&key, lines);
        }
    }

    fn end_stopped(&mut self, key: &str, lines: &mut dyn LinePlayer) {
        if let Some(run) = self.runs.remove(key) {
            stop_lines(run, None, lines);
        }
    }

    fn line_ended(
        &mut self,
        context: &mut Context<'_>,
        token: SoundWaitToken,
        end: SoundWaitEnd,
        lines: &mut dyn LinePlayer,
    ) {
        let found = self.runs.iter_mut().find_map(|(key, run)| {
            let phase = run.phase;
            run.actions
                .iter_mut()
                .find(|action| matches!(action.state, ActionState::Speaking { token: own, .. } if own == token))
                .map(|action| (key.clone(), phase, action))
        });
        let Some((key, phase, action)) = found else {
            tracing::debug!("scenes: line {token:?} ended {end:?} after its action ended");
            return;
        };
        let ActionState::Speaking { rest, .. } = &mut action.state else {
            unreachable!("the action was found speaking this token");
        };
        let data = context
            .catalog
            .scene(&key)
            .and_then(|scene| action_of(scene, action.ord));
        let live = data.is_some_and(|data| spans(data, phase));
        let next = match end {
            SoundWaitEnd::Finished if live => {
                rest.pop_front().map(|line| (line, std::mem::take(rest)))
            }
            SoundWaitEnd::Finished | SoundWaitEnd::Refused => None,
            SoundWaitEnd::Cut => {
                warn_once(&format!("scenes: cut {key}"), || {
                    format!("scenes: a line of scene {key} was cut; the scene ends as stopped")
                });
                if let Some(run) = self.runs.remove(&key) {
                    stop_lines(run, Some(token), lines);
                }
                return;
            }
        };
        action.state = if let Some((line, rest)) = next {
            play(line, rest, lines)
        } else {
            match data.map(|data| (data.is_looping(), &data.kind)) {
                Some((true, SceneActionKind::Dialogue(dialogue))) if live => ActionState::Pause {
                    left: loop_pause(dialogue, &mut self.random),
                },
                _ => ActionState::Done,
            }
        };
    }
    fn advance_run(
        &mut self,
        context: &mut Context<'_>,
        key: &str,
        dt: f32,
        lines: &mut dyn LinePlayer,
    ) {
        let Some(mut run) = self.runs.remove(key) else {
            return;
        };
        let Some(scene) = context.catalog.scene(key) else {
            tracing::error!("scenes: scene {key} left the catalog while it played; its run ends");
            return;
        };
        match self.move_run(context, scene, &mut run, dt, lines) {
            Ok(Flow::Playing) => {
                self.runs.insert(key.to_owned(), run);
            }
            Ok(Flow::Ended) => {}
            Err(QuestEnded) => {
                tracing::info!(
                    "scenes: a step of scene {} ended its quest {}; the scene ends as stopped",
                    scene.label(),
                    run.quest
                );
                stop_lines(run, None, lines);
            }
        }
    }

    /// Moves the run on through as many phases as end within `dt`, each step applied as it
    /// happens.
    fn move_run(
        &mut self,
        context: &mut Context<'_>,
        scene: &Scene,
        run: &mut SceneRun,
        dt: f32,
        lines: &mut dyn LinePlayer,
    ) -> Result<Flow, QuestEnded> {
        self.count_down(context, scene, run, dt, lines)?;
        loop {
            let Some(phase) = scene.phases.get(run.phase) else {
                stop_scene_end_lines(run, lines);
                emit_stage(context, &run.quest, scene.stage_on_end)?;
                return Ok(Flow::Ended);
            };
            if !run.entered {
                let owner = format!("scene {} phase {} start", scene.label(), run.phase);
                if !context
                    .world
                    .conditions_hold(&run.quest, &phase.start_conditions, &owner)
                {
                    run.phase += 1;
                    continue;
                }
                emit_stage(context, &run.quest, phase.stage_on_start)?;
                emit(
                    context,
                    fragment(scene, &run.quest, run.phase, PhaseEdge::Start),
                )?;
                run.entered = true;
                self.start_actions(context, scene, run, lines)?;
            }
            if !Self::phase_complete(context, scene, run) {
                return Ok(Flow::Playing);
            }
            emit(
                context,
                fragment(scene, &run.quest, run.phase, PhaseEdge::End),
            )?;
            emit_stage(context, &run.quest, phase.stage_on_completion)?;
            let ended = run.phase;
            run.actions.retain(|action| {
                matches!(action.state, ActionState::Speaking { .. })
                    || action_of(scene, action.ord)
                        .is_some_and(|data| data.end_phase as usize > ended)
            });
            run.phase += 1;
            run.entered = false;
        }
    }
    fn count_down(
        &mut self,
        context: &mut Context<'_>,
        scene: &Scene,
        run: &mut SceneRun,
        dt: f32,
        lines: &mut dyn LinePlayer,
    ) -> Result<(), QuestEnded> {
        for action in &mut run.actions {
            let Some(data) = action_of(scene, action.ord) else {
                continue;
            };
            match &mut action.state {
                ActionState::Timer { left } => {
                    *left -= dt;
                    if *left <= 0.0 {
                        action.state = ActionState::Done;
                        if let SceneActionKind::Timer(timer) = &data.kind {
                            emit_stage(context, &run.quest, timer.stage)?;
                        }
                    }
                }
                ActionState::Pause { left } => {
                    *left -= dt;
                    if *left <= 0.0
                        && let SceneActionKind::Dialogue(dialogue) = &data.kind
                    {
                        action.state =
                            self.speak(context, scene, &run.quest, data, dialogue, lines);
                    }
                }
                ActionState::Speaking { .. } | ActionState::Done => {}
            }
        }
        Ok(())
    }

    /// Starts every action of the phase that is not running yet.
    fn start_actions(
        &mut self,
        context: &mut Context<'_>,
        scene: &Scene,
        run: &mut SceneRun,
        lines: &mut dyn LinePlayer,
    ) -> Result<(), QuestEnded> {
        let phase = run.phase;
        let quest = run.quest.clone();
        for data in scene.actions.iter().filter(|data| spans(data, phase)) {
            if run.actions.iter().any(|action| action.ord == data.ord) {
                continue;
            }
            let state = match &data.kind {
                SceneActionKind::Timer(timer) => {
                    self.start_timer(context, scene, &quest, data, timer)?
                }
                SceneActionKind::Dialogue(dialogue) => {
                    self.speak(context, scene, &quest, data, dialogue, lines)
                }
                SceneActionKind::StartScene(targets) => {
                    self.start_scenes(context, scene, &quest, targets);
                    ActionState::Done
                }
                SceneActionKind::Other(kind) => {
                    warn_once(
                        &format!("scenes: action type {} of {}", kind.name(), scene.form_key),
                        || {
                            format!(
                                "scene {}: action type {} is not implemented, its phase will end without it",
                                scene.label(),
                                kind.name()
                            )
                        },
                    );
                    ActionState::Done
                }
            };
            run.actions.push(ActionRun {
                ord: data.ord,
                state,
            });
        }
        Ok(())
    }

    fn start_timer(
        &mut self,
        context: &mut Context<'_>,
        scene: &Scene,
        quest: &str,
        data: &SceneAction,
        timer: &TimerAction,
    ) -> Result<ActionState, QuestEnded> {
        let Some(max) = timer.max_seconds else {
            warn_once(
                &format!("scenes: timer {} {}", scene.form_key, data.ord),
                || {
                    format!(
                        "scene {}: timer action {} has no time; it ends at once",
                        scene.label(),
                        data.ord
                    )
                },
            );
            emit_stage(context, quest, timer.stage)?;
            return Ok(ActionState::Done);
        };
        let seconds = match timer.min_seconds {
            Some(min) if min < max => min + self.random.unit() * (max - min),
            _ => max,
        };
        if seconds <= 0.0 {
            emit_stage(context, quest, timer.stage)?;
            return Ok(ActionState::Done);
        }
        Ok(ActionState::Timer { left: seconds })
    }

    fn start_scenes(
        &mut self,
        context: &mut Context<'_>,
        scene: &Scene,
        quest: &str,
        targets: &[StartSceneTarget],
    ) {
        for target in targets {
            let Some(target_key) = &target.scene else {
                tracing::warn!(
                    "scenes: a Start Scene action of {} names no scene",
                    scene.label()
                );
                continue;
            };
            let owner = format!("scene {} start of {target_key}", scene.label());
            if !context
                .world
                .conditions_hold(quest, &target.conditions, &owner)
            {
                continue;
            }
            let phase = usize::from(target.phase_index.unwrap_or(0));
            if let Err(error) =
                self.request_start(context.catalog, target_key, phase, &*context.world)
            {
                tracing::warn!(
                    "scenes: {} cannot start {target_key}: {error}",
                    scene.label()
                );
            }
        }
    }

    fn speak(
        &mut self,
        context: &mut Context<'_>,
        scene: &Scene,
        quest: &str,
        data: &SceneAction,
        dialogue: &DialogueAction,
        lines: &mut dyn LinePlayer,
    ) -> ActionState {
        match self.line_of(context, quest, data, dialogue) {
            Ok(mut said) => {
                let first = said.remove(0);
                play(first, said.into(), lines)
            }
            Err(silence) => {
                let message = || {
                    format!(
                        "scene {}: action {} says nothing: {silence}",
                        scene.label(),
                        data.ord
                    )
                };
                let key = format!("scenes: silent {} {}", scene.form_key, data.ord);
                if matches!(silence, Silence::NothingToSay(_)) {
                    info_once(&key, message);
                } else {
                    warn_once(&key, message);
                }
                if data.is_looping() {
                    ActionState::Pause {
                        left: loop_pause(dialogue, &mut self.random),
                    }
                } else {
                    ActionState::Done
                }
            }
        }
    }

    fn line_of(
        &mut self,
        context: &mut Context<'_>,
        quest: &str,
        data: &SceneAction,
        dialogue: &DialogueAction,
    ) -> Result<Vec<Line>, Silence> {
        let topic = dialogue
            .topic
            .as_deref()
            .ok_or_else(|| Silence::NothingToSay("(none)".to_owned()))?;
        let mut passes = |info: &crate::assets::db::scenes::TopicInfo| {
            context.world.conditions_hold(
                quest,
                &info.conditions,
                &format!("INFO {}", info.form_key),
            )
        };
        let info = pick_info(
            context.catalog.topic_infos(topic),
            &self.said,
            &mut passes,
            &mut self.random,
        )
        .ok_or_else(|| Silence::NothingToSay(topic.to_owned()))?;
        let requests = line_requests(
            info,
            dialogue,
            data.alias_id,
            quest,
            &*context.world,
            &context.catalog.voice_defaults,
        )?;
        if info.says_once() {
            self.said.insert(info.form_key.clone());
        }
        Ok(requests
            .into_iter()
            .zip(&info.responses)
            .map(|(request, response)| Line {
                request,
                stops_on_scene_end: response.stops_on_scene_end,
            })
            .collect())
    }

    /// Every action of the phase that holds it open has completed and its completion conditions
    /// hold. A looping action never holds a phase open: it repeats until the phase ends.
    fn phase_complete(context: &Context<'_>, scene: &Scene, run: &SceneRun) -> bool {
        let actions_done = run.actions.iter().all(|action| {
            let Some(data) = action_of(scene, action.ord) else {
                return true;
            };
            !spans(data, run.phase)
                || data.is_looping()
                || data.ignored_for_completion()
                || matches!(action.state, ActionState::Done)
        });
        actions_done && {
            let owner = format!("scene {} phase {} completion", scene.label(), run.phase);
            context.world.conditions_hold(
                &run.quest,
                &scene.phases[run.phase].completion_conditions,
                &owner,
            )
        }
    }
}

/// Cuts every line the run still speaks but `ended`, the one whose end is already known.
fn stop_lines(run: SceneRun, ended: Option<SoundWaitToken>, lines: &mut dyn LinePlayer) {
    for action in run.actions {
        if let ActionState::Speaking { token, .. } = action.state
            && Some(token) != ended
        {
            lines.stop_line(token);
        }
    }
}

/// At the scene's end, stops the lines whose response is marked Stop on Scene End; the others play
/// out.
fn stop_scene_end_lines(run: &mut SceneRun, lines: &mut dyn LinePlayer) {
    for action in &mut run.actions {
        if let ActionState::Speaking {
            token,
            stops_on_scene_end: true,
            ..
        } = action.state
        {
            lines.stop_line(token);
            action.state = ActionState::Done;
        }
    }
}

fn scene_quest(scene: &Scene) -> Result<&str, SceneError> {
    scene
        .quest
        .as_deref()
        .ok_or_else(|| SceneError::NoQuest(scene.label()))
}

fn spans(action: &SceneAction, phase: usize) -> bool {
    (action.start_phase as usize..=action.end_phase as usize).contains(&phase)
}

fn action_of(scene: &Scene, ord: u32) -> Option<&SceneAction> {
    scene.actions.get(usize::try_from(ord).ok()?)
}

fn fragment(scene: &Scene, quest: &str, phase: usize, edge: PhaseEdge) -> SceneStep {
    SceneStep::Fragment {
        scene: scene.form_key.clone(),
        quest: quest.to_owned(),
        phase,
        edge,
    }
}

/// A step of the run ended its quest; nothing more of the run happens.
#[derive(Debug)]
struct QuestEnded;

/// Where a run stands after it moved on.
enum Flow {
    Playing,
    Ended,
}

/// Applies the step at once; `QuestEnded` when its quest no longer runs after it.
fn emit(context: &mut Context<'_>, step: SceneStep) -> Result<(), QuestEnded> {
    if context.world.apply(step) {
        Ok(())
    } else {
        Err(QuestEnded)
    }
}

fn emit_stage(
    context: &mut Context<'_>,
    quest: &str,
    stage: Option<u16>,
) -> Result<(), QuestEnded> {
    stage.map_or(Ok(()), |stage| {
        emit(
            context,
            SceneStep::SetStage {
                quest: quest.to_owned(),
                stage,
            },
        )
    })
}
/// A uniform draw in `DMIN..DMAX`; one bound alone is the pause.
fn loop_pause(dialogue: &DialogueAction, random: &mut dyn RandomSource) -> f32 {
    match (dialogue.loop_min, dialogue.loop_max) {
        (Some(min), Some(max)) if min < max => min + random.unit() * (max - min),
        (Some(bound), _) | (None, Some(bound)) => bound,
        (None, None) => 0.0,
    }
}
