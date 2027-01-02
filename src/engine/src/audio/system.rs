use std::path::{Path, PathBuf};
use std::time::Duration;

use glam::Vec3;
use kira::sound::PlaybackState;
use kira::track::MainTrackBuilder;
use kira::{AudioManager, AudioManagerSettings, DefaultBackend};

use super::animation_sounds::AnimationSounds;
use super::backend::AudioBackend;
use super::backend_errors::BackendErrorReporter;
use super::clock::AudioClock;
use super::diagnostics::AudioDiagnostics;
use super::error::AudioError;
use super::event_log::JsonlSink;
use super::events::{AudioEventRecorder, AudioEventSink};
use super::footsteps::Footsteps;
use super::hud_sounds::{HUD_SOUND_SOURCE, HudSoundEvent};
use super::instances::{FileSoundRequest, InstanceError, SCRIPT_SOUND_CAPACITY, SoundInstances};
use super::item_sounds::{ItemSoundKind, ItemSounds};
use super::lazy_resolver::LazySoundResolver;
use super::music::{MusicCommand, MusicDirector};
use super::music_output::{MusicOutput, Playing, SoundSettings, open_music_file};
use super::one_shots::{OneShotSoundError, OneShotSounds};
use super::place::PlaceSnapshot;
use super::settings::MenuMusicSettings;
use super::sfx_output::{SFX_SOUND_CAPACITY, SfxOutput};
use super::sound_resolve::SoundLength;
use super::wav_tap::{self, WavTapHandle};
use super::weather::{WeatherAudio, WeatherAudioInput, WeatherPlay, report_disabled};
use super::weather_output::WeatherOutput;
use super::world_music::WorldMusic;
use super::world_playback::WorldPlayback;
use crate::assets::db::sound_file_loops::SoundFileLoops;
use crate::assets::layout;
use crate::conditions::GameTime;
use crate::footsteps::FootstepEvent;
use crate::game_flow::Phase;

/// What the audio needs to know once per frame.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioFrame {
    pub phase: Phase,
    pub dt: Duration,
    /// The game clock, for the music track conditions.
    pub time: GameTime,
    /// The player's place when it was polled this frame.
    pub place: Option<PlaceSnapshot>,
    /// The weather the player is under; `None` where there is none, which leaves the weather
    /// silent.
    pub weather: Option<WeatherAudioInput>,
    /// Where the listener is, in game units; script sounds with a position fade with the distance
    /// to it. Its direction is not carried: nothing pans by it yet.
    pub listener: Option<Vec3>,
    /// Whether a menu is open, which pauses the sounds of the categories that ask for it.
    pub menu_open: bool,
}

/// A script sound that started: its instance id and how long it plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptSoundStart {
    pub id: u64,
    pub length: SoundLength,
    pub pauses_in_menus: bool,
}

/// A frame without a place, time or weather, for tests that only follow the phase.
#[cfg(any(test, feature = "test-support"))]
impl From<Phase> for AudioFrame {
    fn from(phase: Phase) -> Self {
        Self {
            phase,
            dt: Duration::ZERO,
            time: GameTime::at_hour(0.0),
            place: None,
            weather: None,
            listener: None,
            menu_open: false,
        }
    }
}

/// The audio output and what plays on it. Generic over kira's backend so tests can drive a mock.
pub struct AudioSystem<B: AudioBackend = DefaultBackend> {
    manager: AudioManager<B>,
    output: MusicOutput,
    sfx: SfxOutput,
    /// The sounds scripts start, on a track of their own so that they can never take the room of
    /// the footsteps and animation sounds.
    script_output: SfxOutput,
    weather_output: WeatherOutput,
    footsteps: Option<Footsteps>,
    item_sounds: Option<ItemSounds>,
    /// The descriptors of the whole catalog, shared by the sounds animations and scripts name.
    sound_resolver: Option<LazySoundResolver>,
    animation_sounds: AnimationSounds,
    /// The sound records [`Self::play_sound_once`] plays.
    one_shots: Option<OneShotSounds>,
    script_sounds: SoundInstances,
    /// `None` while there are no weather sounds, and for good once their data failed.
    weather: Option<WeatherAudio>,
    /// The phase of the latest frame; footsteps, item sounds and weather play only in a gameplay phase.
    phase: Phase,
    menu: Option<Playing>,
    world: Option<WorldPlayback>,
    director: MusicDirector,
    settings: MenuMusicSettings,
    audio_dir: PathBuf,
    menu_path: PathBuf,
    /// The time the frames have added up to; plan timers run on it.
    plan_time: Duration,
    backend_errors: BackendErrorReporter,
    events: AudioEventRecorder,
    /// Declared last: the recording ends when the audio is dropped, after the output has stopped.
    mix_recording: Option<WavTapHandle>,
}

