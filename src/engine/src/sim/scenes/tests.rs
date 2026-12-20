use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::{Context, SubscriberExt};

use super::*;
use crate::assets::db::conditions::{Comparand, CompareOp, Condition};
use crate::assets::db::scenes::{
    ActionType, DialogueAction, InfoResponse, Scene, SceneAction, SceneActionKind, SceneCatalog,
    ScenePhase, StartSceneTarget, TimerAction, TopicInfo, VoiceDefaults,
};
use crate::conditions::GET_STAGE_DONE;
use crate::conditions::test_support::{condition, number_param, record_param, with_params};
use crate::sim::pipboy::Sex;

const QUEST: &str = "01ED62:Fallout4.esm";
const SCENE: &str = "01F0F4:Fallout4.esm";
const OTHER_SCENE: &str = "06FAAC:Fallout4.esm";
const PLAYER_TOPIC: &str = "01F0F5:Fallout4.esm";
const PLAYER_INFO: &str = "01F0F8:Fallout4.esm";
const VOICE_TOPIC: &str = "01F0ED:Fallout4.esm";
const VOICE_INFO: &str = "01F0F2:Fallout4.esm";
const VAULT_VOICE: &str = "01ED63:Fallout4.esm";
const MARKER: &str = "01F0F9:Fallout4.esm";
const MARKER_POSITION: [f32; 3] = [221.9, -510.9, 42.6];
const MALE_VOICE: &str = "018DF4:Fallout4.esm";
const FEMALE_VOICE: &str = "018DF7:Fallout4.esm";
const PLAYER_ALIAS: i32 = 1;
const MARKER_ALIAS: i32 = 2;
const RELEASE_STAGE: u16 = 100;

struct FakeWorld {
    running: bool,
    /// The stage whose setting stops the quest.
    ending_stage: Option<u16>,
    applied: Vec<SceneStep>,
    stages_done: HashSet<u16>,
    actors: HashMap<i32, SceneActor>,
    sex: Sex,
}

impl Default for FakeWorld {
    fn default() -> Self {
        Self {
            running: true,
            ending_stage: None,
            applied: Vec::new(),
            stages_done: HashSet::new(),
            actors: HashMap::from([
                (PLAYER_ALIAS, SceneActor::Player),
                (
                    MARKER_ALIAS,
                    SceneActor::Reference {
                        key: MARKER.to_owned(),
                        position: Some(MARKER_POSITION),
                    },
                ),
            ]),
            sex: Sex::Male,
        }
    }
}

impl SceneWorld for FakeWorld {
    fn quest_running(&self, quest: &str) -> bool {
        self.running && quest == QUEST
    }

    fn conditions_hold(&self, _quest: &str, conditions: &[Condition], _owner: &str) -> bool {
        conditions.iter().all(|condition| {
            condition.function == GET_STAGE_DONE
                && condition
                    .param2
                    .num
                    .and_then(|stage| u16::try_from(stage).ok())
                    .is_some_and(|stage| self.stages_done.contains(&stage))
        })
    }

    fn actor(&self, _quest: &str, alias_id: i32) -> Option<SceneActor> {
        self.actors.get(&alias_id).cloned()
    }

    fn player_sex(&self) -> Sex {
        self.sex
    }

    fn apply(&mut self, step: SceneStep) -> bool {
        if !self.running {
            return false;
        }
        if let SceneStep::SetStage { stage, .. } = step
            && Some(stage) == self.ending_stage
        {
            self.running = false;
        }
        self.applied.push(step);
        self.running
    }
}

#[derive(Default)]
struct FakeLines {
    played: Vec<(SoundWaitToken, VoiceLineRequest)>,
    stopped: Vec<SoundWaitToken>,
    ends: Vec<(SoundWaitToken, SoundWaitEnd)>,
}

impl FakeLines {
    fn last_token(&self) -> SoundWaitToken {
        self.played.last().expect("a line was played").0
    }

    fn end_last(&mut self, end: SoundWaitEnd) {
        let token = self.last_token();
        self.ends.push((token, end));
    }
}

impl LinePlayer for FakeLines {
    fn play_line(&mut self, request: VoiceLineRequest) -> SoundWaitToken {
        let token = SoundWaitToken(self.played.len() as u64 + 1);
        self.played.push((token, request));
        token
    }

    fn stop_line(&mut self, token: SoundWaitToken) {
        self.stopped.push(token);
    }

    fn take_line_ends(&mut self) -> Vec<(SoundWaitToken, SoundWaitEnd)> {
        std::mem::take(&mut self.ends)
    }
}

struct Fixture {
    catalog: SceneCatalog,
    runner: SceneRunner,
    world: FakeWorld,
    lines: FakeLines,
}

