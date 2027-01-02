use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use super::*;
use crate::assets::db::quest_world::{PlacedReferenceRow, QuestWorldRows};
use crate::assets::db::quests::{Alias, AliasFill, AliasKind, Quest, QuestCatalog, QuestStage};
use crate::assets::db::scenes::{
    DialogueAction, InfoResponse, Scene, SceneAction, SceneActionKind, SceneCatalog, ScenePhase,
    TopicInfo,
};
use crate::assets::db::voice_files::tests::voice_tables;
use crate::audio::test_support::MockAudio;
use crate::audio::test_support::scene_voice::{CATEGORY, FILE, MODEL, OTHER_FILE, VoiceAudio};
use crate::rendering::script_link::ScriptLink;
use crate::rendering::world_streamer::EnableOverlay;
use crate::sim::scenes::{LinePlayer, SoundWaitEnd, SoundWaitToken};
use crate::sim::test_world::flat_world;
use crate::sim::{QuestKey, RefTypes, ScriptContext, SimWorld, WorldFacts};

const INFO: &str = "info-key";
const SPEAKER: &str = "speaker-key";
const QUEST: &str = "neutral-quest";
const SCENE: &str = "neutral-scene";
const REFERENCE: &str = "neutral-reference";
const TOPIC: &str = "neutral-topic";
const ALIAS: u32 = 8;
const NEXT_PHASE_STAGE: u16 = 11;

pub(in crate::rendering) const OPEN: LineFrame = LineFrame {
    phase: Phase::InGame,
    released: true,
    menu_open: false,
    dt: 1.0,
};

pub(in crate::rendering) fn data() -> VoiceLineData {
    data_with_first_file(FILE)
}

fn data_with_first_file(first: &str) -> VoiceLineData {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    voice_tables(&conn);
    for (response, file) in [(2, first), (3, OTHER_FILE)] {
        conn.execute(
            "UPDATE voice_files SET file_key = ? WHERE response_number = ?",
            rusqlite::params![file, response],
        )
        .unwrap();
    }
    VoiceLineData::from_connection(&conn).unwrap()
}

pub(in crate::rendering) fn request() -> VoiceLineRequest {
    VoiceLineRequest {
        info: INFO.into(),
        voice_type: SPEAKER.into(),
        response_number: 2,
        source: LineSource::Speaker([1.0, 2.0, 3.0]),
        output_model: None,
        category: None,
    }
}

#[test]
fn a_line_from_a_place_takes_the_3d_model_and_stands_there() {
    let plan = plan_scene_line(&data(), &request()).unwrap();

    assert_eq!(
        plan,
        LinePlan {
            file_key: FILE.into(),
            output_model: MODEL.into(),
            category: CATEGORY.into(),
            source: Some(Vec3::new(1.0, 2.0, 3.0)),
        }
    );
}

#[test]
fn generated_voice_starts() {
    let fixture = VoiceAudio::new();
    let (mut audio, _) = fixture.system(false);
    let mut timing = fixture.resolver(false);
    let started = start_line(
        Some(&mut audio),
        Some(&mut timing),
        Some(&data()),
        &request(),
    );

    assert!(
        matches!(started, Ok(started) if started.instance.is_some_and(|id| audio.is_script_sound_live(id)))
    );
}

