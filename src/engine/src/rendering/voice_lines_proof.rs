use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use glam::Vec3;
use kira::AudioManagerSettings;
use kira::track::MainTrackBuilder;
use rusqlite::{Connection, OpenFlags, params};

use super::{LineSource, VoiceLineRequest, plan_scene_line, start_line};
use crate::assets::db::DbClient;
use crate::audio::clock::AudioClock;
use crate::audio::events::{AudioEventRecorder, EventKind};
use crate::audio::sound_resolve::SoundFileInfo;
use crate::audio::test_support::memory_sink;
use crate::audio::wav_tap::{WavSummary, create};
use crate::audio::{AudioFrame, AudioSystem, LazySoundResolver, MenuMusicSettings};
use crate::game_flow::Phase;

const INSTALL_ENV: &str = "OPENFO4_INSTALL_DIR";
const INFO_ENV: &str = "OPENFO4_VOICE_INFO_ID";
const APPROVED_ENV: &str = "OPENFO4_VOICE_PROOF_APPROVED_DIR";
const HOLD_ENV: &str = "OPENFO4_VOICE_PROOF_HOLD_FILE";
const OUTPUT_ENV: &str = "OPENFO4_VOICE_PROOF_OUTPUT_DIR";
const BACKEND_GRACE: Duration = Duration::from_secs(3);
const MAX_SOURCE_DURATION: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(5);
const FRAME_TOLERANCE_MS: u128 = 50;
const MIN_NONZERO_SAMPLES_PER_THIRD: usize = 32;

