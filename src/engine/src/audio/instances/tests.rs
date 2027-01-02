use std::collections::HashMap;
use std::time::Duration;

use glam::Vec3;

use super::*;
use crate::assets::db::animation_sounds::AnimationSoundCatalog;
use crate::assets::db::sound_catalog::{AttenuationData, DistanceAttenuation};
use crate::assets::db::sound_file_loops::SoundFileLoop;
use crate::audio::clock::AudioClock;
use crate::audio::events::EventKind;
use crate::audio::menu_pause::MENU_PAUSE_FADE;
use crate::audio::test_support::footsteps::{
    SPRINT_FILE, STONE_FILE, all_files, catalog as sound_tables, compound, first_person, standard,
};
use crate::audio::test_support::{
    HALF_SECOND_SAMPLES, MockAudio, PeakReader, RecordedEvents, SAMPLE_RATE, SEED, SharedBuffer,
    flac_of_samples, memory_sink, mock_manager_settings, render, render_buffer, sine_flac,
    undecodable_flac, write_audio_file,
};
use crate::audio::{AudioFrame, AudioSystem, LazySoundResolver, MenuMusicSettings};
use crate::game_flow::Phase;

const SOUND: &str = "StoneStep";
const SCRIPT: &str = "QuestScript";
const LOOPING_FLAGS: u32 = 0x0800;
const SHORT: Duration = Duration::from_millis(100);
const FILE_LENGTH: Duration = Duration::from_millis(500);

mod scene_voice_files {
    use super::*;
    use crate::audio::test_support::scene_voice::{
        CATEGORY_GAIN, FILE, MODEL_DB, VoiceAudio, request, sync,
    };

    #[test]
    fn a_file_plays_for_its_length_at_the_level_of_the_model_and_the_category_it_is_given() {
        let fixture = VoiceAudio::new();
        let (mut audio, _) = fixture.system(false);
        let clock = AudioClock::started(SAMPLE_RATE);
        let (sink, events) = memory_sink();
        audio.set_event_sink(Box::new(sink), clock);

        let started = audio.start_script_file("lines", &request());
        assert!(started.is_some());
        let started = started.unwrap();
        assert_eq!(started.length, SoundLength::Finite(Duration::from_secs(1)));
        assert!(audio.is_script_sound_live(started.id));
        let gain = events
            .events()
            .into_iter()
            .find(|event| event.kind == EventKind::Play && event.file_key.as_deref() == Some(FILE))
            .and_then(|event| event.gain_db);
        let expected = 20.0 * CATEGORY_GAIN.log10() - MODEL_DB;
        assert!(gain.is_some_and(|gain| (gain - expected).abs() < 0.001));
        render(&mut audio, SAMPLE_RATE, Duration::from_secs(1));
        sync(&mut audio, false);
        assert!(!audio.is_script_sound_live(started.id));
    }

    #[test]
    fn a_file_of_a_category_that_pauses_in_menus_pauses_with_the_menu() {
        let fixture = VoiceAudio::new();
        let (mut audio, peak) = fixture.system(true);
        let started = audio.start_script_file("lines", &request());
        assert!(started.is_some());
        let started = started.unwrap();
        render(&mut audio, SAMPLE_RATE, SHORT);
        assert!(peak.take() > 0.0);

        sync(&mut audio, true);
        render(&mut audio, SAMPLE_RATE, SHORT);
        peak.take();
        render(&mut audio, SAMPLE_RATE, Duration::from_secs(1));
        assert_eq!(peak.take(), 0.0);
        assert!(audio.is_script_sound_live(started.id));

        sync(&mut audio, false);
        render(&mut audio, SAMPLE_RATE, SHORT);
        assert!(peak.take() > 0.0);
    }

    #[test]
    fn a_file_says_whether_a_menu_pauses_it_by_its_category() {
        let fixture = VoiceAudio::new();
        let (mut audio, _) = fixture.system(true);
        let mut output = SfxOutput::new(
            audio.manager_mut(),
            fixture.audio_dir(),
            SCRIPT_SOUND_CAPACITY,
        )
        .unwrap();
        let mut instances = SoundInstances::default();
        instances.set_loops(SoundFileLoops::default());
        let mut resolver = fixture.resolver(true);
        let id = instances.play_file(&mut output, Some(&mut resolver), "lines", &request());

        assert_eq!(instances.pauses_in_menus(id), Some(true));
        assert_eq!(instances.pauses_in_menus(NO_INSTANCE), None);
    }
}

struct Rig {
    root: tempfile::TempDir,
    audio: MockAudio,
    peak: PeakReader,
    events: RecordedEvents,
}

impl Rig {
    fn new(looping: bool, loops: Option<SoundFileLoops>) -> Self {
        Self::from_catalog(catalog(looping), loops)
    }

    fn from_catalog(catalog: AnimationSoundCatalog, loops: Option<SoundFileLoops>) -> Self {
        let root = tempfile::tempdir().unwrap();
        for file in all_files() {
            write_audio_file(
                root.path(),
                file,
                &sine_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES),
            );
        }
        let (mut manager_settings, peak) = mock_manager_settings(SAMPLE_RATE);
        let (clock_effect, clock) = AudioClock::new();
        manager_settings.main_track_builder.add_effect(clock_effect);
        let mut audio = AudioSystem::new(
            manager_settings,
            root.path(),
            MenuMusicSettings {
                enabled: false,
                file: "\\Data\\Music\\Special\\MUS_MainTheme.xwm".to_string(),
                fade: Duration::from_millis(100),
                attenuation_millibels: 300,
            },
        )
        .unwrap();
        audio.set_sound_resolver(LazySoundResolver::new(
            catalog,
            root.path().join("audio"),
            SEED,
        ));
        if let Some(loops) = loops {
            audio.set_sound_loops(loops);
        }
        let (sink, events) = memory_sink();
        audio.set_event_sink(Box::new(sink), clock);
        let mut rig = Self {
            root,
            audio,
            peak,
            events,
        };
        rig.sync();
        rig
    }

    fn looping() -> Self {
        Self::new(true, Some(SoundFileLoops::default()))
    }

    fn one_shot() -> Self {
        Self::new(false, Some(SoundFileLoops::default()))
    }

    fn play(&mut self) -> u64 {
        self.audio.play_script_sound(SCRIPT, SOUND, None)
    }

    fn play_named(&mut self, name: &str) -> u64 {
        self.audio.play_script_sound(SCRIPT, name, None)
    }

    fn play_at(&mut self, source: Vec3) -> u64 {
        self.audio.play_script_sound(SCRIPT, SOUND, Some(source))
    }

    fn sync(&mut self) {
        self.audio.sync(AudioFrame::from(Phase::InGame)).unwrap();
    }

    fn sync_with(&mut self, listener: Option<Vec3>, menu_open: bool) {
        let frame = AudioFrame {
            listener,
            menu_open,
            ..AudioFrame::from(Phase::InGame)
        };
        self.audio.sync(frame).unwrap();
    }

    /// The loudest sample of the next `duration`.
    fn peak_over(&mut self, duration: Duration) -> f32 {
        self.peak.take();
        render(&mut self.audio, SAMPLE_RATE, duration);
        self.peak.take()
    }

    fn live(&self) -> usize {
        self.audio.live_script_sounds()
    }
}