#[test]
fn voice_resolves_mix_records_not_referenced_by_animation_descriptors() {
    use crate::assets::db::test_support::database_with;
    use crate::audio::clock::AudioClock;
    use crate::audio::events::EventKind;
    use crate::audio::test_support::{SAMPLE_RATE, SEED, memory_sink};

    let db = database_with(
        "INSERT INTO voice_types (form_key, editor_id) VALUES ('speaker-key', 'NeutralFolder');
         INSERT INTO voice_files VALUES ('info-key', 'NeutralFolder', 2, 'sound/generated/line.flac');
         INSERT INTO default_object_slots VALUES
            ('neutral-manager', 'DDSC', 'mix-category'),
            ('neutral-manager', 'DOP2', 'spatial-model'),
            ('neutral-manager', 'DOP3', 'flat-model');
         INSERT INTO sound_categories (form_key, parent, static_attenuation) VALUES
            ('mix-category', NULL, 0.5),
            ('unreferenced-cycle', 'unreferenced-cycle', 1.0);
         INSERT INTO sound_output_models (form_key, output_type, static_attenuation_db) VALUES
            ('spatial-model', 1, 3.0), ('override-model', 1, 7.0);
         INSERT INTO sound_output_channels (model, ord, speaker, percent) VALUES
            ('spatial-model', 0, 'L', 100), ('spatial-model', 0, 'R', 100),
            ('override-model', 0, 'L', 50), ('override-model', 0, 'R', 50);
         INSERT INTO sound_descriptors (form_key, editor_id, descriptor_type, freq_shift_pct,
             freq_variance_pct, priority, db_variance, static_attenuation_centidb, looping_flags)
         VALUES ('independent-descriptor', 'NeutralAnnotation', 0x1EEF540A, 0, 0, 0, 0, 0, 0);",
    );
    let catalog = db.get_animation_sound_catalog();
    assert!(
        catalog.is_ok(),
        "an unrelated category cannot disable the catalog"
    );
    let catalog = catalog.unwrap();
    assert_eq!(catalog.sounds.descriptors.len(), 1);
    let data = db.get_voice_lines().unwrap();
    let fixture = VoiceAudio::new();
    let (mut audio, _) = fixture.system(false);
    audio.set_sound_resolver(LazySoundResolver::new(catalog, fixture.audio_dir(), SEED));
    let clock = AudioClock::started(SAMPLE_RATE);
    let (sink, events) = memory_sink();
    audio.set_event_sink(Box::new(sink), clock);

    for (model, attenuation, channel_share) in
        [(None, 3.0, 1.0_f32), (Some("override-model"), 7.0, 0.5)]
    {
        let request = VoiceLineRequest {
            output_model: model.map(str::to_owned),
            ..request()
        };
        let result = start_line(Some(&mut audio), None, Some(&data), &request);
        assert!(result.is_ok(), "model {model:?}: {result:?}");
        let gain = events
            .events()
            .into_iter()
            .rfind(|event| event.kind == EventKind::Play)
            .and_then(|event| event.gain_db);
        let expected = 20.0 * (channel_share * 0.5).log10() - attenuation;
        assert!(gain.is_some_and(|gain| (gain - expected).abs() < 0.001));
    }
}

#[test]
fn audio_menu_open_matches_inputs() {
    assert!(audio_menu_open(Phase::InGame, true));
    assert!(audio_menu_open(Phase::MainMenu, false));
    assert!(!audio_menu_open(Phase::InGame, false));
}

#[test]
fn line_frame_gathers_facts() {
    let frame = line_frame(Phase::Revealing, true, true, 0.25);
    assert_eq!(frame.phase, Phase::Revealing);
    assert!(frame.released && frame.menu_open);
    assert!((frame.dt - 0.25).abs() < f32::EPSILON);
}

#[test]
fn listener_request_is_refused() {
    let request = VoiceLineRequest {
        source: LineSource::Listener,
        ..request()
    };

    assert!(matches!(
        plan_scene_line(&data(), &request),
        Err(LineFailure::Listener)
    ));
}