#[test]
#[ignore = "requires an approved converted copy and a real audio output device"]
fn isolated_real_voice_file_produces_samples() {
    let install = absolute_env_path(INSTALL_ENV);
    let info = require(
        std::env::var(INFO_ENV),
        "OPENFO4_VOICE_INFO_ID is missing or not UTF-8",
    );
    let exact = validate_info(&info);
    let approved = absolute_env_path(APPROVED_ENV);
    assert!(install == approved, "install is not the approved copy");
    assert!(
        require(
            install.canonicalize(),
            "cannot resolve the approved install"
        ) == install,
        "install root is redirected or not canonical"
    );
    require_absent(
        &absolute_env_path(HOLD_ENV),
        "install hold is present or unreadable",
    );
    let assets = install.join("assets");
    let database = assets.join("data").join("data.db");
    require_empty_or_absent(&database.with_extension("db-wal"));
    assert!(
        checked_inside(&database, &install, "cannot resolve the converted database") == database,
        "converted database is redirected"
    );
    let audio_dir = checked_inside(
        &assets.join("audio"),
        &install,
        "cannot resolve the converted audio directory",
    );
    let output = require(
        absolute_env_path(OUTPUT_ENV).canonicalize(),
        "cannot resolve the proof output directory",
    );
    assert!(
        !output.starts_with(&install),
        "capture output is inside the install"
    );
    let capture_dir = output.join("capture");
    require(
        std::fs::create_dir(&capture_dir),
        "cannot create a fresh proof capture directory",
    );
    let capture = capture_dir.join("voice-proof.wav");

    let conn = open_immutable_db(&database);
    let selected = select_line(&conn, &info, exact);
    let key = Path::new(&selected.file_key);
    assert!(
        !selected.file_key.contains(['\\', ':'])
            && key.components().next().is_some()
            && key
                .components()
                .all(|part| matches!(part, Component::Normal(_))),
        "invalid converted voice file key"
    );
    let resolver_dir = PathBuf::from(local_path(&audio_dir));
    let _ = checked_inside(
        &resolver_dir.join(key),
        &audio_dir,
        "cannot resolve the selected voice file",
    );
    let db = require(
        DbClient::from_connection(conn),
        "cannot open converted data",
    );
    let data = require(db.get_voice_lines(), "cannot load converted voice data");
    let plan = require(
        plan_scene_line(&data, &selected.request),
        "cannot plan the selected voice line",
    );
    assert!(
        plan.file_key == selected.file_key,
        "planned voice key differs from the selected row"
    );
    let catalog = require(
        db.get_animation_sound_catalog(),
        "cannot load the sound catalog",
    );
    let loops = require(db.get_sound_file_loops(), "cannot load converted loop data");
    let mut resolver = LazySoundResolver::new(catalog, resolver_dir, 1);
    require(
        resolver.timing_of_file(&plan.file_key, &plan.output_model, &plan.category),
        "cannot probe the selected voice file",
    );
    let source = *resolver
        .files()
        .info(&selected.file_key)
        .expect("selected FLAC has no STREAMINFO");
    assert!(source.channels > 0 && source.sample_rate > 0 && source.frames > 0);

    let (clock_effect, clock) = AudioClock::new();
    let (tap, pending) = create(&capture);
    let main_track_builder = MainTrackBuilder::new()
        .with_effect(clock_effect)
        .with_effect(tap);
    let mut audio: AudioSystem = require(
        AudioSystem::new(
            AudioManagerSettings {
                main_track_builder,
                ..AudioManagerSettings::default()
            },
            Path::new(local_path(&assets)),
            MenuMusicSettings {
                enabled: false,
                file: "unused.wav".into(),
                fade: Duration::ZERO,
                attenuation_millibels: 0,
            },
        ),
        "cannot start the real audio backend",
    );
    audio.set_sound_resolver(resolver);
    audio.set_sound_loops(loops);
    let (sink, events) = memory_sink();
    audio.set_event_sink(Box::new(sink), clock.clone());
    let until_rendering = Instant::now() + BACKEND_GRACE;
    while clock.frames() == 0 {
        assert!(
            Instant::now() < until_rendering,
            "audio backend did not render"
        );
        std::thread::sleep(POLL);
    }
    let tap = require(
        pending.start(AudioEventRecorder::default()),
        "cannot start the WAV capture",
    );
    play_one_line(&mut audio, &data, &selected.request, source);
    drop(audio);
    let summary = require(tap.finish(), "cannot finalize the WAV capture");
    assert_eq!(summary.dropped_blocks, 0, "capture dropped blocks");
    assert_eq!(summary.dropped_frames, 0, "capture dropped frames");
    assert_eq!(summary.gaps.count, 0, "capture has gaps");
    assert_eq!(summary.gaps.frames, 0, "capture has substituted frames");
    let events = events.events();
    let mut starts = events.iter().filter(|event| event.kind == EventKind::Play);
    assert!(
        starts.next().and_then(|event| event.file_key.as_deref())
            == Some(selected.file_key.as_str())
            && starts.next().is_none(),
        "the selected voice file was not the sole source"
    );
    let frames = check_wave(&capture, &summary, source);
    println!(
        "INFO={} response={} voice_type={} FLAC_channels={} WAV_frames={frames}",
        id_part(&selected.request.info),
        selected.request.response_number,
        id_part(&selected.request.voice_type),
        source.channels,
    );
}

fn require<T, E>(result: Result<T, E>, message: &str) -> T {
    result.unwrap_or_else(|_| panic!("{message}"))
}

fn absolute_env_path(variable: &str) -> PathBuf {
    let path = PathBuf::from(
        std::env::var_os(variable).unwrap_or_else(|| panic!("{variable} is missing")),
    );
    assert!(path.is_absolute(), "{variable} must be absolute");
    path
}

fn require_absent(path: &Path, message: &str) {
    assert!(
        std::fs::symlink_metadata(path).is_err_and(|error| error.kind() == ErrorKind::NotFound),
        "{message}"
    );
}

fn require_empty_or_absent(path: &Path) {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Ok(metadata) if metadata.is_file() && metadata.len() == 0 => {}
        _ => panic!("converted database WAL is nonempty or unreadable"),
    }
}

fn checked_inside(path: &Path, root: &Path, message: &str) -> PathBuf {
    let canonical = require(path.canonicalize(), message);
    assert!(
        canonical.starts_with(root),
        "converted path escapes the approved root"
    );
    canonical
}

