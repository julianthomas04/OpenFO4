//! The engine side of the `Sound` natives: a script's play, stop and volume reach the audio
//! system at once, and the sound's length is read from the sound files when there is no audio
//! device for a script that waits for it.

use glam::Vec3;

use super::LOG_TARGET;
use crate::audio::{AudioBackend, AudioSystem, LazySoundResolver};
use crate::papyrus::{SoundHost, SoundRequest, StartedSound};

/// Where lengths come from without an audio device, and the ids scripts get for the sounds that
/// are only timed there: they start at 1 and are never reused, like the ids of played sounds.
pub(in crate::rendering) struct SoundTiming {
    resolver: LazySoundResolver,
    last_id: i32,
}

impl SoundTiming {
    pub(in crate::rendering) fn new(resolver: LazySoundResolver) -> Self {
        Self {
            resolver,
            last_id: 0,
        }
    }

    pub(in crate::rendering) fn resolver_mut(&mut self) -> &mut LazySoundResolver {
        &mut self.resolver
    }

    fn next_id(&mut self) -> Option<i32> {
        let id = self.last_id.checked_add(1)?;
        self.last_id = id;
        Some(id)
    }
}

/// Where scripts' sounds go for the length of one run of the scripts. The ids scripts see are the
/// audio system's instance ids: they start at 1 and are never reused, and a Papyrus int holds
/// them far beyond what a play ever reaches.
pub(in crate::rendering) struct SoundSeam<'a, B: AudioBackend> {
    /// `None` without an audio device.
    audio: Option<&'a mut AudioSystem<B>>,
    /// Where lengths come from without an audio device.
    timing: Option<&'a mut SoundTiming>,
    /// Where the reference `key` stands, in game units; none when the data does not say.
    position: &'a dyn Fn(&str) -> Option<Vec3>,
    /// The key of the player's reference, whose sounds sound at the listener.
    player: &'a str,
}

impl<'a, B: AudioBackend> SoundSeam<'a, B> {
    /// Tells the audio system where the listener is (game units) first, so that a sound a script
    /// starts on the very first tick has a listener to be heard from.
    pub(in crate::rendering) fn new(
        mut audio: Option<&'a mut AudioSystem<B>>,
        timing: Option<&'a mut SoundTiming>,
        position: &'a dyn Fn(&str) -> Option<Vec3>,
        player: &'a str,
        listener: Vec3,
    ) -> Self {
        if let Some(audio) = audio.as_deref_mut() {
            audio.set_listener(listener);
        }
        Self {
            audio,
            timing,
            position,
            player,
        }
    }

    /// Where the sound of `request` stands: at the listener for the player's own sounds and
    /// for a sound with no source, at the source otherwise; `Err` with the key of a source whose
    /// position is not known.
    fn source_position<'r>(&self, request: &SoundRequest<'r>) -> Result<Option<Vec3>, &'r str> {
        let Some(source) = request.source.filter(|source| source.key != self.player) else {
            return Ok(None);
        };
        (self.position)(&source.key)
            .map(Some)
            .ok_or(source.key.as_str())
    }

    /// The length of the sound with no audio device, from the sound files alone. Nothing plays, but
    /// the sound gets an id of its own, so that a script cannot tell it from a played one and a
    /// stop of it ends the waits for it.
    fn timed_without_device(&mut self, request: &SoundRequest<'_>) -> Option<StartedSound> {
        let Some(timing) = self.timing.as_deref_mut() else {
            tracing::debug!(
                target: LOG_TARGET,
                "script sound {} of {} dropped: no audio device",
                request.sound.key,
                request.script
            );
            return None;
        };
        let key = &request.sound.key;
        let name = timing.resolver.editor_id_of(key).unwrap_or(key).to_owned();
        match timing.resolver.length_of_name(&name) {
            Ok(length) => {
                let Some(id) = timing.next_id() else {
                    crate::utils::error_once("sound-timing-ids", || {
                        format!(
                            "{LOG_TARGET}: the ids of sounds timed without an audio device are used up"
                        )
                    });
                    return None;
                };
                Some(StartedSound {
                    id,
                    seconds: length.seconds(),
                })
            }
            Err(error) => {
                let script = request.script;
                crate::utils::error_once(&format!("sound-timing:{script}:{name}"), || {
                    format!(
                        "{LOG_TARGET}: {script} cannot time the sound {name} without an audio device: {error}"
                    )
                });
                None
            }
        }
    }
}