#[test]
fn line_failures_log_once_except_not_started() {
    let mut log = LineFailureLog::default();
    let mut messages = Vec::new();
    let request = request();
    let next = VoiceLineRequest {
        response_number: request.response_number + 1,
        ..request.clone()
    };
    let last = VoiceLineRequest {
        response_number: next.response_number + 1,
        ..request.clone()
    };
    let mut emit = |message: &str| messages.push(message.to_owned());
    log_line_failure(&mut log, &request, &LineFailure::NoVoiceData, &mut emit);
    log_line_failure(&mut log, &request, &LineFailure::NoTimingData, &mut emit);
    log_line_failure(&mut log, &next, &LineFailure::Listener, &mut emit);
    log_line_failure(&mut log, &last, &LineFailure::NotStarted, &mut emit);

    assert_eq!(messages.len(), 2);
    assert!(messages[0].contains(INFO) && messages[0].contains("voice data is not loaded"));
    assert!(messages[1].contains("listener-sourced lines are not supported"));
    assert!(!log.contains(&(INFO.to_ascii_uppercase(), last.response_number)));
}

#[test]
fn no_device_uses_file_timing() {
    let fixture = VoiceAudio::new();
    let mut timing = fixture.resolver(true);
    let started = start_line(
        None::<&mut MockAudio>,
        Some(&mut timing),
        Some(&data()),
        &request(),
    );

    assert!(matches!(
        started,
        Ok(StartedLine {
            instance: None,
            duration: Some(duration),
            pauses_in_menus: true,
        }) if (duration - 1.0).abs() < f32::EPSILON
    ));
}

#[test]
fn no_device_refuses_missing_or_unreadable_file() {
    let fixture = VoiceAudio::new();
    let mut timing = fixture.resolver(false);
    let absent = "sound/generated/absent.flac";
    let invalid = "sound/generated/unreadable.flac";
    std::fs::write(fixture.audio_dir().join(invalid), b"invalid audio").unwrap();

    for file in [absent, invalid] {
        let started = start_line(
            None::<&mut MockAudio>,
            Some(&mut timing),
            Some(&data_with_first_file(file)),
            &request(),
        );
        assert!(matches!(started, Err(LineFailure::Timing(_))));
    }
}

#[test]
fn bridge_finishes_started_line() {
    let fixture = VoiceAudio::new();
    let (mut audio, _) = fixture.system(false);
    let data = data();
    let mut log = LineFailureLog::default();
    let mut lines = LineWaits::default();
    let token = lines.play_line(request());
    let half = LineFrame { dt: 0.5, ..OPEN };

    drive_line_frame(
        &mut lines,
        OPEN,
        Some(&data),
        Some(&mut audio),
        None,
        &mut log,
    );
    assert_eq!(audio.live_script_sounds(), 1);
    assert_eq!(
        lines.take_line_ends(),
        [] as [(SoundWaitToken, SoundWaitEnd); 0]
    );
    drive_line_frame(
        &mut lines,
        half,
        Some(&data),
        Some(&mut audio),
        None,
        &mut log,
    );
    assert_eq!(
        lines.take_line_ends(),
        [] as [(SoundWaitToken, SoundWaitEnd); 0]
    );
    drive_line_frame(
        &mut lines,
        half,
        Some(&data),
        Some(&mut audio),
        None,
        &mut log,
    );

    assert_eq!(lines.take_line_ends(), [(token, SoundWaitEnd::Finished)]);
}

#[test]
fn bridge_stops_active_instance() {
    let fixture = VoiceAudio::new();
    let (mut audio, _) = fixture.system(false);
    let data = data();
    let mut log = LineFailureLog::default();
    let mut lines = LineWaits::default();
    let token = lines.play_line(request());
    drive_line_frame(
        &mut lines,
        OPEN,
        Some(&data),
        Some(&mut audio),
        None,
        &mut log,
    );
    assert_eq!(audio.live_script_sounds(), 1);
    lines.stop_line(token);

    drive_line_frame(
        &mut lines,
        OPEN,
        Some(&data),
        Some(&mut audio),
        None,
        &mut log,
    );

    assert_eq!(audio.live_script_sounds(), 0);
    assert_eq!(lines.take_line_ends(), [(token, SoundWaitEnd::Cut)]);
}

