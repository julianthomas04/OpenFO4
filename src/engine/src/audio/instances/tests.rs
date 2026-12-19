use std::collections::HashMap;
use std::time::Duration;

use super::*;
use crate::assets::db::animation_sounds::AnimationSoundCatalog;
use crate::assets::db::sound_file_loops::SoundFileLoop;
use crate::audio::test_support::footsteps::{STONE_FILE, all_files, catalog as sound_tables};
use crate::audio::test_support::{
    HALF_SECOND_SAMPLES, MockAudio, PeakReader, SAMPLE_RATE, SEED, SharedBuffer,
    mock_manager_settings, render, sine_flac, write_audio_file,
};
use crate::audio::{AudioFrame, AudioSystem, LazySoundResolver, MenuMusicSettings};
use crate::game_flow::Phase;

const SOUND: &str = "StoneStep";
const SCRIPT: &str = "QuestScript";
const LOOPING_FLAGS: u32 = 0x0800;
const SHORT: Duration = Duration::from_millis(100);
const FILE_LENGTH: Duration = Duration::from_millis(500);

struct Rig {
    root: tempfile::TempDir,
    audio: MockAudio,
    peak: PeakReader,
}

impl Rig {
    fn new(looping: bool, loops: Option<SoundFileLoops>) -> Self {
        let root = tempfile::tempdir().unwrap();
        for file in all_files() {
            write_audio_file(
                root.path(),
                file,
                &sine_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES),
            );
        }
        let (manager_settings, peak) = mock_manager_settings(SAMPLE_RATE);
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
            catalog(looping),
            root.path().join("audio"),
            SEED,
        ));
        if let Some(loops) = loops {
            audio.set_sound_loops(loops);
        }
        Self { root, audio, peak }
    }

    fn looping() -> Self {
        Self::new(true, Some(SoundFileLoops::default()))
    }

    fn one_shot() -> Self {
        Self::new(false, Some(SoundFileLoops::default()))
    }

    fn play(&mut self) -> u64 {
        self.audio.play_script_sound(SCRIPT, SOUND)
    }

    fn sync(&mut self) {
        self.audio.sync(AudioFrame::from(Phase::InGame)).unwrap();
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
    fn a_stopped_instance_is_silent_and_forgotten() {
        let mut rig = Rig::looping();
        let id = rig.play();
        assert!(rig.peak_over(SHORT) > 0.0);

        rig.audio.stop_script_sound(id);
        rig.peak_over(SHORT);

        assert_eq!(rig.peak_over(SHORT), 0.0);
        assert_eq!(rig.live(), 0);
    }

    #[test]
    fn stopping_twice_is_ignored() {
        let mut rig = Rig::looping();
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
            .map(|(script, sound)| rig.audio.play_script_sound(script, sound))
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
        let capacity = crate::audio::sfx_output::SFX_SOUND_CAPACITY;
        let ids: Vec<u64> = (0..capacity).map(|_| rig.play()).collect();
        assert!(ids.iter().all(|id| *id != NO_INSTANCE));

        let (over, logged) = log_of(&mut rig, &[(SCRIPT, SOUND)]);

        assert_eq!(over, [NO_INSTANCE]);
        assert_ne!(logged, "");
        assert_eq!(rig.live(), capacity);
    }
}