impl Fixture {
    fn new(scenes: Vec<Scene>) -> Self {
        Self {
            catalog: SceneCatalog {
                scenes: scenes
                    .into_iter()
                    .map(|scene| (scene.form_key.clone(), scene))
                    .collect(),
                topics: HashMap::from([
                    (PLAYER_TOPIC.to_owned(), vec![info(PLAYER_INFO, None, &[1])]),
                    (
                        VOICE_TOPIC.to_owned(),
                        vec![info(VOICE_INFO, Some(VAULT_VOICE), &[1])],
                    ),
                ]),
                voice_defaults: VoiceDefaults {
                    player_male_voice: Some(MALE_VOICE.to_owned()),
                    player_female_voice: Some(FEMALE_VOICE.to_owned()),
                    dialogue_category: Some("0876BB:Fallout4.esm".to_owned()),
                },
            },
            runner: SceneRunner::with_seed(7),
            world: FakeWorld::default(),
            lines: FakeLines::default(),
        }
    }

    fn start(&mut self, scene: &str) -> Result<(), SceneError> {
        self.runner.start(&self.catalog, scene, &self.world)
    }

    fn stop(&mut self, scene: &str) -> Result<(), SceneError> {
        self.runner.stop(&self.catalog, scene)
    }

    fn advance(&mut self, dt: f32) -> Vec<SceneStep> {
        self.runner
            .advance(&self.catalog, dt, &mut self.world, &mut self.lines);
        std::mem::take(&mut self.world.applied)
    }
}

fn scene(form_key: &str, phases: Vec<ScenePhase>, actions: Vec<SceneAction>) -> Scene {
    Scene {
        form_key: form_key.to_owned(),
        editor_id: None,
        quest: Some(QUEST.to_owned()),
        flags: 0,
        stage_on_begin: None,
        stage_on_end: None,
        conditions: Vec::new(),
        phases,
        actions: actions
            .into_iter()
            .zip(0..)
            .map(|(action, ord)| SceneAction { ord, ..action })
            .collect(),
    }
}

fn phases(count: usize) -> Vec<ScenePhase> {
    vec![ScenePhase::default(); count]
}

fn action(phase: u32, alias_id: i32, kind: SceneActionKind) -> SceneAction {
    SceneAction {
        ord: 0,
        alias_id,
        flags: 0,
        start_phase: phase,
        end_phase: phase,
        kind,
    }
}

fn timer(phase: u32, seconds: f32) -> SceneAction {
    action(
        phase,
        PLAYER_ALIAS,
        SceneActionKind::Timer(TimerAction {
            max_seconds: Some(seconds),
            min_seconds: None,
            stage: None,
        }),
    )
}

fn dialogue(phase: u32, alias_id: i32, topic: &str) -> SceneAction {
    action(
        phase,
        alias_id,
        SceneActionKind::Dialogue(DialogueAction {
            topic: Some(topic.to_owned()),
            loop_min: None,
            loop_max: None,
            audio_output_override: None,
        }),
    )
}

fn info(form_key: &str, speaker_voice_type: Option<&str>, responses: &[u8]) -> TopicInfo {
    TopicInfo {
        form_key: form_key.to_owned(),
        flags: 0,
        conditions: Vec::new(),
        responses: responses
            .iter()
            .map(|&number| InfoResponse {
                number,
                stops_on_scene_end: false,
            })
            .collect(),
        speaker_voice_type: speaker_voice_type.map(str::to_owned),
        output_override: None,
    }
}

fn stage_done(stage: u16) -> Condition {
    with_params(
        condition(GET_STAGE_DONE, CompareOp::Equal, Comparand::Value(1.0)),
        record_param(QUEST),
        number_param(i64::from(stage)),
    )
}

fn set_stage(stage: u16) -> SceneStep {
    SceneStep::SetStage {
        quest: QUEST.to_owned(),
        stage,
    }
}

fn fragment(scene: &str, phase: usize, edge: PhaseEdge) -> SceneStep {
    SceneStep::Fragment {
        scene: scene.to_owned(),
        quest: QUEST.to_owned(),
        phase,
        edge,
    }
}

fn stages(steps: &[SceneStep]) -> Vec<u16> {
    steps
        .iter()
        .filter_map(|step| match step {
            SceneStep::SetStage { stage, .. } => Some(*stage),
            SceneStep::Fragment { .. } => None,
        })
        .collect()
}