fn catalog(looping: bool) -> AnimationSoundCatalog {
    let mut sounds = sound_tables().sounds;
    if looping {
        sounds
            .descriptors
            .get_mut("stone_sound")
            .unwrap()
            .looping_flags = LOOPING_FLAGS;
    }
    AnimationSoundCatalog {
        by_editor_id: HashMap::from([(SOUND.to_ascii_lowercase(), "stone_sound".to_owned())]),
        sounds,
    }
}

fn loop_row(start: u64, end: u64, sample_rate: u32) -> SoundFileLoops {
    SoundFileLoops::new([(
        STONE_FILE.to_owned(),
        SoundFileLoop {
            loop_start: start,
            loop_end: end,
            play_count: 0,
            sample_rate,
        },
    )])
}

mod ids {
    use super::*;

    #[test]
    fn every_play_gets_a_new_nonzero_id() {
        let mut rig = Rig::looping();

        let ids: Vec<u64> = (0..3).map(|_| rig.play()).collect();

        assert!(ids.iter().all(|id| *id != NO_INSTANCE), "{ids:?}");
        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]), "{ids:?}");
        assert_eq!(rig.live(), 3);
    }

    #[test]
    fn ids_go_on_across_audio_systems() {
        let first = Rig::looping().play();
        let second = Rig::looping().play();

        assert!(second > first, "{first} then {second}");
    }

    #[test]
    fn an_id_that_is_not_playing_is_ignored_by_stop_and_volume() {
        let mut rig = Rig::looping();
        let id = rig.play();
        rig.sync();

        for unknown in [NO_INSTANCE, id + 1000] {
            rig.audio.stop_script_sound(unknown);
            rig.audio.set_script_sound_volume(unknown, 0.0);
        }

        assert_eq!(rig.live(), 1);
        assert!(rig.peak_over(SHORT) > 0.0);
    }
}

mod stopping {
    use super::*;

    #[test]
    fn a_stopped_one_shot_is_cut_at_once_and_forgotten() {
        let mut rig = Rig::one_shot();
        let id = rig.play();
        assert!(rig.peak_over(SHORT / 2) > 0.0);

        rig.audio.stop_script_sound(id);
        rig.peak_over(SHORT / 2);

        assert_eq!(rig.peak_over(SHORT / 2), 0.0);
        assert_eq!(rig.live(), 0);
    }

    fn quarter_loop_rig() -> Rig {
        let loop_end = u64::from(HALF_SECOND_SAMPLES) / 2 - 1;
        Rig::new(true, Some(loop_row(0, loop_end, SAMPLE_RATE)))
    }

    #[test]
    fn a_stopped_running_loop_plays_on_through_its_tail_and_is_forgotten_when_that_ends() {
        let mut rig = quarter_loop_rig();
        let id = rig.play();
        render(&mut rig.audio, SAMPLE_RATE, SHORT);

        rig.audio.stop_script_sound(id);
        assert_eq!(rig.live(), 1, "it was cut");
        render(&mut rig.audio, SAMPLE_RATE, SHORT * 2);
        let in_the_tail = rig.peak_over(SHORT / 2);
        render(&mut rig.audio, SAMPLE_RATE, SHORT * 3);
        rig.sync();

        assert!(
            in_the_tail > 0.0,
            "the tail after the loop end was not played"
        );
        assert_eq!(
            rig.peak_over(SHORT),
            0.0,
            "it looped back instead of ending"
        );
        assert_eq!(rig.live(), 0);
    }

    fn tail_peak(rig: &mut Rig, id: u64) -> f32 {
        render(&mut rig.audio, SAMPLE_RATE, SHORT);
        rig.audio.stop_script_sound(id);
        render(&mut rig.audio, SAMPLE_RATE, SHORT * 2);
        rig.peak_over(SHORT / 2)
    }

    #[test]
    fn a_stopped_instance_of_a_loop_and_a_one_shot_plays_out_the_loop_and_cuts_the_one_shot() {
        let mut catalog = two_layer_catalog(false);
        catalog
            .sounds
            .descriptors
            .get_mut("stone_sound")
            .unwrap()
            .looping_flags = LOOPING_FLAGS;
        let loop_end = u64::from(HALF_SECOND_SAMPLES) / 2 - 1;
        let mut mixed = Rig::from_catalog(catalog, Some(loop_row(0, loop_end, SAMPLE_RATE)));
        let mut alone = quarter_loop_rig();
        let mixed_id = mixed.play_named(BOTH);
        let alone_id = alone.play();

        let with_one_shot = tail_peak(&mut mixed, mixed_id);
        let loop_only = tail_peak(&mut alone, alone_id);

        assert!(loop_only > 0.0);
        assert!(
            (with_one_shot - loop_only).abs() < 1e-3,
            "the one-shot played on: {with_one_shot} against {loop_only}"
        );
        assert_eq!(mixed.live(), 1);
    }

    #[test]
    fn a_second_stop_of_an_instance_that_plays_out_changes_nothing() {
        let mut rig = quarter_loop_rig();
        let id = rig.play();
        render(&mut rig.audio, SAMPLE_RATE, SHORT);
        rig.audio.stop_script_sound(id);

        rig.audio.stop_script_sound(id);
        render(&mut rig.audio, SAMPLE_RATE, SHORT * 2);

        assert!(rig.peak_over(SHORT / 2) > 0.0);
        assert_eq!(rig.live(), 1);
    }

    #[test]
    fn stopping_twice_is_ignored() {
        let mut rig = Rig::one_shot();
        let id = rig.play();
        let other = rig.play();

        rig.audio.stop_script_sound(id);
        rig.audio.stop_script_sound(id);

        assert_eq!(rig.live(), 1);
        assert_ne!(id, other);
        assert!(rig.peak_over(SHORT) > 0.0);
    }