#[test]
fn failed_start_is_refused_once() {
    let mut story = SceneStory::new();
    let mut lines = RecordingLines::default();
    let mut log = LineFailureLog::default();
    story.advance(&mut lines);
    let token = lines.last_started;
    assert!(token.is_some());
    assert!(!story.next_phase_ran());

    drive_line_frame::<kira::backend::mock::MockBackend>(
        &mut lines.queue,
        OPEN,
        None,
        None,
        None,
        &mut log,
    );
    story.advance(&mut lines);

    assert_eq!(lines.ends, [(token.unwrap(), SoundWaitEnd::Refused)]);
    assert!(story.next_phase_ran());
    story.advance(&mut lines);
    assert_eq!(lines.ends, [] as [(SoundWaitToken, SoundWaitEnd); 0]);
}

#[test]
fn bridge_logs_a_failed_start_once() {
    use crate::audio::test_support::SharedBuffer;

    let messages = SharedBuffer::default();
    let _capture = messages.capture(&format!("{LOG_TARGET}=error"));
    let mut lines = LineWaits::default();
    let mut log = LineFailureLog::default();
    for _ in 0..2 {
        lines.play_line(request());
        drive_line_frame::<kira::backend::mock::MockBackend>(
            &mut lines, OPEN, None, None, None, &mut log,
        );
    }

    assert_eq!(
        messages.drain().matches("voice data is not loaded").count(),
        1
    );
}

#[test]
fn world_exit_lets_the_scene_go_on() {
    let fixture = VoiceAudio::new();
    let (mut audio, _) = fixture.system(false);
    let data = data();
    let mut log = LineFailureLog::default();
    let mut story = SceneStory::new();
    let mut link = ScriptLink::off(EnableOverlay::default());
    let mut lines = RecordingLines::default();
    story.advance(&mut lines);
    std::mem::swap(link.line_waits_mut(), &mut lines.queue);
    drive_line_frame(
        link.line_waits_mut(),
        OPEN,
        Some(&data),
        Some(&mut audio),
        None,
        &mut log,
    );
    assert_eq!(audio.live_script_sounds(), 1);
    assert!(!story.next_phase_ran());
    link.sounds_cut();
    drive_line_frame(
        link.line_waits_mut(),
        LineFrame {
            phase: Phase::Loading,
            ..OPEN
        },
        Some(&data),
        Some(&mut audio),
        None,
        &mut log,
    );
    assert_eq!(audio.live_script_sounds(), 0);
    assert!(log.is_empty());
    drive_line_frame(
        link.line_waits_mut(),
        OPEN,
        Some(&data),
        Some(&mut audio),
        None,
        &mut log,
    );
    std::mem::swap(link.line_waits_mut(), &mut lines.queue);
    story.advance(&mut lines);

    assert_eq!(
        lines.ends,
        [(lines.last_started.unwrap(), SoundWaitEnd::Refused)]
    );
    assert!(story.next_phase_ran());
}

#[derive(Default)]
struct RecordingLines {
    queue: LineWaits,
    last_started: Option<SoundWaitToken>,
    ends: Vec<(SoundWaitToken, SoundWaitEnd)>,
}

impl LinePlayer for RecordingLines {
    fn play_line(&mut self, request: VoiceLineRequest) -> SoundWaitToken {
        let token = self.queue.play_line(request);
        self.last_started = Some(token);
        token
    }

    fn stop_line(&mut self, token: SoundWaitToken) {
        self.queue.stop_line(token);
    }

    fn take_line_ends(&mut self) -> Vec<(SoundWaitToken, SoundWaitEnd)> {
        let ends = self.queue.take_line_ends();
        self.ends.clone_from(&ends);
        ends
    }
}

pub(in crate::rendering) struct SceneStory {
    pub(in crate::rendering) sim: SimWorld,
}