impl AudioSystem {
    /// Opens the default audio device. A device that cannot be opened is logged and leaves the
    /// game silent (`None`), without creating any file of `diagnostics`; a music file that is
    /// missing or cannot be decoded is a broken install and an error, and so is a file
    /// `diagnostics` asks for that cannot be written.
    pub fn open_default(
        asset_root: &Path,
        settings: MenuMusicSettings,
        diagnostics: &AudioDiagnostics,
    ) -> Result<Option<Self>, AudioError> {
        Self::open_with(
            |main_track_builder| AudioManagerSettings {
                main_track_builder,
                ..AudioManagerSettings::default()
            },
            asset_root,
            settings,
            diagnostics,
        )
    }
}
impl<B: AudioBackend> AudioSystem<B> {
    /// `open_default` for any backend: `manager_settings` makes the backend's settings around the
    /// main track, which carries the effects `diagnostics` asks for.
    pub(super) fn open_with(
        manager_settings: impl FnOnce(MainTrackBuilder) -> AudioManagerSettings<B>,
        asset_root: &Path,
        settings: MenuMusicSettings,
        diagnostics: &AudioDiagnostics,
    ) -> Result<Option<Self>, AudioError> {
        let mut main_track = MainTrackBuilder::new();
        let clock = diagnostics.is_requested().then(|| {
            let (effect, clock) = AudioClock::new();
            main_track.add_effect(effect);
            clock
        });
        let recording = diagnostics.mix_wav.as_deref().map(|path| {
            let (effect, recording) = wav_tap::create(path);
            main_track.add_effect(effect);
            recording
        });
        let mut audio = match Self::new(manager_settings(main_track), asset_root, settings) {
            Err(AudioError::Device(cause)) => {
                tracing::error!("audio is disabled, cannot open the audio device: {cause}");
                if diagnostics.is_requested() {
                    tracing::warn!("audio diagnostics ignored: no audio device");
                }
                return Ok(None);
            }
            other => other?,
        };
        if let (Some(path), Some(clock)) = (diagnostics.event_log.as_deref(), clock) {
            audio.set_event_sink(Box::new(JsonlSink::create(path)?), clock);
        }
        let events = audio.events.clone();
        audio.mix_recording = recording
            .map(|recording| recording.start(events))
            .transpose()?;
        diagnostics.announce();
        Ok(Some(audio))
    }
    pub fn new(
        manager_settings: AudioManagerSettings<B>,
        asset_root: &Path,
        settings: MenuMusicSettings,
    ) -> Result<Self, AudioError> {
        let audio_dir = PathBuf::from(layout::audio_dir(&asset_root.to_string_lossy()));
        let menu_path = audio_dir.join(layout::audio_key(&settings.file)?);
        if settings.enabled {
            open_music_file(&menu_path, true)?;
        }
        let mut manager = AudioManager::new(manager_settings)
            .map_err(|error| AudioError::Device(B::describe_setup_error(&error)))?;
        let output = MusicOutput::new(&mut manager, audio_dir.clone())?;
        let sfx = SfxOutput::new(&mut manager, audio_dir.clone(), SFX_SOUND_CAPACITY)?;
        let script_output = SfxOutput::new(&mut manager, audio_dir.clone(), SCRIPT_SOUND_CAPACITY)?;
        let weather_output = WeatherOutput::new(&mut manager, audio_dir.clone())?;
        Ok(Self {
            manager,
            output,
            sfx,
            script_output,
            weather_output,
            footsteps: None,
            item_sounds: None,
            sound_resolver: None,
            animation_sounds: AnimationSounds::default(),
            one_shots: None,
            script_sounds: SoundInstances::default(),
            weather: None,
            phase: Phase::MainMenu,
            menu: None,
            world: None,
            director: MusicDirector::new(settings.enabled),
            settings,
            audio_dir,
            menu_path,
            plan_time: Duration::ZERO,
            backend_errors: BackendErrorReporter::default(),
            events: AudioEventRecorder::default(),
            mix_recording: None,
        })
    }