    #[test]
    fn a_finished_one_shot_is_forgotten_when_the_frame_syncs() {
        let mut rig = Rig::one_shot();
        let id = rig.play();
        assert_ne!(id, NO_INSTANCE);
        render(&mut rig.audio, SAMPLE_RATE, FILE_LENGTH * 2);
        assert_eq!(rig.live(), 1, "forgotten before the frame synced");

        rig.sync();

        assert_eq!(rig.live(), 0);
        rig.audio.stop_script_sound(id);
    }

    #[test]
    fn a_one_shot_still_playing_is_kept_by_the_sync() {
        let mut rig = Rig::one_shot();
        rig.play();
        render(&mut rig.audio, SAMPLE_RATE, SHORT);

        rig.sync();

        assert_eq!(rig.live(), 1);
    }
}

mod volume {
    use super::*;

    fn peak_at(volume: f32) -> f32 {
        let mut rig = Rig::looping();
        let id = rig.play();
        rig.audio.set_script_sound_volume(id, volume);
        rig.peak_over(SHORT);
        rig.peak_over(SHORT)
    }

    #[test]
    fn the_volume_scales_the_amplitude_of_the_descriptors_own_gain() {
        let full = peak_at(1.0);
        let half = peak_at(0.5);

        assert!(full > 0.0);
        assert!((half / full - 0.5).abs() < 0.02, "{half} against {full}");
    }

    #[test]
    fn zero_is_silent() {
        assert!(peak_at(1.0) > 0.0);
        assert_eq!(peak_at(0.0), 0.0);
    }

    #[test]
    fn a_volume_above_one_counts_as_one() {
        assert_eq!(peak_at(4.0), peak_at(1.0));
    }

    #[test]
    fn a_negative_volume_counts_as_zero() {
        assert_eq!(peak_at(-0.5), 0.0);
    }

    #[test]
    fn a_volume_that_is_not_a_number_counts_as_zero() {
        assert_eq!(peak_at(f32::NAN), 0.0);
        assert_eq!(peak_at(f32::INFINITY), 0.0);
    }

    #[test]
    fn the_volume_can_be_raised_again() {
        let mut rig = Rig::looping();
        let id = rig.play();
        rig.audio.set_script_sound_volume(id, 0.0);
        rig.peak_over(SHORT);
        assert_eq!(rig.peak_over(SHORT), 0.0);

        rig.audio.set_script_sound_volume(id, 1.0);
        rig.peak_over(SHORT);

        assert!(rig.peak_over(SHORT) > 0.0);
    }
}

mod loops {
    use super::*;

    #[test]
    fn assumed_a_looping_descriptor_without_a_row_repeats_its_whole_file() {
        let mut rig = Rig::looping();
        rig.play();
        render(&mut rig.audio, SAMPLE_RATE, FILE_LENGTH * 3);

        rig.sync();

        assert_eq!(rig.live(), 1);
        assert!(rig.peak_over(SHORT) > 0.0);
    }

    #[test]
    fn a_looping_descriptor_with_a_row_repeats_the_rows_frames() {
        let mut rig = Rig::new(true, Some(loop_row(1_000, 2_000, SAMPLE_RATE)));
        rig.play();
        render(&mut rig.audio, SAMPLE_RATE, FILE_LENGTH * 3);

        rig.sync();

        assert_eq!(rig.live(), 1);
        assert!(rig.peak_over(SHORT) > 0.0);
    }

    #[test]
    fn a_descriptor_that_does_not_loop_ignores_the_row_and_ends() {
        let mut rig = Rig::new(false, Some(loop_row(1_000, 2_000, SAMPLE_RATE)));
        rig.play();
        render(&mut rig.audio, SAMPLE_RATE, FILE_LENGTH * 2);

        rig.sync();

        assert_eq!(rig.live(), 0);
    }
}

mod failing {
    use super::*;

    fn log_of(rig: &mut Rig, plays: &[(&str, &str)]) -> (Vec<u64>, String) {
        let log = SharedBuffer::default();
        let _guard = log.capture("openfo4=error");
        let ids = plays
            .iter()
            .map(|(script, sound)| rig.audio.play_script_sound(script, sound, None))
            .collect();
        (ids, log.drain())
    }

    #[test]
    fn a_row_for_another_sample_rate_than_the_file_fails_naming_the_file() {
        let mut rig = Rig::new(true, Some(loop_row(1, 2, 44_100)));

        let (ids, logged) = log_of(&mut rig, &[(SCRIPT, SOUND)]);

        assert_eq!(ids, [NO_INSTANCE]);
        assert!(logged.contains(STONE_FILE), "{logged}");
        assert_eq!(rig.live(), 0);
    }

    #[test]
    fn a_missing_file_fails_once_per_script_and_descriptor() {
        let mut rig = Rig::looping();
        std::fs::remove_file(rig.root.path().join("audio").join(STONE_FILE)).unwrap();

        let (ids, logged) = log_of(
            &mut rig,
            &[
                (SCRIPT, SOUND),
                (SCRIPT, SOUND),
                (SCRIPT, SOUND),
                ("OtherScript", SOUND),
            ],
        );

        assert_eq!(ids, [NO_INSTANCE; 4]);
        assert_eq!(logged.matches(SCRIPT).count(), 1, "{logged}");
        assert_eq!(logged.matches("OtherScript").count(), 1, "{logged}");
    }

    #[test]
    fn a_file_that_cannot_be_decoded_fails_without_ending_the_game() {
        let mut rig = Rig::looping();
        write_audio_file(
            rig.root.path(),
            STONE_FILE,
            &crate::audio::test_support::undecodable_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES),
        );

        let (ids, logged) = log_of(&mut rig, &[(SCRIPT, SOUND)]);

        assert_eq!(ids, [NO_INSTANCE]);
        assert!(logged.contains(STONE_FILE), "{logged}");
        rig.sync();
    }

    #[test]
    fn a_descriptor_that_does_not_exist_fails() {
        let mut rig = Rig::looping();

        let (ids, logged) = log_of(&mut rig, &[(SCRIPT, "NoSuchSound")]);

        assert_eq!(ids, [NO_INSTANCE]);
        assert!(logged.contains("NoSuchSound"), "{logged}");
    }

    #[test]
    fn without_loaded_loop_points_no_sound_plays_and_the_error_says_so() {
        let mut rig = Rig::new(true, None);

        let (ids, logged) = log_of(&mut rig, &[(SCRIPT, SOUND)]);

        assert_eq!(ids, [NO_INSTANCE]);
        assert!(logged.contains("loop points"), "{logged}");
    }

    #[test]
    fn a_full_track_fails_the_next_play_and_keeps_the_others_playing() {
        let mut rig = Rig::looping();
        let capacity = SCRIPT_SOUND_CAPACITY;
        let ids: Vec<u64> = (0..capacity).map(|_| rig.play()).collect();
        assert!(ids.iter().all(|id| *id != NO_INSTANCE));

        let (over, logged) = log_of(&mut rig, &[(SCRIPT, SOUND)]);

        assert_eq!(over, [NO_INSTANCE]);
        assert_ne!(logged, "");
        assert_eq!(rig.live(), capacity);
    }
}