impl SceneStory {
    pub(in crate::rendering) fn new() -> Self {
        let mut sim = flat_world();
        let catalog = Arc::new(scene_catalog());
        sim.install_world_facts(WorldFacts::build(
            &QuestWorldRows {
                references: vec![PlacedReferenceRow {
                    form_key: REFERENCE.into(),
                    base: "neutral-base".into(),
                    cell: None,
                    persistent: true,
                    initially_hidden: false,
                    record_flags: None,
                    position: Some([1.0, 2.0, 3.0]),
                }],
                ..QuestWorldRows::default()
            },
            &catalog,
        ));
        sim.install_quests(catalog, RefTypes::default());
        let scripts = ScriptContext::without_scripts();
        sim.quest_start(&QuestKey::new(QUEST), &scripts).unwrap();
        sim.scene_start(SCENE, &scripts).unwrap();
        Self { sim }
    }

    pub(in crate::rendering) fn next_phase_ran(&self) -> bool {
        self.sim
            .quest_is_stage_done(&QuestKey::new(QUEST), i32::from(NEXT_PHASE_STAGE))
            .unwrap()
    }

    fn advance(&mut self, lines: &mut RecordingLines) {
        self.sim.advance_scenes(
            0.0,
            &ScriptContext::without_scripts(),
            lines,
            &mut |_, _| {},
        );
    }
}

fn scene_catalog() -> QuestCatalog {
    let scene = Scene {
        form_key: SCENE.into(),
        editor_id: None,
        quest: Some(QUEST.into()),
        flags: 0,
        stage_on_begin: None,
        stage_on_end: None,
        conditions: vec![],
        phases: vec![
            ScenePhase::default(),
            ScenePhase {
                stage_on_start: Some(NEXT_PHASE_STAGE),
                ..ScenePhase::default()
            },
        ],
        actions: vec![SceneAction {
            ord: 0,
            alias_id: i32::try_from(ALIAS).unwrap(),
            flags: 0,
            start_phase: 0,
            end_phase: 0,
            kind: SceneActionKind::Dialogue(DialogueAction {
                topic: Some(TOPIC.into()),
                loop_min: None,
                loop_max: None,
                audio_output_override: None,
            }),
        }],
    };
    let quest = Quest {
        form_key: QUEST.into(),
        editor_id: None,
        name: None,
        priority: 0,
        quest_type: None,
        flags: 0,
        event: None,
        text_globals: vec![],
        stages: BTreeMap::from([(
            NEXT_PHASE_STAGE,
            QuestStage {
                index: NEXT_PHASE_STAGE,
                flags: 0,
                log_entries: vec![],
            },
        )]),
        objectives: BTreeMap::new(),
        aliases: BTreeMap::from([(
            ALIAS,
            Alias {
                row_id: 1,
                alias_id: ALIAS,
                ord: 0,
                kind: AliasKind::Reference,
                name: None,
                flags: None,
                fill: AliasFill::Forced {
                    reference: REFERENCE.into(),
                },
                closest_to_alias: None,
                force_into_alias: None,
                display_name: None,
                display_text: None,
                max_initial_fill: None,
                forms: vec![],
                linked_aliases: vec![],
                conditions: vec![],
            },
        )]),
        dialogue_conditions: vec![],
        event_conditions: vec![],
    };
    let info = TopicInfo {
        form_key: INFO.into(),
        flags: 0,
        conditions: vec![],
        responses: [2, 3]
            .into_iter()
            .map(|number| InfoResponse {
                number,
                stops_on_scene_end: true,
            })
            .collect(),
        speaker_voice_type: Some(SPEAKER.into()),
        output_override: None,
    };
    QuestCatalog {
        quests: BTreeMap::from([(QUEST.into(), quest)]),
        scenes: SceneCatalog {
            scenes: HashMap::from([(SCENE.into(), scene)]),
            topics: HashMap::from([(TOPIC.into(), vec![info])]),
            ..SceneCatalog::default()
        },
        ..QuestCatalog::default()
    }
}