    /// Records what the audio plays to `sink` from now on, stamped by `clock`, which counts the
    /// frames the backend renders (see `audio::clock`) and has to be driven by an effect on the
    /// main track.
    pub fn set_event_sink(&mut self, sink: Box<dyn AudioEventSink>, clock: AudioClock) {
        let events = AudioEventRecorder::new(sink, clock);
        self.output.set_events(events.clone());
        self.sfx.set_events(events.clone());
        self.script_output.set_events(events.clone());
        self.weather_output.set_events(events.clone());
        self.events = events;
    }

    /// Lets the world music play from `Phase::Revealing` on.
    pub fn set_world_music(&mut self, music: WorldMusic) {
        self.world = Some(WorldPlayback::new(music, self.audio_dir.clone()));
    }

    /// Lets `play_footstep` play the footstep sounds.
    pub fn set_footsteps(&mut self, footsteps: Footsteps) {
        self.footsteps = Some(footsteps);
    }

    /// Lets `play_item_sound` play the item pick-up and put-down sounds.
    pub fn set_item_sounds(&mut self, sounds: ItemSounds) {
        self.item_sounds = Some(sounds);
    }

    /// Sets the resolver of the sound descriptors that `play_animation_sound` and
    /// `play_script_sound` play from.
    pub fn set_sound_resolver(&mut self, resolver: LazySoundResolver) {
        self.sound_resolver = Some(resolver);
    }

    /// Lets `play_sound_once` play the sound records of `sounds`.
    pub fn set_one_shot_sounds(&mut self, sounds: OneShotSounds) {
        self.one_shots = Some(sounds);
    }

    /// Lets the frames' weather play as loops and thunder; replaces the weather sounds set before.
    pub fn set_weather(&mut self, weather: WeatherAudio) {
        self.weather = Some(weather);
    }

    /// Plays the sounds of one footstep; `material` is the hash of the surface's material (see
    /// `audio::footsteps`). The step is dropped outside the gameplay phases (`Revealing` and
    /// `InGame`, where the world music plays too) and while no footsteps are set. An error is
    /// fatal: footstep data that cannot be used, or a file that cannot be decoded or played.
    pub fn play_footstep(
        &mut self,
        event: FootstepEvent,
        material: Option<u32>,
    ) -> Result<(), AudioError> {
        if !self.phase.in_world() {
            return Ok(());
        }
        let Some(footsteps) = &mut self.footsteps else {
            return Ok(());
        };
        for layer in footsteps.step(event, material)? {
            self.sfx.play_layer(&layer)?;
        }
        Ok(())
    }

    /// Plays the sound of one inventory change; dropped outside the gameplay phases (`in_world`)
    /// and while no item sounds are set, like `play_footstep`. An error is fatal: item sound data
    /// that cannot be used, or a file that cannot be decoded or played.
    pub fn play_item_sound(&mut self, item: &str, kind: ItemSoundKind) -> Result<(), AudioError> {
        if !self.phase.in_world() {
            return Ok(());
        }
        let Some(sounds) = &mut self.item_sounds else {
            return Ok(());
        };
        if let Some(layer) = sounds.sound(item, kind)? {
            self.sfx.play_layer(&layer)?;
        }
        Ok(())
    }

    /// Tells the script sounds where the listener is now (game units), between two syncs, so a
    /// sound that a script starts before the next one has a listener to be heard from.
    pub fn set_listener(&mut self, listener: Vec3) {
        self.script_sounds.set_listener(listener);
    }

    /// Lets script sounds loop where the installer found the loop points of their files.
    pub fn set_sound_loops(&mut self, loops: SoundFileLoops) {
        self.script_sounds.set_loops(loops);
    }