/// The `ATTN` record of the vanilla klaxon output model.
fn klaxon_attenuation() -> AttenuationData {
    AttenuationData {
        fade_in_start: 0.0,
        fade_in_end: 0.0,
        fade_out_start: 150.0,
        fade_out_end: 4000.0,
        fade_in_curve: [100; 4],
        fade_out_curve: [50, 20, 5, 0],
        attenuates_with_distance: true,
    }
}

fn catalog_with_attenuation(attenuation: DistanceAttenuation) -> AnimationSoundCatalog {
    let mut catalog = catalog(true);
    catalog
        .sounds
        .output_models
        .get_mut("model")
        .unwrap()
        .distance_attenuation = attenuation;
    catalog
}

fn catalog_pausing_with(flags: u32) -> AnimationSoundCatalog {
    let mut catalog = catalog(true);
    catalog.sounds.categories.get_mut("footstep").unwrap().flags = flags;
    catalog
}

mod positioned {
    use super::*;

    #[test]
    fn an_id_a_papyrus_int_cannot_hold_is_refused_before_a_sound_starts() {
        assert!(papyrus_id(i32::MAX as u64).is_ok());
        assert!(matches!(
            papyrus_id(i32::MAX as u64 + 1),
            Err(InstanceError::IdsExhausted)
        ));
    }

    #[test]
    fn a_listener_set_between_syncs_lets_a_positioned_sound_start_before_the_next_one() {
        let mut rig = Rig::looping();
        let log = SharedBuffer::default();
        let _guard = log.capture("openfo4=error");
        assert_eq!(rig.play_at(Vec3::new(10.0, 0.0, 0.0)), NO_INSTANCE);

        rig.audio.set_listener(Vec3::ZERO);

        assert_ne!(rig.play_at(Vec3::new(10.0, 0.0, 0.0)), NO_INSTANCE);
        assert!(rig.peak_over(SHORT) > 0.0);
    }

    #[test]
    fn a_frame_without_a_listener_keeps_the_last_known_one() {
        let mut rig = Rig::looping();
        let listener = Vec3::ZERO;
        rig.sync_with(Some(listener), false);
        rig.play_at(Vec3::new(10.0, 0.0, 0.0));
        let near = rig.peak_over(SHORT);

        rig.sync_with(None, false);

        assert!((rig.peak_over(SHORT) - near).abs() < 1e-3);
    }

    #[test]
    fn a_source_that_is_not_a_finite_point_fails_loudly_and_plays_nothing() {
        let mut rig = Rig::looping();
        rig.sync_with(Some(Vec3::ZERO), false);
        let log = SharedBuffer::default();
        let _guard = log.capture("openfo4=error");

        let id = rig.play_at(Vec3::new(f32::NAN, 0.0, 0.0));

        assert_eq!(id, NO_INSTANCE);
        assert!(log.drain().contains("not a finite point"));
        assert_eq!(rig.live(), 0);
    }

    const LISTENER: Vec3 = Vec3::new(1_000.0, 2_000.0, 3_000.0);

    fn rig() -> Rig {
        let mut rig = Rig::from_catalog(
            catalog_with_attenuation(DistanceAttenuation::Data(klaxon_attenuation())),
            Some(SoundFileLoops::default()),
        );
        rig.sync_with(Some(LISTENER), false);
        rig
    }

    fn peak_at_distance(distance: f32) -> f32 {
        let mut rig = rig();
        rig.play_at(LISTENER + Vec3::new(distance, 0.0, 0.0));
        rig.peak_over(SHORT);
        rig.peak_over(SHORT)
    }

    #[test]
    fn the_level_falls_with_the_distance_along_the_curve_of_the_model() {
        let near = peak_at_distance(100.0);

        assert!(near > 0.0);
        for (distance, amplitude) in [(264.62, 0.9404), (491.29, 0.8228), (909.89, 0.6054)] {
            let heard = peak_at_distance(distance) / near;
            assert!(
                (heard - amplitude).abs() < 0.01,
                "{distance} units: {heard} against {amplitude}"
            );
        }
    }

    #[test]
    fn the_sound_is_silent_at_the_end_distance() {
        assert_eq!(peak_at_distance(4_000.0), 0.0);
        assert_eq!(peak_at_distance(9_000.0), 0.0);
    }

    #[test]
    fn the_distance_is_measured_in_three_dimensions() {
        let near = peak_at_distance(100.0);
        let mut rig = rig();
        rig.play_at(LISTENER + Vec3::new(0.0, 0.0, 909.89));
        rig.peak_over(SHORT);

        let heard = rig.peak_over(SHORT) / near;

        assert!((heard - 0.6054).abs() < 0.01, "{heard}");
    }

    #[test]
    fn a_listener_that_moves_changes_the_level_of_a_sound_that_stays() {
        let mut rig = rig();
        rig.play_at(LISTENER + Vec3::new(3_000.0, 0.0, 0.0));
        rig.peak_over(SHORT);
        let far = rig.peak_over(SHORT);

        rig.sync_with(Some(LISTENER + Vec3::new(3_000.0, 0.0, 0.0)), false);
        rig.peak_over(SHORT);
        let close = rig.peak_over(SHORT);

        assert!(close > far * 4.0, "{far} then {close}");
    }

    #[test]
    fn the_volume_of_the_script_goes_on_top_of_the_distance() {
        let near = peak_at_distance(100.0);
        let mut rig = rig();
        let id = rig.play_at(LISTENER + Vec3::new(909.89, 0.0, 0.0));
        rig.audio.set_script_sound_volume(id, 0.5);
        rig.peak_over(SHORT);

        let heard = rig.peak_over(SHORT) / near;

        assert!((heard - 0.5 * 0.6054).abs() < 0.01, "{heard}");
    }