#[test]
fn the_stages_and_fragments_of_each_phase_edge_come_in_the_inferred_order() {
    let mut cryo = scene(
        SCENE,
        vec![
            ScenePhase {
                stage_on_start: Some(10),
                stage_on_completion: Some(11),
                ..ScenePhase::default()
            },
            ScenePhase {
                stage_on_start: Some(20),
                stage_on_completion: Some(21),
                ..ScenePhase::default()
            },
        ],
        Vec::new(),
    );
    cryo.stage_on_begin = Some(1);
    cryo.stage_on_end = Some(99);
    let mut fixture = Fixture::new(vec![cryo]);

    fixture.start(SCENE).unwrap();
    let steps = fixture.advance(0.0);

    assert_eq!(
        steps,
        [
            set_stage(1),
            set_stage(10),
            fragment(SCENE, 0, PhaseEdge::Start),
            fragment(SCENE, 0, PhaseEdge::End),
            set_stage(11),
            set_stage(20),
            fragment(SCENE, 1, PhaseEdge::Start),
            fragment(SCENE, 1, PhaseEdge::End),
            set_stage(21),
            set_stage(99),
        ]
    );
    assert!(!fixture.runner.is_playing(SCENE));
}

#[test]
fn a_timer_holds_its_phase_for_its_game_seconds_and_sets_its_stage_when_it_ends() {
    let mut wait = timer(0, 0.1);
    if let SceneActionKind::Timer(timer) = &mut wait.kind {
        timer.stage = Some(30);
    }
    let mut cryo = scene(SCENE, phases(2), vec![wait]);
    cryo.phases[1].stage_on_start = Some(40);
    let mut fixture = Fixture::new(vec![cryo]);

    fixture.start(SCENE).unwrap();
    fixture.advance(0.0);
    let before = fixture.advance(0.05);
    let after = fixture.advance(0.06);

    assert_eq!(stages(&before), Vec::<u16>::new());
    assert_eq!(stages(&after), [30, 40]);
}

#[test]
fn the_player_speaks_at_the_listener_in_the_voice_of_the_player_sex() {
    for (sex, voice) in [(Sex::Male, MALE_VOICE), (Sex::Female, FEMALE_VOICE)] {
        let mut fixture = Fixture::new(vec![scene(
            SCENE,
            phases(1),
            vec![dialogue(0, PLAYER_ALIAS, PLAYER_TOPIC)],
        )]);
        fixture.world.sex = sex;

        fixture.start(SCENE).unwrap();
        fixture.advance(0.0);

        let requests: Vec<&VoiceLineRequest> =
            fixture.lines.played.iter().map(|(_, r)| r).collect();
        assert_eq!(
            requests,
            [&VoiceLineRequest {
                info: PLAYER_INFO.to_owned(),
                voice_type: voice.to_owned(),
                response_number: 1,
                source: LineSource::Listener,
                output_model: Some("087E40:Fallout4.esm".to_owned()),
                category: Some("0B0EA4:Fallout4.esm".to_owned()),
            }]
        );
    }
}

#[test]
fn a_speaker_line_takes_the_action_output_model_before_the_info_one() {
    let mut voice = dialogue(0, MARKER_ALIAS, VOICE_TOPIC);
    let mut fixture = Fixture::new(Vec::new());
    fixture.catalog.topics.get_mut(VOICE_TOPIC).unwrap()[0].output_override =
        Some("074E5A:Fallout4.esm".to_owned());
    fixture.catalog.scenes.insert(
        SCENE.to_owned(),
        scene(SCENE, phases(1), vec![voice.clone()]),
    );
    if let SceneActionKind::Dialogue(dialogue) = &mut voice.kind {
        dialogue.audio_output_override = Some("0AAAAA:Fallout4.esm".to_owned());
    }
    fixture.catalog.scenes.insert(
        OTHER_SCENE.to_owned(),
        scene(OTHER_SCENE, phases(1), vec![voice]),
    );

    fixture.start(SCENE).unwrap();
    fixture.start(OTHER_SCENE).unwrap();
    fixture.advance(0.0);

    let models: Vec<(Option<&str>, LineSource, &str)> = fixture
        .lines
        .played
        .iter()
        .map(|(_, request)| {
            (
                request.output_model.as_deref(),
                request.source,
                request.voice_type.as_str(),
            )
        })
        .collect();
    assert_eq!(
        models,
        [
            (
                Some("074E5A:Fallout4.esm"),
                LineSource::Speaker(MARKER_POSITION),
                VAULT_VOICE
            ),
            (
                Some("0AAAAA:Fallout4.esm"),
                LineSource::Speaker(MARKER_POSITION),
                VAULT_VOICE
            ),
        ]
    );
}

#[test]
fn a_refused_line_completes_its_action_and_ends_the_phase() {
    let mut cryo = scene(
        SCENE,
        phases(1),
        vec![dialogue(0, PLAYER_ALIAS, PLAYER_TOPIC)],
    );
    cryo.phases[0].stage_on_completion = Some(50);
    let mut fixture = Fixture::new(vec![cryo]);
    fixture.start(SCENE).unwrap();
    let while_speaking = fixture.advance(0.0);

    fixture.lines.end_last(SoundWaitEnd::Refused);
    let after_refusal = fixture.advance(0.0);

    assert_eq!(stages(&while_speaking), Vec::<u16>::new());
    assert_eq!(stages(&after_refusal), [50]);
    assert!(!fixture.runner.is_playing(SCENE));
}