    /// Starts the sound of the descriptor with the editor id `descriptor` for `script` and returns
    /// the id of the instance, or 0 when it cannot start (an error logged once per script and
    /// descriptor, never fatal). With a `source` in game units it stands there, fixed, and fades
    /// with its distance to the listener; without one it sounds at the listener.
    pub fn play_script_sound(
        &mut self,
        script: &str,
        descriptor: &str,
        source: Option<Vec3>,
    ) -> u64 {
        if !self.phase.in_world() {
            return self.script_sounds.refuse(
                script,
                descriptor,
                &InstanceError::NotInWorld(self.phase),
            );
        }
        self.script_sounds.play(
            &mut self.script_output,
            self.sound_resolver.as_mut(),
            script,
            descriptor,
            source,
        )
    }

    /// Plays the sound descriptor `form_key` for `script` like `play_script_sound`, and says how
    /// long it plays; none when it did not start (an error is logged once per script and
    /// descriptor).
    pub fn start_script_sound(
        &mut self,
        script: &str,
        form_key: &str,
        source: Option<Vec3>,
    ) -> Option<ScriptSoundStart> {
        let name = self.descriptor_name(form_key);
        let id = self.play_script_sound(script, &name, source);
        self.started(id)
    }

    pub fn start_script_file(
        &mut self,
        script: &str,
        request: &FileSoundRequest<'_>,
    ) -> Option<ScriptSoundStart> {
        if !self.phase.in_world() {
            self.script_sounds.refuse(
                script,
                request.file_key,
                &InstanceError::NotInWorld(self.phase),
            );
            return None;
        }
        let id = self.script_sounds.play_file(
            &mut self.script_output,
            self.sound_resolver.as_mut(),
            script,
            request,
        );
        self.started(id)
    }

    fn started(&self, id: u64) -> Option<ScriptSoundStart> {
        Some(ScriptSoundStart {
            id,
            length: self.script_sounds.length_of(id)?,
            pauses_in_menus: self.script_sounds.pauses_in_menus(id)?,
        })
    }

    /// The editor id of the sound descriptor `form_key`, or the key itself when it has none.
    fn descriptor_name(&self, form_key: &str) -> String {
        self.sound_resolver
            .as_ref()
            .and_then(|resolver| resolver.editor_id_of(form_key))
            .unwrap_or(form_key)
            .to_owned()
    }

    /// Refuses the sound `form_key` of `script` because its `source` stands nowhere the data
    /// knows: an error once per script and descriptor, and no sound.
    pub fn refuse_unplaced_script_sound(&mut self, script: &str, form_key: &str, source: &str) {
        let name = self.descriptor_name(form_key);
        let error = InstanceError::UnplacedSource(source.to_owned());
        self.script_sounds.refuse(script, &name, &error);
    }

    /// Plays the sound of an event the HUD announces, at the listener, on the track of the script
    /// sounds. Dropped outside the world like them; a sound that cannot play is an error logged
    /// once per event, never fatal.
    pub fn play_hud_event(&mut self, event: HudSoundEvent) {
        self.play_script_sound(HUD_SOUND_SOURCE, event.descriptor(), None);
    }

    /// Whether the script sound instance `id` still plays.
    pub fn is_script_sound_live(&self, id: u64) -> bool {
        self.script_sounds.length_of(id).is_some()
    }

    /// Cuts the script sound instance `id`; an unknown or finished id is ignored.
    pub fn stop_script_sound(&mut self, id: u64) {
        self.script_sounds.stop(&self.script_output, id);
    }

    /// Sets the volume of the script sound instance id (linear, 0 to 1, on top of its descriptor's
    /// gain); an unknown or finished id is ignored.
    pub fn set_script_sound_volume(&mut self, id: u64, volume: f32) {
        self.script_sounds
            .set_volume(&self.script_output, id, volume);
    }