    #[test]
    fn a_sound_without_a_position_does_not_fade_with_the_listener() {
        let mut rig = rig();
        rig.play();
        rig.peak_over(SHORT);
        let here = rig.peak_over(SHORT);

        rig.sync_with(Some(LISTENER + Vec3::new(9_000.0, 0.0, 0.0)), false);
        rig.peak_over(SHORT);

        assert_eq!(rig.peak_over(SHORT), here);
    }

    fn peak_with_flag(attenuates_with_distance: bool, distance: f32) -> f32 {
        let mut data = klaxon_attenuation();
        data.attenuates_with_distance = attenuates_with_distance;
        let mut rig = Rig::from_catalog(
            catalog_with_attenuation(DistanceAttenuation::Data(data)),
            Some(SoundFileLoops::default()),
        );
        rig.sync_with(Some(LISTENER), false);
        rig.play_at(LISTENER + Vec3::new(distance, 0.0, 0.0));
        rig.peak_over(SHORT);
        rig.peak_over(SHORT)
    }

    #[test]
    fn a_model_whose_flags_say_it_attenuates_with_distance_fades() {
        assert_eq!(peak_with_flag(true, 5_000.0), 0.0);
        assert!(peak_with_flag(true, 100.0) > 0.0);
    }

    #[test]
    fn a_model_whose_flags_do_not_say_it_attenuates_with_distance_does_not_fade() {
        let near = peak_with_flag(false, 100.0);

        assert!(near > 0.0);
        assert_eq!(peak_with_flag(false, 5_000.0), near);
    }

    #[test]
    fn a_model_without_an_attn_record_does_not_fade() {
        let mut rig = Rig::from_catalog(
            catalog_with_attenuation(DistanceAttenuation::Absent),
            Some(SoundFileLoops::default()),
        );
        rig.sync_with(Some(LISTENER), false);
        let near = {
            rig.play_at(LISTENER);
            rig.peak_over(SHORT);
            rig.peak_over(SHORT)
        };
        let mut far_rig = Rig::from_catalog(
            catalog_with_attenuation(DistanceAttenuation::Absent),
            Some(SoundFileLoops::default()),
        );
        far_rig.sync_with(Some(LISTENER), false);
        far_rig.play_at(LISTENER + Vec3::new(50_000.0, 0.0, 0.0));
        far_rig.peak_over(SHORT);

        assert_eq!(far_rig.peak_over(SHORT), near);
    }

    #[test]
    fn a_positioned_sound_without_a_known_listener_fails() {
        let mut rig = Rig::from_catalog(
            catalog_with_attenuation(DistanceAttenuation::Data(klaxon_attenuation())),
            Some(SoundFileLoops::default()),
        );
        let log = SharedBuffer::default();
        let _guard = log.capture("openfo4=error");

        let id = rig.play_at(Vec3::ZERO);

        assert_eq!(id, NO_INSTANCE);
        assert!(log.drain().contains("listener"));
    }

    #[test]
    fn a_database_without_the_attenuation_fails_a_positioned_sound_and_not_one_at_the_listener() {
        let mut rig = Rig::from_catalog(
            catalog_with_attenuation(DistanceAttenuation::NotExtracted),
            Some(SoundFileLoops::default()),
        );
        rig.sync_with(Some(LISTENER), false);
        let log = SharedBuffer::default();
        let _guard = log.capture("openfo4=error");

        assert_eq!(rig.play_at(LISTENER), NO_INSTANCE);
        assert_ne!(rig.play(), NO_INSTANCE);

        let logged = log.drain();
        assert!(logged.contains("run the installer again"), "{logged}");
    }

    #[test]
    fn an_attenuation_with_a_fade_in_fails_naming_the_model() {
        let mut data = klaxon_attenuation();
        data.fade_in_end = 80.0;
        let mut rig = Rig::from_catalog(
            catalog_with_attenuation(DistanceAttenuation::Data(data)),
            Some(SoundFileLoops::default()),
        );
        rig.sync_with(Some(LISTENER), false);
        let log = SharedBuffer::default();
        let _guard = log.capture("openfo4=error");

        assert_eq!(rig.play_at(LISTENER), NO_INSTANCE);

        assert!(log.drain().contains("output model model"));
    }
}

mod menus {
    use super::*;

    const PAUSE_AT_ONCE: u32 = 0x08;
    const PAUSE_WITH_FADE: u32 = 0x10;

    fn rig(flags: u32) -> Rig {
        let mut rig =
            Rig::from_catalog(catalog_pausing_with(flags), Some(SoundFileLoops::default()));
        rig.sync_with(None, false);
        rig
    }

    #[test]
    fn a_menu_pauses_a_sound_of_a_category_that_pauses_and_closing_it_resumes_the_sound() {
        let mut rig = rig(PAUSE_AT_ONCE);
        rig.play();
        assert!(rig.peak_over(SHORT) > 0.0);

        rig.sync_with(None, true);
        rig.peak_over(SHORT);
        assert_eq!(rig.peak_over(SHORT), 0.0);

        rig.sync_with(None, false);
        rig.peak_over(SHORT);
        assert!(rig.peak_over(SHORT) > 0.0);
    }

    #[test]
    fn a_sound_of_a_category_without_a_pause_flag_plays_on_through_a_menu() {
        let mut rig = rig(0x04);
        rig.play();

        rig.sync_with(None, true);
        rig.peak_over(SHORT);

        assert!(rig.peak_over(SHORT) > 0.0);
    }

    #[test]
    fn a_fade_pause_takes_the_assumed_fade_to_fall_silent() {
        let mut rig = rig(PAUSE_WITH_FADE);
        rig.play();
        rig.peak_over(SHORT);

        rig.sync_with(None, true);
        let during = rig.peak_over(MENU_PAUSE_FADE / 5);
        let near_end = rig.peak_over(MENU_PAUSE_FADE * 3 / 5);
        rig.peak_over(MENU_PAUSE_FADE);

        assert!(during > 0.0);
        assert!(near_end > 0.0, "it fell silent before the fade was over");
        assert_eq!(rig.peak_over(SHORT), 0.0);
    }