#[test]
fn two_actions_of_one_phase_each_say_their_own_line_and_end_on_their_own() {
    let mut cryo = scene(
        SCENE,
        phases(1),
        vec![
            dialogue(0, PLAYER_ALIAS, PLAYER_TOPIC),
            dialogue(0, MARKER_ALIAS, VOICE_TOPIC),
        ],
    );
    cryo.phases[0].stage_on_completion = Some(50);
    let mut fixture = Fixture::new(vec![cryo]);
    fixture.start(SCENE).unwrap();
    fixture.advance(0.0);
    let played: Vec<(SoundWaitToken, String, LineSource)> = fixture
        .lines
        .played
        .iter()
        .map(|(token, request)| (*token, request.info.clone(), request.source))
        .collect();
    let [(player_line, ..), (marker_line, ..)] = played[..] else {
        panic!("two lines were played: {played:?}");
    };
    assert_eq!(
        played
            .iter()
            .map(|(_, info, source)| (info.as_str(), *source))
            .collect::<Vec<_>>(),
        [
            (PLAYER_INFO, LineSource::Listener),
            (VOICE_INFO, LineSource::Speaker(MARKER_POSITION)),
        ]
    );

    fixture
        .lines
        .ends
        .push((marker_line, SoundWaitEnd::Finished));
    let after_marker = fixture.advance(0.0);
    let playing_after_marker = fixture.runner.is_playing(SCENE);
    fixture
        .lines
        .ends
        .push((player_line, SoundWaitEnd::Finished));
    let after_player = fixture.advance(0.0);

    assert_eq!(stages(&after_marker), Vec::<u16>::new());
    assert!(playing_after_marker);
    assert_eq!(stages(&after_player), [50]);
    assert!(!fixture.runner.is_playing(SCENE));
}

#[test]
fn every_response_of_an_info_plays_in_turn_before_the_phase_ends() {
    let mut fixture = Fixture::new(vec![scene(
        SCENE,
        phases(1),
        vec![dialogue(0, PLAYER_ALIAS, PLAYER_TOPIC)],
    )]);
    fixture.catalog.topics.get_mut(PLAYER_TOPIC).unwrap()[0] = info(PLAYER_INFO, None, &[1, 2]);
    fixture.start(SCENE).unwrap();
    fixture.advance(0.0);

    fixture.lines.end_last(SoundWaitEnd::Finished);
    fixture.advance(0.0);
    let playing_second = fixture.runner.is_playing(SCENE);
    fixture.lines.end_last(SoundWaitEnd::Finished);
    fixture.advance(0.0);

    let numbers: Vec<u8> = fixture
        .lines
        .played
        .iter()
        .map(|(_, request)| request.response_number)
        .collect();
    assert_eq!(numbers, [1, 2]);
    assert!(playing_second);
    assert!(!fixture.runner.is_playing(SCENE));
}

#[test]
fn stop_mid_line_cuts_the_line_and_its_cut_moves_nothing_on() {
    let mut cryo = scene(
        SCENE,
        phases(1),
        vec![dialogue(0, PLAYER_ALIAS, PLAYER_TOPIC)],
    );
    cryo.phases[0].stage_on_completion = Some(50);
    cryo.stage_on_end = Some(55);
    let mut fixture = Fixture::new(vec![cryo]);
    fixture.start(SCENE).unwrap();
    fixture.advance(0.0);
    let line = fixture.lines.last_token();

    fixture.stop(SCENE).unwrap();
    let stopping = fixture.runner.is_playing(SCENE);
    let at_stop = fixture.advance(0.0);
    fixture.lines.ends.push((line, SoundWaitEnd::Cut));
    let after_cut = fixture.advance(0.0);

    assert!(!stopping);
    assert_eq!(fixture.lines.stopped, [line]);
    assert_eq!(at_stop, []);
    assert_eq!(after_cut, []);
    assert_eq!(fixture.lines.played.len(), 1);
}

#[derive(Default)]
struct LogMessage(String);

impl Visit for LogMessage {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

struct Warnings(Arc<Mutex<Vec<String>>>);

impl<S: Subscriber> Layer<S> for Warnings {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        if *event.metadata().level() == Level::WARN {
            let mut message = LogMessage::default();
            event.record(&mut message);
            self.0.lock().unwrap().push(message.0);
        }
    }
}