impl<B: AudioBackend> SoundHost for SoundSeam<'_, B> {
    fn play(&mut self, request: &SoundRequest<'_>) -> Option<StartedSound> {
        if self.audio.is_none() {
            return self.timed_without_device(request);
        }
        let position = self.source_position(request);
        let audio = self.audio.as_deref_mut()?;
        let position = match position {
            Ok(position) => position,
            Err(source) => {
                audio.refuse_unplaced_script_sound(request.script, &request.sound.key, source);
                return None;
            }
        };
        let started = audio.start_script_sound(request.script, &request.sound.key, position)?;
        Some(StartedSound {
            id: i32::try_from(started.id).ok()?,
            seconds: started.length.seconds(),
        })
    }

    fn stop(&mut self, id: i32) {
        if let (Some(audio), Ok(id)) = (self.audio.as_deref_mut(), u64::try_from(id)) {
            audio.stop_script_sound(id);
        }
    }

    fn set_volume(&mut self, id: i32, volume: f32) {
        if let (Some(audio), Ok(id)) = (self.audio.as_deref_mut(), u64::try_from(id)) {
            audio.set_script_sound_volume(id, volume);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::time::Duration;

    use super::*;
    use crate::assets::db::sound_file_loops::SoundFileLoops;
    use crate::audio::test_support::footsteps::{STONE_FILE, all_files};
    use crate::audio::test_support::{
        HALF_SECOND_SAMPLES, MockAudio, SAMPLE_RATE, SEED, SharedBuffer, mock_manager_settings,
        sine_flac, write_audio_file,
    };
    use crate::audio::{AudioFrame, MenuMusicSettings};
    use crate::game_flow::Phase;
    use crate::papyrus::HostIdentity;
    use crate::rendering::script_link::sound_fixture::{SOUND, catalog};

    #[test]
    fn timed_script_sound_keeps_duration() {
        use crate::audio::test_support::scene_voice::VoiceAudio;

        let fixture = VoiceAudio::new();
        let mut timing = SoundTiming::new(fixture.resolver(false));
        let started = start_timed_test_sound(&mut timing);

        assert_eq!(started.and_then(|start| start.seconds), Some(1.0));
    }

    #[test]
    fn no_device_preserves_script_sound_ids() {
        use crate::audio::sound_resolve::SoundLength;
        use crate::audio::test_support::scene_voice::{CATEGORY, FILE, MODEL, VoiceAudio};

        let fixture = VoiceAudio::new();
        let mut timing = SoundTiming::new(fixture.resolver(false));
        let first = start_timed_test_sound(&mut timing);
        let line = timing.resolver_mut().timing_of_file(FILE, MODEL, CATEGORY);
        let second = start_timed_test_sound(&mut timing);

        assert!(
            matches!(line, Ok(line) if line.length == SoundLength::Finite(Duration::from_secs(1)))
        );
        assert!(
            matches!((first, second), (Some(first), Some(second)) if first.id > 0 && second.id > first.id)
        );
    }

    fn start_timed_test_sound(timing: &mut SoundTiming) -> Option<StartedSound> {
        use crate::audio::test_support::scene_voice::DESCRIPTOR;

        let mut seam = SoundSeam::new(
            None::<&mut MockAudio>,
            Some(timing),
            &|_| None,
            "listener",
            Vec3::ZERO,
        );
        let sound = identity(DESCRIPTOR);
        seam.play(&SoundRequest {
            script: "timing",
            sound: &sound,
            source: None,
        })
    }

    const PLAYER: &str = "player";
    const LOUD_LEVER: &str = "lever";
    const LISTENER: Vec3 = Vec3::new(100.0, 200.0, 300.0);

    fn identity(key: &str) -> HostIdentity {
        HostIdentity {
            host_id: None,
            key: key.to_owned(),
        }
    }

    struct Rig {
        audio: MockAudio,
        root: tempfile::TempDir,
    }

    fn rig(looping: bool) -> Rig {
        rig_heard_from(looping, Some(LISTENER))
    }

    fn rig_heard_from(looping: bool, listener: Option<Vec3>) -> Rig {
        let root = tempfile::tempdir().unwrap();
        for file in all_files() {
            write_audio_file(
                root.path(),
                file,
                &sine_flac(SAMPLE_RATE, HALF_SECOND_SAMPLES),
            );
        }
        let (manager_settings, _) = mock_manager_settings(SAMPLE_RATE);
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
        audio.set_sound_loops(SoundFileLoops::default());
        audio
            .sync(AudioFrame {
                listener,
                ..AudioFrame::from(Phase::InGame)
            })
            .unwrap();
        Rig { audio, root }
    }

    fn timing_resolver(rig: &Rig, looping: bool) -> SoundTiming {
        SoundTiming::new(LazySoundResolver::new(
            catalog(looping),
            rig.root.path().join("audio"),
            SEED,
        ))
    }

    /// The keys the seam asked positions of, and the answers it was given.
    struct Positions {
        asked: RefCell<Vec<String>>,
    }

    impl Positions {
        fn new() -> Self {
            Self {
                asked: RefCell::new(Vec::new()),
            }
        }

        fn lookup(&self, key: &str) -> Option<Vec3> {
            self.asked.borrow_mut().push(key.to_owned());
            (key == LOUD_LEVER).then_some(Vec3::new(150.0, 200.0, 300.0))
        }
    }

    fn request<'a>(sound: &'a HostIdentity, source: Option<&'a HostIdentity>) -> SoundRequest<'a> {
        SoundRequest {
            script: "QuestScript",
            sound,
            source,
        }
    }

    fn play_from(
        rig: &mut Rig,
        positions: &Positions,
        source: Option<&str>,
    ) -> Option<StartedSound> {
        let lookup = |key: &str| positions.lookup(key);
        let mut seam = SoundSeam::new(Some(&mut rig.audio), None, &lookup, PLAYER, LISTENER);
        let sound = identity(SOUND);
        let source = source.map(identity);
        seam.play(&request(&sound, source.as_ref()))
    }

    #[test]
    fn a_positioned_sound_started_on_the_first_tick_is_heard_because_the_seam_set_the_listener() {
        let mut rig = rig_heard_from(false, None);
        let positions = Positions::new();
        let lookup = |key: &str| positions.lookup(key);
        let sound = identity(SOUND);
        let lever = identity(LOUD_LEVER);

        let mut seam = SoundSeam::new(Some(&mut rig.audio), None, &lookup, PLAYER, LISTENER);

        assert!(seam.play(&request(&sound, Some(&lever))).is_some());
    }

    #[test]
    fn a_play_answers_the_id_of_an_instance_that_plays_for_the_length_of_its_file() {
        let mut rig = rig(false);

        let started = play_from(&mut rig, &Positions::new(), None).expect("it starts");

        assert!(started.id > 0);
        assert_eq!(started.seconds, Some(0.5));
        assert!(
            rig.audio.is_script_sound_live(started.id as u64),
            "{STONE_FILE}"
        );
    }

    #[test]
    fn a_looping_sound_has_no_length() {
        let mut rig = rig(true);

        let started = play_from(&mut rig, &Positions::new(), None).expect("it starts");

        assert_eq!(started.seconds, None);
    }

    #[test]
    fn a_sound_that_cannot_start_answers_nothing_and_leaves_no_instance() {
        let mut rig = rig(false);
        let positions = Positions::new();
        let lookup = |key: &str| positions.lookup(key);
        let mut seam = SoundSeam::new(Some(&mut rig.audio), None, &lookup, PLAYER, LISTENER);
        let unknown = identity("no_such_descriptor");

        assert_eq!(seam.play(&request(&unknown, None)), None);
    }

    #[test]
    fn a_source_is_looked_up_by_its_key_and_the_sound_stands_where_it_is() {
        let mut rig = rig(false);
        let positions = Positions::new();

        let started = play_from(&mut rig, &positions, Some(LOUD_LEVER));

        assert!(started.is_some());
        assert_eq!(*positions.asked.borrow(), [LOUD_LEVER]);
    }

    #[test]
    fn a_source_the_data_does_not_place_plays_nothing_and_is_an_error_once_per_script_and_sound() {
        let mut rig = rig(false);
        let positions = Positions::new();
        let log = SharedBuffer::default();
        let _guard = log.capture("openfo4=error");

        let first = play_from(&mut rig, &positions, Some("far_away"));
        let second = play_from(&mut rig, &positions, Some("far_away"));

        assert_eq!((first, second), (None, None));
        assert_eq!(*positions.asked.borrow(), ["far_away", "far_away"]);
        let logged = log.drain();
        assert_eq!(logged.matches("QuestScript").count(), 1, "{logged}");
        assert!(logged.contains("far_away"), "{logged}");
    }

    #[test]
    fn the_player_as_a_source_is_not_looked_up_and_sounds_at_the_listener() {
        let mut rig = rig(false);
        let positions = Positions::new();

        let started = play_from(&mut rig, &positions, Some(PLAYER));

        assert!(started.is_some());
        assert!(positions.asked.borrow().is_empty());
    }

    #[test]
    fn stopping_an_id_cuts_that_instance_and_any_other_id_is_ignored() {
        let mut rig = rig(false);
        let positions = Positions::new();
        let id = play_from(&mut rig, &positions, None).unwrap().id;
        let lookup = |key: &str| positions.lookup(key);
        let mut seam = SoundSeam::new(Some(&mut rig.audio), None, &lookup, PLAYER, LISTENER);

        for unknown in [0, -3, id + 1000] {
            seam.stop(unknown);
            seam.set_volume(unknown, 0.5);
        }
        assert!(seam.audio.as_ref().unwrap().is_script_sound_live(id as u64));
        seam.stop(id);

        assert!(!rig.audio.is_script_sound_live(id as u64));
    }

    #[test]
    fn without_an_audio_device_a_sound_is_timed_from_its_files_and_nothing_plays() {
        let rig = rig(false);
        let mut timing = timing_resolver(&rig, false);
        let lookup = |_: &str| None;
        let mut seam = SoundSeam::<kira::backend::mock::MockBackend>::new(
            None,
            Some(&mut timing),
            &lookup,
            PLAYER,
            LISTENER,
        );
        let sound = identity(SOUND);

        let started = seam.play(&request(&sound, None));

        assert_eq!(
            started,
            Some(StartedSound {
                id: 1,
                seconds: Some(0.5)
            })
        );
    }

    #[test]
    fn without_an_audio_device_every_timed_sound_gets_an_id_of_its_own_across_seams() {
        let rig = rig(false);
        let mut timing = timing_resolver(&rig, false);
        let lookup = |_: &str| None;
        let sound = identity(SOUND);

        let ids: Vec<i32> = (0..3)
            .map(|_| {
                let mut seam = SoundSeam::<kira::backend::mock::MockBackend>::new(
                    None,
                    Some(&mut timing),
                    &lookup,
                    PLAYER,
                    LISTENER,
                );
                seam.play(&request(&sound, None)).expect("it is timed").id
            })
            .collect();

        assert_eq!(ids, [1, 2, 3]);
    }

    #[test]
    fn without_an_audio_device_the_ids_run_out_with_nothing_started() {
        let rig = rig(false);
        let mut timing = timing_resolver(&rig, false);
        timing.last_id = i32::MAX;
        let lookup = |_: &str| None;
        let mut seam = SoundSeam::<kira::backend::mock::MockBackend>::new(
            None,
            Some(&mut timing),
            &lookup,
            PLAYER,
            LISTENER,
        );
        let sound = identity(SOUND);

        assert_eq!(seam.play(&request(&sound, None)), None);
    }

    #[test]
    fn without_an_audio_device_a_looping_sound_has_no_length() {
        let rig = rig(true);
        let mut timing = timing_resolver(&rig, true);
        let lookup = |_: &str| None;
        let mut seam = SoundSeam::<kira::backend::mock::MockBackend>::new(
            None,
            Some(&mut timing),
            &lookup,
            PLAYER,
            LISTENER,
        );
        let sound = identity(SOUND);

        assert_eq!(
            seam.play(&request(&sound, None)),
            Some(StartedSound {
                id: 1,
                seconds: None
            })
        );
    }

    #[test]
    fn without_an_audio_device_and_without_sound_data_nothing_starts() {
        let lookup = |_: &str| None;
        let mut seam = SoundSeam::<kira::backend::mock::MockBackend>::new(
            None, None, &lookup, PLAYER, LISTENER,
        );
        let sound = identity(SOUND);

        assert_eq!(seam.play(&request(&sound, None)), None);
        seam.stop(1);
        seam.set_volume(1, 1.0);
    }

    #[test]
    fn without_an_audio_device_a_sound_that_cannot_be_timed_starts_nothing() {
        let rig = rig(false);
        let mut timing = timing_resolver(&rig, false);
        let lookup = |_: &str| None;
        let mut seam = SoundSeam::<kira::backend::mock::MockBackend>::new(
            None,
            Some(&mut timing),
            &lookup,
            PLAYER,
            LISTENER,
        );
        let unknown = identity("no_such_descriptor");

        assert_eq!(seam.play(&request(&unknown, None)), None);
    }
}