    #[test]
    fn a_resumed_one_shot_goes_on_from_where_it_was_paused() {
        let mut one_shot = Rig::from_catalog(
            {
                let mut catalog = catalog(false);
                catalog.sounds.categories.get_mut("footstep").unwrap().flags = PAUSE_AT_ONCE;
                catalog
            },
            Some(SoundFileLoops::default()),
        );
        one_shot.sync_with(None, false);
        one_shot.play();
        render(&mut one_shot.audio, SAMPLE_RATE, FILE_LENGTH * 3 / 5);

        one_shot.sync_with(None, true);
        render(&mut one_shot.audio, SAMPLE_RATE, FILE_LENGTH * 4);
        one_shot.sync_with(None, true);
        assert_eq!(one_shot.live(), 1, "the paused sound ended");

        one_shot.sync_with(None, false);
        render(&mut one_shot.audio, SAMPLE_RATE, FILE_LENGTH * 3 / 5);
        one_shot.sync_with(None, false);

        assert_eq!(one_shot.live(), 0, "it started over instead of resuming");
    }

    #[test]
    fn a_menu_reopened_before_the_close_was_read_still_ends_paused() {
        let mut rig = rig(PAUSE_AT_ONCE);
        rig.play();
        rig.sync_with(None, true);
        rig.peak_over(SHORT);

        rig.sync_with(None, false);
        rig.sync_with(None, true);
        rig.peak_over(SHORT);
        rig.sync_with(None, true);
        rig.peak_over(SHORT);

        assert_eq!(rig.peak_over(SHORT), 0.0);
    }

    #[test]
    fn a_menu_closed_before_the_open_was_read_still_ends_playing() {
        let mut rig = rig(PAUSE_AT_ONCE);
        rig.play();
        rig.peak_over(SHORT);

        rig.sync_with(None, true);
        rig.sync_with(None, false);
        rig.peak_over(SHORT);
        rig.sync_with(None, false);
        rig.peak_over(SHORT);

        assert!(rig.peak_over(SHORT) > 0.0);
    }

    #[test]
    fn a_sound_started_under_a_menu_gets_its_level_back_when_it_begins() {
        let mut rig = rig(PAUSE_AT_ONCE);
        let plain = {
            rig.play();
            rig.peak_over(SHORT)
        };
        let mut held = self::rig(PAUSE_AT_ONCE);
        held.sync_with(None, true);
        held.play();
        held.sync_with(None, false);
        held.peak_over(SHORT);
        held.sync_with(None, false);

        let after = held.peak_over(SHORT);

        assert!((after - plain).abs() < 1e-3, "{after} against {plain}");
    }

    #[test]
    fn a_sound_started_while_a_menu_is_open_is_silent_and_begins_when_it_closes() {
        let mut rig = rig(PAUSE_AT_ONCE);
        rig.sync_with(None, true);

        rig.play();
        rig.peak_over(SHORT);
        assert_eq!(rig.peak_over(FILE_LENGTH * 2), 0.0);
        rig.sync_with(None, true);
        assert_eq!(rig.live(), 1);

        rig.sync_with(None, false);
        rig.peak_over(SHORT);
        assert!(rig.peak_over(SHORT) > 0.0);
    }

    #[test]
    fn stopping_an_instance_that_is_fading_into_its_pause_cuts_it() {
        let mut rig = rig(PAUSE_WITH_FADE);
        let id = rig.play();
        rig.peak_over(SHORT);
        rig.sync_with(None, true);
        rig.peak_over(MENU_PAUSE_FADE / 5);

        rig.audio.stop_script_sound(id);

        assert_eq!(rig.live(), 0, "it plays out instead of being cut");
    }

    #[test]
    fn stopping_a_paused_instance_drops_it_and_nothing_is_heard_when_the_menu_closes() {
        let mut rig = rig(PAUSE_AT_ONCE);
        let id = rig.play();
        rig.peak_over(SHORT);
        rig.sync_with(None, true);
        rig.peak_over(SHORT);

        rig.audio.stop_script_sound(id);
        rig.sync_with(None, false);
        rig.peak_over(SHORT);

        assert_eq!(rig.live(), 0);
        assert_eq!(rig.peak_over(SHORT), 0.0);
    }
}

const BOTH: &str = "Both";

/// `BOTH` plays the stone file and the sprint file as two layers; the sprint file is the second.
fn two_layer_catalog(looping: bool) -> AnimationSoundCatalog {
    let mut catalog = catalog(looping);
    let looping_flags = if looping { LOOPING_FLAGS } else { 0x0100 };
    let mut second = standard("second", &[SPRINT_FILE], vec![]);
    second.looping_flags = looping_flags;
    catalog.sounds.descriptors.insert("second".into(), second);
    catalog
        .sounds
        .descriptors
        .insert("both".into(), compound("both", &["stone_sound", "second"]));
    catalog
        .by_editor_id
        .insert(BOTH.to_ascii_lowercase(), "both".to_owned());
    catalog
}

fn two_layer_rig(looping: bool) -> Rig {
    Rig::from_catalog(two_layer_catalog(looping), Some(SoundFileLoops::default()))
}

mod layers {
    use super::*;

    const SECOND_LAYER_SAMPLES: u32 = 800;

    fn shorter_second_layer(rig: &Rig) {
        write_audio_file(
            rig.root.path(),
            SPRINT_FILE,
            &sine_flac(SAMPLE_RATE, SECOND_LAYER_SAMPLES),
        );
    }

    #[test]
    fn an_instance_lives_until_its_longest_layer_ends() {
        let mut rig = two_layer_rig(false);
        shorter_second_layer(&rig);
        assert_ne!(rig.play_named(BOTH), NO_INSTANCE);
        render(&mut rig.audio, SAMPLE_RATE, FILE_LENGTH / 2);

        rig.sync();
        assert_eq!(rig.live(), 1, "forgotten while a layer still plays");

        render(&mut rig.audio, SAMPLE_RATE, FILE_LENGTH);
        rig.sync();
        assert_eq!(rig.live(), 0);
    }

    #[test]
    fn the_volume_reaches_every_layer() {
        let mut rig = two_layer_rig(true);
        let id = rig.play_named(BOTH);
        rig.audio.set_script_sound_volume(id, 0.0);
        rig.peak_over(SHORT);

        assert_eq!(rig.peak_over(SHORT), 0.0);
    }

    #[test]
    fn stopping_cuts_every_layer_that_does_not_loop() {
        let mut rig = two_layer_rig(false);
        let id = rig.play_named(BOTH);
        assert!(rig.peak_over(SHORT) > 0.0);

        rig.audio.stop_script_sound(id);
        rig.peak_over(SHORT);

        assert_eq!(rig.peak_over(SHORT), 0.0);
        assert_eq!(rig.live(), 0);
    }

    #[test]
    fn a_layer_that_fails_to_start_cuts_the_layers_started_before_it() {
        let mut rig = two_layer_rig(true);
        write_audio_file(
            rig.root.path(),
            SPRINT_FILE,
            &undecodable_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES),
        );
        let log = SharedBuffer::default();
        let _guard = log.capture("openfo4=error");