fn local_path(path: &Path) -> &str {
    let path = path.to_str().expect("proof path is not UTF-8");
    path.strip_prefix(r"\\?\").unwrap_or(path)
}

fn id_part(key: &str) -> &str {
    key.split_once(':').map_or(key, |(id, _)| id)
}

fn validate_info(key: &str) -> bool {
    let id = id_part(key);
    assert!(
        id.len() == 6 && id.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "OPENFO4_VOICE_INFO_ID must start with six hexadecimal digits"
    );
    if let Some((_, plugin)) = key.split_once(':') {
        assert!(
            !plugin.is_empty()
                && !plugin.contains([':', '/', '\\'])
                && !plugin.chars().any(char::is_control),
            "OPENFO4_VOICE_INFO_ID has an invalid plugin qualifier"
        );
        true
    } else {
        false
    }
}

fn open_immutable_db(database: &Path) -> Connection {
    let path = local_path(database).replace('\\', "/");
    let escaped = path
        .replace('%', "%25")
        .replace('#', "%23")
        .replace('?', "%3F");
    let absolute = if escaped.starts_with('/') { "" } else { "/" };
    let uri = format!("file:{absolute}{escaped}?mode=ro&immutable=1");
    require(
        Connection::open_with_flags(
            uri,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        ),
        "cannot open converted database read-only and immutable",
    )
}

struct SelectedLine {
    request: VoiceLineRequest,
    file_key: String,
}

fn select_line(conn: &Connection, info: &str, exact: bool) -> SelectedLine {
    let mut keys = require(
        conn.prepare(
            "SELECT DISTINCT form_key COLLATE NOCASE FROM topic_infos
             WHERE (?2 AND form_key = ?1 COLLATE NOCASE)
                OR (NOT ?2 AND substr(form_key, 1, instr(form_key, ':') - 1) = ?1 COLLATE NOCASE)
             LIMIT 2",
        ),
        "cannot prepare INFO lookup",
    );
    let mut keys = require(keys.query(params![info, exact]), "cannot query INFO");
    let row = require(keys.next(), "cannot read INFO key")
        .expect("OPENFO4_VOICE_INFO_ID matched no INFO");
    let key: String = require(row.get(0), "invalid INFO key");
    assert!(
        require(keys.next(), "cannot check INFO ambiguity").is_none(),
        "OPENFO4_VOICE_INFO_ID is ambiguous; supply a plugin-qualified key"
    );
    let (voice_type, response_number, file_key): (String, u8, String) = require(
        conn.query_row(
            "SELECT npc.voice_type, voice.response_number, voice.file_key
             FROM info_responses response
             JOIN npcs npc ON npc.form_key = response.speaker
             JOIN voice_types kind ON kind.form_key = npc.voice_type
             JOIN voice_files voice ON voice.info = response.info COLLATE NOCASE
                AND voice.voice_type = kind.editor_id COLLATE NOCASE
                AND voice.response_number = response.response_number
             WHERE response.info = ?1 COLLATE NOCASE
             ORDER BY npc.voice_type COLLATE NOCASE, voice.response_number, voice.file_key
             LIMIT 1",
            [&key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ),
        "cannot resolve an eligible speaker response for OPENFO4_VOICE_INFO_ID",
    );
    assert!(
        [&key, &voice_type].into_iter().all(|key| {
            let id = id_part(key);
            id.len() == 6 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
        }),
        "selected INFO or voice type has an invalid ID"
    );
    SelectedLine {
        request: VoiceLineRequest {
            info: key,
            voice_type,
            response_number,
            source: LineSource::Speaker([0.0; 3]),
            output_model: None,
            category: None,
        },
        file_key,
    }
}

fn play_one_line(
    audio: &mut AudioSystem,
    data: &crate::assets::db::voice_files::VoiceLineData,
    request: &VoiceLineRequest,
    source: SoundFileInfo,
) {
    let duration = Duration::from_secs_f64(source.frames as f64 / f64::from(source.sample_rate));
    assert!(
        duration <= MAX_SOURCE_DURATION,
        "selected voice exceeds the capture limit"
    );
    let frame = || AudioFrame {
        listener: Some(Vec3::ZERO),
        ..AudioFrame::from(Phase::InGame)
    };
    require(audio.sync(frame()), "cannot sync the isolated voice frame");
    let started = require(
        start_line(Some(audio), None, Some(data), request),
        "selected voice did not start",
    );
    let id = started
        .instance
        .expect("started voice did not receive an instance");
    assert!(audio.is_script_sound_live(id), "voice instance is not live");
    let deadline = Instant::now() + duration + BACKEND_GRACE;
    while audio.is_script_sound_live(id) {
        assert!(
            Instant::now() < deadline,
            "voice instance did not finish in time"
        );
        std::thread::sleep(POLL);
        require(
            audio.sync(frame()),
            "cannot sync during isolated voice playback",
        );
    }
}

fn check_wave(path: &Path, summary: &WavSummary, source: SoundFileInfo) -> usize {
    const HEADER_BYTES: usize = 56;
    let bytes = require(std::fs::read(path), "cannot read finalized WAV");
    let (header, bytes) = bytes
        .split_at_checked(HEADER_BYTES)
        .expect("WAV header is incomplete");
    let u16_at = |offset: usize| u16::from_le_bytes(header[offset..offset + 2].try_into().unwrap());
    let u32_at = |offset: usize| u32::from_le_bytes(header[offset..offset + 4].try_into().unwrap());
    assert!(
        &header[..4] == b"RIFF"
            && &header[8..16] == b"WAVEfmt "
            && u32_at(16) == 16
            && u16_at(20) == 3
            && u16_at(34) == 32
            && &header[36..40] == b"fact"
            && u32_at(40) == 4
            && &header[48..52] == b"data",
        "invalid float WAV format"
    );
    let channels = usize::from(u16_at(22));
    let rate = u32_at(24);
    assert!(channels > 0 && rate > 0 && rate == summary.sample_rate);
    let block_bytes = 4 * channels;
    assert_eq!(usize::from(u16_at(32)), block_bytes);
    assert_eq!(u64::from(u32_at(28)), u64::from(rate) * block_bytes as u64);
    assert_eq!(u32_at(4) as usize, 48 + bytes.len());
    assert_eq!(u32_at(52) as usize, bytes.len());
    let (words, tail) = bytes.as_chunks::<4>();
    assert!(tail.is_empty() && words.len().is_multiple_of(channels));
    let frames = words.len() / channels;
    assert!(frames > 0);
    assert_eq!(frames as u64, summary.frames);
    assert_eq!(frames as u64, u64::from(u32_at(44)));

    let signal = |word| {
        let value = f32::from_le_bytes(word);
        value.is_finite() && value != 0.0
    };
    let contains_signal = |frame: &[[u8; 4]]| frame.iter().copied().any(signal);
    let first = words
        .chunks_exact(channels)
        .position(contains_signal)
        .expect("captured voice is silent");
    let last = words
        .chunks_exact(channels)
        .rposition(contains_signal)
        .unwrap();
    let signal_frames = last - first + 1;
    let tolerance = (u128::from(rate) * FRAME_TOLERANCE_MS).div_ceil(1000);
    let expected =
        (u128::from(source.frames) * u128::from(rate)).div_ceil(u128::from(source.sample_rate));
    assert!(
        signal_frames as u128 + tolerance >= expected,
        "captured signal is shorter than the source duration"
    );
    for third in 0..3 {
        let start = (first + signal_frames * third / 3) * channels;
        let end = (first + signal_frames * (third + 1) / 3) * channels;
        let nonzero = words[start..end]
            .iter()
            .copied()
            .filter(|&word| signal(word))
            .count();
        assert!(
            nonzero > MIN_NONZERO_SAMPLES_PER_THIRD,
            "a third of the capture has too little signal"
        );
    }
    frames
}