fn warnings_of(run: impl FnOnce()) -> Vec<String> {
    let warnings = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::registry().with(Warnings(Arc::clone(&warnings)));
    tracing::subscriber::with_default(subscriber, run);
    std::mem::take(&mut *warnings.lock().unwrap())
}

#[test]
fn an_unimplemented_action_type_warns_once_per_scene_and_type_and_its_phase_ends_without_it() {
    let package = || action(0, PLAYER_ALIAS, SceneActionKind::Other(ActionType::Package));
    let mut cryo = scene(SCENE, phases(1), vec![package(), package()]);
    cryo.editor_id = Some("UnknownTypeScene".to_owned());
    cryo.stage_on_end = Some(55);
    let mut fixture = Fixture::new(vec![cryo]);
    let mut runs = Vec::new();

    let warnings = warnings_of(|| {
        for _ in 0..2 {
            fixture.start(SCENE).unwrap();
            runs.push(stages(&fixture.advance(0.0)));
        }
    });

    assert_eq!(
        warnings,
        [format!(
            "scene UnknownTypeScene {SCENE}: action type Package is not implemented, its phase will end without it"
        )]
    );
    assert_eq!(runs, [[55], [55]]);
}

#[test]
fn a_missing_scene_cannot_be_started_or_stopped() {
    let mut fixture = Fixture::new(Vec::new());

    assert_eq!(
        fixture.start(SCENE),
        Err(SceneError::UnknownScene(SCENE.to_owned()))
    );
    assert_eq!(
        fixture.stop(SCENE),
        Err(SceneError::UnknownScene(SCENE.to_owned()))
    );
    assert!(!fixture.runner.is_playing(SCENE));
    assert_eq!(fixture.advance(1.0), []);
}

#[test]
fn a_scene_of_a_quest_that_is_not_running_does_not_start() {
    let mut fixture = Fixture::new(vec![scene(SCENE, phases(1), Vec::new())]);
    fixture.world.running = false;

    assert_eq!(
        fixture.start(SCENE),
        Err(SceneError::QuestNotRunning {
            scene: SCENE.to_owned(),
            quest: QUEST.to_owned()
        })
    );
    assert!(!fixture.runner.is_playing(SCENE));
}

#[test]
fn a_looping_line_repeats_after_its_pause_until_the_completion_condition_holds() {
    let mut looping = dialogue(1, MARKER_ALIAS, VOICE_TOPIC);
    looping.flags = 0x1_0000;
    if let SceneActionKind::Dialogue(dialogue) = &mut looping.kind {
        dialogue.loop_min = Some(20.0);
        dialogue.loop_max = Some(30.0);
    }
    let mut cryo = scene(SCENE, phases(2), vec![timer(0, 12.0), looping]);
    cryo.phases[1].completion_conditions = vec![stage_done(RELEASE_STAGE)];
    let mut fixture = Fixture::new(vec![cryo]);
    fixture.start(SCENE).unwrap();
    fixture.advance(0.0);

    fixture.advance(11.9);
    let before_timer = fixture.lines.played.len();
    fixture.advance(0.2);
    let after_timer = fixture.lines.played.len();
    fixture.lines.end_last(SoundWaitEnd::Finished);
    fixture.advance(19.9);
    let within_pause = fixture.lines.played.len();
    fixture.advance(10.2);
    let after_pause = fixture.lines.played.len();
    fixture.world.stages_done.insert(RELEASE_STAGE);
    fixture.advance(0.0);

    assert_eq!(
        (before_timer, after_timer, within_pause, after_pause),
        (0, 1, 1, 2)
    );
    assert!(!fixture.runner.is_playing(SCENE));
}

/// `001_ExitCryoScene` of `DialogueVault111` on the converted install: `Alias_CryoPod` (alias 5)
/// holds the player's pod when the scene starts, stage 40 follows the 0.1 s timer of phase 0,
/// and the player's line of phase 1 is asked for. Run with `OPENFO4_INSTALL_DIR=<install> cargo
/// test --lib real_install_exit_cryo -- --ignored`.
#[test]
#[ignore = "needs a converted installation with the scene tables (OPENFO4_INSTALL_DIR)"]
fn real_install_exit_cryo_scene_starts_with_the_cryo_pod_alias_filled() {
    use crate::sim::{AliasKey, QuestKey, ScriptContext};

    const PLAYER_POD: &str = "04A011:Fallout4.esm";
    const CRYO_POD_ALIAS: u32 = 5;
    let mut sim = crate::rendering::script_link_access::installed_new_game_world();
    let scripts = ScriptContext::without_scripts();
    let mut lines = FakeLines::default();

    sim.scene_start(SCENE, &scripts).unwrap();
    let cryo_pod = sim
        .ref_alias_get_reference(&AliasKey::new(QuestKey::new(QUEST), CRYO_POD_ALIAS))
        .unwrap()
        .map(|reference| reference.key.as_str().to_owned());
    let mut advance = |dt| {
        let mut steps = Vec::new();
        sim.advance_scenes(dt, &scripts, &mut lines, &mut |_, step| {
            steps.push(step.clone());
        });
        steps
    };
    let at_start = advance(0.0);
    let after_timer = advance(0.11);

    assert_eq!(cryo_pod.as_deref(), Some(PLAYER_POD));
    assert!(sim.scene_is_playing(SCENE).unwrap());
    assert_eq!(stages(&at_start), Vec::<u16>::new());
    assert_eq!(stages(&after_timer), [40]);
    let infos: Vec<(&str, &str)> = lines
        .played
        .iter()
        .map(|(_, request)| (request.info.as_str(), request.voice_type.as_str()))
        .collect();
    assert_eq!(infos, [(PLAYER_INFO, MALE_VOICE)]);
}