        assert_eq!(rig.play_named(BOTH), NO_INSTANCE);

        rig.peak_over(SHORT);
        assert_eq!(rig.peak_over(SHORT), 0.0, "{}", log.drain());
        assert_eq!(rig.live(), 0);
    }
}

/// What the audio of a loop plays, read from a file whose frames are told apart by their level.
mod loop_frames {
    use super::*;

    const FRAMES: usize = 4_000;
    const LOOP_START: usize = 1_000;
    const LOOP_END: usize = 1_999;
    const LEAD_IN: i16 = 15_000;
    const IN_LOOP: i16 = 5_000;
    const MARKED: i16 = 12_000;
    const TAIL: i16 = 30_000;
    /// The buffers rendered; the loop (1000 frames) comes around several times over them.
    const BUFFERS: usize = 120;
    /// Buffers the lead-in takes: 1000 frames of 128.
    const LEAD_IN_BUFFERS: usize = 12;

    /// The file: lead-in, then the loop with one frame at `marked_frame` raised, then the tail.
    fn samples(marked_frame: usize) -> Vec<i16> {
        (0..FRAMES)
            .map(|frame| match frame {
                frame if frame == marked_frame => MARKED,
                frame if frame < LOOP_START => LEAD_IN,
                frame if frame <= LOOP_END => IN_LOOP,
                _ => TAIL,
            })
            .collect()
    }

    /// The peak of every buffer, in the units of the file's sample values.
    fn peaks(marked_frame: usize) -> Vec<f32> {
        let mut rig = Rig::new(
            true,
            Some(loop_row(LOOP_START as u64, LOOP_END as u64, SAMPLE_RATE)),
        );
        write_audio_file(
            rig.root.path(),
            STONE_FILE,
            &flac_of_samples(SAMPLE_RATE, &samples(marked_frame)),
        );
        assert_ne!(rig.play(), NO_INSTANCE);
        let peaks: Vec<f32> = (0..BUFFERS)
            .map(|_| {
                rig.peak.take();
                render_buffer(&mut rig.audio);
                rig.peak.take()
            })
            .collect();
        let scale = peaks[0] / f32::from(LEAD_IN);
        peaks.iter().map(|peak| peak / scale).collect()
    }

    fn loudest_after_lead_in(marked_frame: usize) -> f32 {
        peaks(marked_frame)[LEAD_IN_BUFFERS..]
            .iter()
            .copied()
            .fold(0.0, f32::max)
    }

    fn assert_close(heard: f32, expected: i16) {
        let expected = f32::from(expected);
        assert!(
            (heard - expected).abs() < expected * 0.01,
            "{heard} against {expected}"
        );
    }

    #[test]
    fn the_first_frame_of_the_loop_repeats() {
        assert_close(loudest_after_lead_in(LOOP_START), MARKED);
    }

    #[test]
    fn the_last_frame_of_the_loop_repeats() {
        assert_close(loudest_after_lead_in(LOOP_END), MARKED);
    }

    #[test]
    fn neither_the_lead_in_nor_the_tail_is_heard_again() {
        assert_close(loudest_after_lead_in(LOOP_START + 1), MARKED);
    }
}

mod tracks_and_worlds {
    use super::*;

    #[test]
    fn script_sounds_filling_their_track_leave_the_animation_sounds_their_own() {
        let mut rig = Rig::one_shot();
        let ids: Vec<u64> = (0..SCRIPT_SOUND_CAPACITY).map(|_| rig.play()).collect();
        assert!(ids.iter().all(|id| *id != NO_INSTANCE));
        rig.sync();
        rig.peak_over(SHORT);

        rig.audio.play_animation_sound(SOUND).unwrap();

        assert!(rig.peak_over(SHORT) > 0.0);
    }

    #[test]
    fn a_full_script_track_logs_one_error_per_script_and_descriptor() {
        let mut rig = Rig::looping();
        for _ in 0..SCRIPT_SOUND_CAPACITY {
            rig.play();
        }
        let log = SharedBuffer::default();
        let _guard = log.capture("openfo4=error");

        let ids: Vec<u64> = (0..3).map(|_| rig.play()).collect();

        assert_eq!(ids, [NO_INSTANCE; 3]);
        assert_eq!(log.drain().lines().count(), 1);
    }

    #[test]
    fn leaving_the_world_stops_every_script_sound() {
        for phase in [Phase::MainMenu, Phase::SpawnSelect, Phase::Loading] {
            let mut rig = Rig::looping();
            rig.play();
            rig.play();
            assert!(rig.peak_over(SHORT) > 0.0);

            rig.audio.sync(AudioFrame::from(phase)).unwrap();
            rig.peak_over(SHORT);

            assert_eq!(rig.live(), 0, "{phase:?}");
            assert_eq!(rig.peak_over(SHORT), 0.0, "{phase:?}");
        }
    }

    #[test]
    fn a_sound_started_outside_the_world_gets_no_id_and_an_error_once() {
        let mut rig = Rig::looping();
        rig.audio.sync(AudioFrame::from(Phase::Loading)).unwrap();
        let log = SharedBuffer::default();
        let _guard = log.capture("openfo4=error");

        assert_eq!(rig.play(), NO_INSTANCE);
        assert_eq!(rig.play(), NO_INSTANCE);

        let logged = log.drain();
        assert_eq!(logged.matches(SCRIPT).count(), 1, "{logged}");
        assert!(logged.contains("Loading"), "{logged}");
        assert_eq!(rig.live(), 0);
    }

    #[test]
    fn sounds_play_again_when_the_world_is_back() {
        let mut rig = Rig::looping();
        rig.audio.sync(AudioFrame::from(Phase::Loading)).unwrap();
        rig.sync();

        assert_ne!(rig.play(), NO_INSTANCE);
        assert!(rig.peak_over(SHORT) > 0.0);
    }
}

mod failures {
    use super::*;

    const NEVER: &str = "Never";

    fn error_log_of(rig: &mut Rig, plays: &[(&str, &str)]) -> (Vec<u64>, String) {
        let log = SharedBuffer::default();
        let _guard = log.capture("openfo4::audio::instances=error");
        let ids = plays
            .iter()
            .map(|(script, name)| rig.audio.play_script_sound(script, name, None))
            .collect();
        (ids, log.drain())
    }