    /// Plays the sound the animation names by the editor id of its descriptor; dropped outside the
    /// gameplay phases (`in_world`) and while no animation sounds are set, like `play_footstep`. A name that cannot be played is silent (see `AnimationSounds`); a file that
    /// cannot be decoded or played is a fatal error.
    pub fn play_animation_sound(&mut self, name: &str) -> Result<(), AudioError> {
        if !self.phase.in_world() {
            tracing::debug!("animation sound {name} dropped in phase {:?}", self.phase);
            return Ok(());
        }
        let Some(resolver) = &mut self.sound_resolver else {
            tracing::debug!("animation sound {name} dropped: no sound resolver is set");
            return Ok(());
        };
        for layer in self.animation_sounds.sound(resolver, name) {
            self.sfx.play_layer(&layer)?;
        }
        Ok(())
    }

    /// Plays the sound record `descriptor` once at the listener, without direction or distance;
    /// dropped outside the gameplay phases (`in_world`) and while no one-shot sounds are set, like
    /// `play_item_sound`. An error is fatal: a descriptor that is not among the sounds set, or a
    /// file that cannot be decoded or played.
    pub fn play_sound_once(&mut self, descriptor: &str) -> Result<(), AudioError> {
        if !self.phase.in_world() {
            return Ok(());
        }
        let Some(sounds) = &mut self.one_shots else {
            return Ok(());
        };
        if let Some(layer) = sounds.layer(descriptor).map_err(OneShotSoundError::from)? {
            self.sfx.play_layer(&layer)?;
        }
        Ok(())
    }

    /// Applies what the game flow's phase, the player's place and the weather ask of the audio;
    /// call once per frame. Weather sounds play in the gameplay phases only: in any other phase, or
    /// without a weather, the loops fade out and the thunder on its way is dropped. An error is
    /// fatal: a music file cannot be played or turned out damaged, or the music data is unusable.
    /// The weather sounds never are: a weather sound file that fails is logged and left out, and
    /// weather sound data that fails turns the weather sounds off (see `WeatherOutput`).
    pub fn sync(&mut self, frame: impl Into<AudioFrame>) -> Result<(), AudioError> {
        let frame = frame.into();
        self.plan_time += frame.dt;
        self.events.advance();
        self.phase = frame.phase;
        self.report_backend_errors();
        if !frame.phase.in_world() {
            self.script_sounds.stop_all(&self.script_output);
        }
        self.script_sounds.update(frame.listener, frame.menu_open);
        self.script_sounds.remove_finished();
        self.check_music_streams()?;
        for command in self.director.update(frame.phase) {
            self.apply(command)?;
        }
        if let Some(world) = &mut self.world {
            world.sync(
                &mut self.output,
                self.plan_time,
                frame.time,
                frame.place.as_ref(),
            )?;
        }
        self.sync_weather(frame.weather.as_ref(), frame.time);
        Ok(())
    }

    pub fn music_state(&self) -> Option<PlaybackState> {
        self.menu.as_ref().map(Playing::state)
    }

    /// The playback position of the menu music in seconds.
    pub fn music_position(&self) -> Option<f64> {
        self.menu.as_ref().map(Playing::position)
    }

    pub fn world_music(&self) -> Option<&WorldMusic> {
        self.world.as_ref().map(WorldPlayback::music)
    }

    /// How many world music sounds are playing or fading in the current plan.
    pub fn world_sound_count(&self) -> usize {
        self.world.as_ref().map_or(0, WorldPlayback::sound_count)
    }

    pub fn manager_mut(&mut self) -> &mut AudioManager<B> {
        &mut self.manager
    }

    #[cfg(test)]
    pub(super) fn world_sound_file_names(&self) -> Vec<String> {
        self.world
            .as_ref()
            .map_or_else(Vec::new, WorldPlayback::sound_file_names)
    }

    #[cfg(test)]
    pub(crate) fn live_script_sounds(&self) -> usize {
        self.script_sounds.len()
    }

    #[cfg(test)]
    pub(super) fn decoded_sfx_count(&self) -> usize {
        self.sfx.decoded_count()
    }

    #[cfg(test)]
    pub(super) fn playing_loop_files(&self) -> Vec<&str> {
        self.weather_output.playing_files()
    }