#[test]
fn a_start_scene_action_starts_its_target_at_its_phase_and_completes_at_once() {
    let start = action(
        0,
        MARKER_ALIAS,
        SceneActionKind::StartScene(vec![StartSceneTarget {
            scene: Some(OTHER_SCENE.to_owned()),
            phase_index: Some(1),
            conditions: Vec::new(),
        }]),
    );
    let mut cryo = scene(SCENE, phases(1), vec![start]);
    cryo.stage_on_end = Some(55);
    let mut looping = scene(OTHER_SCENE, phases(2), Vec::new());
    looping.phases[0].stage_on_start = Some(60);
    looping.phases[1].stage_on_start = Some(61);
    looping.phases[1].completion_conditions = vec![stage_done(RELEASE_STAGE)];
    let mut fixture = Fixture::new(vec![cryo, looping]);
    fixture.start(SCENE).unwrap();

    let first = fixture.advance(0.0);
    let target_playing = fixture.runner.is_playing(OTHER_SCENE);
    let second = fixture.advance(0.0);

    assert_eq!(stages(&first), [55]);
    assert!(target_playing);
    assert_eq!(stages(&second), [61]);
    assert!(fixture.runner.is_playing(OTHER_SCENE));
}

#[test]
fn a_line_cut_from_outside_ends_the_scene_as_stopped_without_a_stage() {
    let mut aside = dialogue(0, MARKER_ALIAS, VOICE_TOPIC);
    aside.flags = 0x8_0000;
    let mut cryo = scene(
        SCENE,
        phases(2),
        vec![dialogue(0, PLAYER_ALIAS, PLAYER_TOPIC), aside],
    );
    cryo.phases[0].stage_on_completion = Some(50);
    cryo.phases[1].stage_on_start = Some(60);
    cryo.stage_on_end = Some(55);
    let mut fixture = Fixture::new(vec![cryo]);
    fixture.start(SCENE).unwrap();
    fixture.advance(0.0);
    let tokens: Vec<SoundWaitToken> = fixture.lines.played.iter().map(|(t, _)| *t).collect();
    let [player_line, marker_line] = tokens[..] else {
        panic!("two lines were played: {tokens:?}");
    };

    fixture.lines.ends.push((player_line, SoundWaitEnd::Cut));
    let mut after_cut = Vec::new();
    let warnings = warnings_of(|| after_cut = fixture.advance(0.0));

    assert_eq!(after_cut, []);
    assert_eq!(fixture.lines.stopped, [marker_line]);
    assert!(!fixture.runner.is_playing(SCENE));
    assert_eq!(
        warnings,
        [format!(
            "scenes: a line of scene {SCENE} was cut; the scene ends as stopped"
        )]
    );
}

#[test]
fn a_scene_that_stops_on_quest_end_ends_as_stopped_when_its_quest_stops() {
    let mut stopping = scene(
        SCENE,
        phases(1),
        vec![dialogue(0, PLAYER_ALIAS, PLAYER_TOPIC)],
    );
    stopping.flags = Scene::STOP_ON_QUEST_END;
    stopping.stage_on_end = Some(55);
    let mut going_on = scene(OTHER_SCENE, phases(1), vec![timer(0, 10.0)]);
    going_on.stage_on_end = Some(56);
    let mut fixture = Fixture::new(vec![stopping, going_on]);
    fixture.start(SCENE).unwrap();
    fixture.start(OTHER_SCENE).unwrap();
    fixture.advance(0.0);
    let line = fixture.lines.last_token();

    fixture.world.running = false;
    let steps = fixture.advance(0.0);

    assert_eq!(steps, []);
    assert_eq!(fixture.lines.stopped, [line]);
    assert!(!fixture.runner.is_playing(SCENE));
    assert!(fixture.runner.is_playing(OTHER_SCENE));
}