    fn rig_with_a_sound_no_condition_lets_play() -> Rig {
        let mut catalog = catalog(true);
        catalog.sounds.descriptors.insert(
            "never".into(),
            standard("never", &[STONE_FILE], first_person(0.0)),
        );
        catalog
            .by_editor_id
            .insert(NEVER.to_ascii_lowercase(), "never".to_owned());
        Rig::from_catalog(catalog, Some(SoundFileLoops::default()))
    }

    #[test]
    fn a_sound_whose_conditions_all_fail_says_so_and_not_that_a_file_is_missing() {
        let mut rig = rig_with_a_sound_no_condition_lets_play();

        let (ids, logged) = error_log_of(&mut rig, &[(SCRIPT, NEVER)]);

        assert_eq!(ids, [NO_INSTANCE]);
        assert!(logged.contains("conditions"), "{logged}");
        assert!(!logged.contains("missing"), "{logged}");
    }

    #[test]
    fn a_sound_whose_files_are_all_missing_names_them() {
        let mut rig = Rig::looping();
        std::fs::remove_file(rig.root.path().join("audio").join(STONE_FILE)).unwrap();

        let (ids, logged) = error_log_of(&mut rig, &[(SCRIPT, SOUND)]);

        assert_eq!(ids, [NO_INSTANCE]);
        assert!(logged.contains("missing"), "{logged}");
        assert!(logged.contains(STONE_FILE), "{logged}");
    }

    #[test]
    fn a_compound_with_a_missing_file_plays_the_rest_and_logs_the_missing_file_once() {
        let mut rig = two_layer_rig(true);
        std::fs::remove_file(rig.root.path().join("audio").join(SPRINT_FILE)).unwrap();

        let (ids, logged) = error_log_of(&mut rig, &[(SCRIPT, BOTH), (SCRIPT, BOTH)]);

        assert!(ids.iter().all(|id| *id != NO_INSTANCE), "{ids:?}");
        assert_eq!(logged.lines().count(), 1, "{logged}");
        assert!(logged.contains(SPRINT_FILE), "{logged}");
        assert!(rig.peak_over(SHORT) > 0.0);
    }

    #[test]
    fn a_failure_is_logged_once_whatever_the_case_of_the_script_and_the_descriptor() {
        let mut rig = Rig::looping();

        let (_, logged) = error_log_of(
            &mut rig,
            &[
                ("QuestScript", "NoSuchSound"),
                ("questscript", "NOSUCHSOUND"),
                ("QUESTSCRIPT", "nosuchsound"),
            ],
        );

        assert_eq!(logged.lines().count(), 1, "{logged}");
    }

    #[test]
    fn a_loop_that_repeats_a_finite_number_of_times_fails_naming_the_file() {
        let loops = SoundFileLoops::new([(
            STONE_FILE.to_owned(),
            SoundFileLoop {
                loop_start: 100,
                loop_end: 200,
                play_count: 3,
                sample_rate: SAMPLE_RATE,
            },
        )]);
        let mut rig = Rig::new(true, Some(loops));

        let (ids, logged) = error_log_of(&mut rig, &[(SCRIPT, SOUND)]);

        assert_eq!(ids, [NO_INSTANCE]);
        assert!(logged.contains(STONE_FILE), "{logged}");
        assert!(logged.contains("3 times"), "{logged}");
    }

    fn stops_recorded(rig: &Rig) -> usize {
        rig.events
            .kinds()
            .into_iter()
            .filter(|kind| *kind == EventKind::Stop)
            .count()
    }

    #[test]
    fn stopping_records_a_stop_for_each_layer_still_playing_and_none_for_one_that_ended() {
        let mut rig = two_layer_rig(false);
        write_audio_file(rig.root.path(), SPRINT_FILE, &sine_flac(SAMPLE_RATE, 800));
        let id = rig.play_named(BOTH);
        render(&mut rig.audio, SAMPLE_RATE, FILE_LENGTH / 2);

        rig.audio.stop_script_sound(id);

        assert_eq!(stops_recorded(&rig), 1);
    }

    #[test]
    fn stopping_an_instance_whose_layers_all_ended_records_no_stop() {
        let mut rig = Rig::one_shot();
        let id = rig.play();
        render(&mut rig.audio, SAMPLE_RATE, FILE_LENGTH * 2);

        rig.audio.stop_script_sound(id);

        assert_eq!(stops_recorded(&rig), 0);
    }
}

mod starting_by_form_key {
    use super::*;
    use crate::audio::sound_resolve::SoundLength;

    const KEY: &str = "stone_sound";

    fn rig_naming_the_descriptors(looping: bool) -> Rig {
        let mut catalog = two_layer_catalog(looping);
        for (key, name) in [(KEY, SOUND), ("both", BOTH)] {
            catalog.sounds.descriptors.get_mut(key).unwrap().editor_id = Some(name.to_owned());
        }
        Rig::from_catalog(catalog, Some(SoundFileLoops::default()))
    }

    fn start(rig: &mut Rig, key: &str) -> Option<crate::audio::ScriptSoundStart> {
        rig.audio.start_script_sound(SCRIPT, key, None)
    }

    #[test]
    fn a_one_shot_says_it_lasts_as_long_as_its_file() {
        let mut rig = rig_naming_the_descriptors(false);

        let started = start(&mut rig, KEY).expect("it starts");

        assert_eq!(started.length, SoundLength::Finite(FILE_LENGTH));
        assert!(rig.audio.is_script_sound_live(started.id));
    }

    #[test]
    fn a_compound_lasts_as_long_as_its_longest_layer() {
        let mut rig = rig_naming_the_descriptors(false);
        write_audio_file(rig.root.path(), SPRINT_FILE, &sine_flac(SAMPLE_RATE, 800));

        let started = start(&mut rig, "both").expect("it starts");

        assert_eq!(started.length, SoundLength::Finite(FILE_LENGTH));
    }

    #[test]
    fn a_sound_with_a_looping_layer_never_ends_by_itself() {
        let mut rig = rig_naming_the_descriptors(true);

        let started = start(&mut rig, KEY).expect("it starts");

        assert_eq!(started.length, SoundLength::Looping);
    }

    #[test]
    fn a_sound_that_cannot_start_gives_nothing_back() {
        let mut rig = rig_naming_the_descriptors(false);

        assert_eq!(start(&mut rig, "no_such_descriptor"), None);
    }

    #[test]
    fn a_stopped_sound_is_no_longer_live() {
        let mut rig = rig_naming_the_descriptors(false);
        let id = start(&mut rig, KEY).expect("it starts").id;

        rig.audio.stop_script_sound(id);

        assert!(!rig.audio.is_script_sound_live(id));
    }
}