    /// The weather sounds that are playing or fading out.
    #[cfg(test)]
    pub(super) fn weather_sound_count(&self) -> usize {
        self.weather_output.sound_count()
    }

    #[cfg(test)]
    pub(super) fn retiring_music_count(&self) -> usize {
        self.output.retiring_count()
    }

    fn apply(&mut self, command: MusicCommand) -> Result<(), AudioError> {
        match command {
            MusicCommand::StartMenu => self.start_menu(),
            MusicCommand::StopMenu => {
                self.fade_out_menu();
                Ok(())
            }
            MusicCommand::StartWorld => {
                if let Some(world) = &mut self.world {
                    world.start();
                }
                Ok(())
            }
            MusicCommand::StopWorld => {
                if let Some(world) = &mut self.world {
                    world.stop(&mut self.output, self.settings.fade);
                }
                Ok(())
            }
        }
    }

    fn start_menu(&mut self) -> Result<(), AudioError> {
        let settings = SoundSettings {
            looped: true,
            volume: self.settings.attenuation(),
            fade_in: self.settings.fade,
        };
        let sound = self.output.play(&self.menu_path, settings)?;
        self.output.retire(self.menu.replace(sound));
        Ok(())
    }

    fn fade_out_menu(&mut self) {
        let fade = self.settings.fade;
        if let Some(menu) = &mut self.menu {
            self.output.stop(menu, fade);
        }
    }

    fn sync_weather(&mut self, input: Option<&WeatherAudioInput>, time: GameTime) {
        self.weather_output.check();
        let play = self.weather_play(input, time);
        self.weather_output.follow(&play.loops);
        self.weather_output.play_thunder(&play.thunder);
    }

    /// What the weather sounds play now. Weather sound data that cannot be played turns the
    /// weather sounds off for the rest of the game, after one error in the log.
    fn weather_play(&mut self, input: Option<&WeatherAudioInput>, time: GameTime) -> WeatherPlay {
        let Some(weather) = &mut self.weather else {
            return WeatherPlay::default();
        };
        let input = input.filter(|_| self.phase.in_world());
        match weather.update(input, time, self.plan_time) {
            Ok(play) => play,
            Err(error) => {
                report_disabled(&error);
                self.weather = None;
                WeatherPlay::default()
            }
        }
    }

    fn check_music_streams(&mut self) -> Result<(), AudioError> {
        let world = self.world.iter_mut().flat_map(WorldPlayback::sounds_mut);
        self.output.check(self.menu.iter_mut().chain(world))
    }

    fn report_backend_errors(&mut self) {
        let backend = self.manager.backend_mut();
        let errors: Vec<_> = std::iter::from_fn(|| backend.pop_stream_error()).collect();
        let discarded = backend.stream_errors_discarded();
        for line in self.backend_errors.lines(errors, discarded) {
            tracing::error!("{line}");
        }
    }
}

#[cfg(test)]
#[test]
fn start_script_file_reports_started_instance() {
    use crate::audio::test_support::scene_voice::{VoiceAudio, request};

    let fixture = VoiceAudio::new();
    let (mut audio, _) = fixture.system(false);
    let started = audio.start_script_file("lines", &request());

    assert!(started.is_some_and(|start| audio.is_script_sound_live(start.id)));
}

#[cfg(test)]
#[test]
fn started_file_reports_menu_pause() {
    use crate::audio::test_support::scene_voice::{VoiceAudio, request};

    let fixture = VoiceAudio::new();
    let (mut audio, _) = fixture.system(true);
    let started = audio.start_script_file("lines", &request());

    assert!(started.is_some_and(|start| start.pauses_in_menus));
}

#[cfg(test)]
#[test]
fn descriptor_start_preserves_metadata() {
    use std::time::Duration;

    use crate::audio::test_support::scene_voice::{DESCRIPTOR, VoiceAudio};

    let fixture = VoiceAudio::new();
    let (mut audio, _) = fixture.system(true);
    let started = audio.start_script_sound("lines", DESCRIPTOR, None);

    assert!(started.is_some_and(|start| {
        start.pauses_in_menus
            && start.length == SoundLength::Finite(Duration::from_secs(1))
            && audio.is_script_sound_live(start.id)
    }));
}