#[test]
fn every_set_scene_flag_the_runner_does_not_honour_warns_once_per_scene_and_flag() {
    let mut flagged = scene(SCENE, phases(1), Vec::new());
    flagged.editor_id = Some("FlagScene".to_owned());
    flagged.flags = 0x1 | Scene::STOP_ON_QUEST_END | 0x20 | 0x1_0000;
    let mut fixture = Fixture::new(vec![flagged]);

    let warnings = warnings_of(|| {
        for _ in 0..2 {
            fixture.start(SCENE).unwrap();
            fixture.advance(0.0);
        }
    });

    assert_eq!(
        warnings,
        [
            format!(
                "scene FlagScene {SCENE}: flag 0 \"Begin on Quest Start\" is set but not honoured"
            ),
            format!(
                "scene FlagScene {SCENE}: flag 5 \"Has Player Dialogue\" is set but not honoured"
            ),
            format!("scene FlagScene {SCENE}: flag 16 \"Unknown 16\" is set but not honoured"),
        ]
    );
}

#[test]
fn a_playing_scene_refuses_to_start_again_also_from_its_own_start_scene_action() {
    let restart = action(
        0,
        MARKER_ALIAS,
        SceneActionKind::StartScene(vec![StartSceneTarget {
            scene: Some(SCENE.to_owned()),
            phase_index: None,
            conditions: Vec::new(),
        }]),
    );
    let mut cryo = scene(SCENE, phases(1), vec![restart]);
    cryo.stage_on_begin = Some(1);
    cryo.stage_on_end = Some(55);
    let mut fixture = Fixture::new(vec![cryo]);
    fixture.start(SCENE).unwrap();
    let second_start = fixture.start(SCENE);

    let mut first = Vec::new();
    let warnings = warnings_of(|| first = fixture.advance(0.0));
    let second = fixture.advance(0.0);

    assert_eq!(
        second_start,
        Err(SceneError::AlreadyPlaying(SCENE.to_owned()))
    );
    assert_eq!(stages(&first), [1, 55]);
    assert_eq!(
        warnings,
        [format!(
            "scenes: {SCENE} cannot start {SCENE}: scene {SCENE} cannot start: it is playing already"
        )]
    );
    assert_eq!(second, []);
    assert!(!fixture.runner.is_playing(SCENE));
}

#[test]
fn a_scene_stopped_before_its_first_advance_sets_no_stage() {
    let mut cryo = scene(SCENE, phases(1), vec![timer(0, 10.0)]);
    cryo.stage_on_begin = Some(1);
    cryo.stage_on_end = Some(55);
    let mut fixture = Fixture::new(vec![cryo]);

    fixture.start(SCENE).unwrap();
    fixture.stop(SCENE).unwrap();
    let steps = fixture.advance(0.0);

    assert_eq!(steps, []);
    assert!(!fixture.runner.is_playing(SCENE));
}

#[test]
fn a_pending_start_whose_quest_stops_before_the_advance_ends_as_stopped_without_a_stage() {
    let mut cryo = scene(SCENE, phases(1), vec![timer(0, 10.0)]);
    cryo.stage_on_begin = Some(7);
    let mut fixture = Fixture::new(vec![cryo]);
    fixture.start(SCENE).unwrap();

    fixture.world.running = false;
    let mut steps = Vec::new();
    let warnings = warnings_of(|| steps = fixture.advance(0.0));

    assert_eq!(steps, []);
    assert!(!fixture.runner.is_playing(SCENE));
    assert_eq!(
        warnings,
        [format!(
            "scene {SCENE}: its quest {QUEST} stopped before the scene began; it ends as stopped"
        )]
    );
}

#[test]
fn a_line_that_finishes_as_its_scene_stops_plays_no_further_response() {
    let stop_by_quest = |fixture: &mut Fixture| fixture.world.running = false;
    let stop_by_request = |fixture: &mut Fixture| fixture.stop(SCENE).unwrap();
    for stop in [&stop_by_quest as &dyn Fn(&mut Fixture), &stop_by_request] {
        let mut cryo = scene(
            SCENE,
            phases(1),
            vec![dialogue(0, PLAYER_ALIAS, PLAYER_TOPIC)],
        );
        cryo.flags = Scene::STOP_ON_QUEST_END;
        let mut fixture = Fixture::new(vec![cryo]);
        fixture.catalog.topics.get_mut(PLAYER_TOPIC).unwrap()[0] = info(PLAYER_INFO, None, &[1, 2]);
        fixture.start(SCENE).unwrap();
        fixture.advance(0.0);
        let line = fixture.lines.last_token();

        fixture.lines.end_last(SoundWaitEnd::Finished);
        stop(&mut fixture);
        let steps = fixture.advance(0.0);

        assert_eq!(steps, []);
        assert_eq!(fixture.lines.played.len(), 1);
        assert_eq!(fixture.lines.stopped, [line]);
        assert!(!fixture.runner.is_playing(SCENE));
    }
}

#[test]
fn a_line_left_by_a_retired_phase_is_still_cut_by_stop() {
    let mut aside = dialogue(0, PLAYER_ALIAS, PLAYER_TOPIC);
    aside.flags = 0x8_0000;
    let mut fixture = Fixture::new(vec![scene(SCENE, phases(2), vec![aside, timer(1, 10.0)])]);
    fixture.start(SCENE).unwrap();
    fixture.advance(0.0);
    let line = fixture.lines.last_token();

    fixture.stop(SCENE).unwrap();
    fixture.advance(0.0);

    assert_eq!(fixture.lines.stopped, [line]);
}

#[test]
fn the_end_of_a_scene_stops_only_the_lines_marked_stop_on_scene_end() {
    let ignored = |mut action: SceneAction| {
        action.flags = 0x8_0000;
        action
    };
    let mut fixture = Fixture::new(vec![scene(
        SCENE,
        phases(1),
        vec![
            ignored(dialogue(0, PLAYER_ALIAS, PLAYER_TOPIC)),
            ignored(dialogue(0, MARKER_ALIAS, VOICE_TOPIC)),
        ],
    )]);
    fixture.catalog.topics.get_mut(PLAYER_TOPIC).unwrap()[0].responses[0].stops_on_scene_end = true;
    fixture.start(SCENE).unwrap();

    fixture.advance(0.0);

    let tokens: Vec<SoundWaitToken> = fixture.lines.played.iter().map(|(t, _)| *t).collect();
    assert_eq!(tokens.len(), 2);
    assert_eq!(fixture.lines.stopped, [tokens[0]]);
    assert!(!fixture.runner.is_playing(SCENE));
}

#[test]
fn every_set_phase_flag_warns_once_per_scene_phase_and_flag() {
    let mut flagged = scene(SCENE, phases(2), Vec::new());
    flagged.editor_id = Some("FlagScene".to_owned());
    flagged.phases[1].flags = 0x1 | 0x4;
    let mut fixture = Fixture::new(vec![flagged]);

    let warnings = warnings_of(|| {
        for _ in 0..2 {
            fixture.start(SCENE).unwrap();
            fixture.advance(0.0);
        }
    });

    assert_eq!(
        warnings,
        [
            format!(
                "scene FlagScene {SCENE} phase 1: flag 0 \"Start - WalkAway Phase\" is set but not honoured"
            ),
            format!(
                "scene FlagScene {SCENE} phase 1: flag 2 \"Start - Inherit In Templated Scenes\" is set but not honoured"
            ),
        ]
    );
}

#[test]
fn nothing_of_a_scene_happens_after_the_stage_that_ends_its_quest() {
    let mut cryo = scene(
        SCENE,
        phases(2),
        vec![
            dialogue(0, PLAYER_ALIAS, PLAYER_TOPIC),
            dialogue(1, MARKER_ALIAS, VOICE_TOPIC),
        ],
    );
    cryo.stage_on_begin = Some(90);
    cryo.phases[0].stage_on_start = Some(10);
    cryo.stage_on_end = Some(55);
    let mut fixture = Fixture::new(vec![cryo]);
    fixture.world.ending_stage = Some(90);
    fixture.start(SCENE).unwrap();

    let steps = fixture.advance(0.0);

    assert_eq!(steps, [set_stage(90)]);
    assert_eq!(fixture.lines.played.len(), 0);
    assert!(!fixture.runner.is_playing(SCENE));
}

#[test]
fn a_stage_that_ends_the_quest_mid_scene_cuts_its_lines_and_sets_nothing_after_it() {
    let mut aside = dialogue(0, PLAYER_ALIAS, PLAYER_TOPIC);
    aside.flags = 0x8_0000;
    let mut cryo = scene(SCENE, phases(2), vec![aside, timer(1, 10.0)]);
    cryo.phases[0].stage_on_completion = Some(90);
    cryo.phases[1].stage_on_start = Some(60);
    let mut fixture = Fixture::new(vec![cryo]);
    fixture.world.ending_stage = Some(90);
    fixture.start(SCENE).unwrap();

    let steps = fixture.advance(0.0);

    assert_eq!(
        steps,
        [
            fragment(SCENE, 0, PhaseEdge::Start),
            fragment(SCENE, 0, PhaseEdge::End),
            set_stage(90),
        ]
    );
    assert_eq!(fixture.lines.stopped, [fixture.lines.last_token()]);
    assert!(!fixture.runner.is_playing(SCENE));
}
