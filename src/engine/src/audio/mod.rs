//! Game audio: the menu and world music, the player footsteps and animation sounds and the weather sounds; see
//! `docs/engine/audio-and-video.md`.

pub mod animation_sounds;
mod backend;
mod backend_errors;
pub mod clock;
mod decibels;
mod decoded_files;
mod diagnostics;
mod distance_gain;
mod error;
pub mod event_log;
pub mod events;
mod file_probe;
pub mod footsteps;
mod hud_sounds;
mod instances;
pub mod item_sounds;
mod lazy_resolver;
mod loop_plan;
mod menu_pause;
mod music;
mod music_output;
pub mod music_stack;
mod one_shots;
pub mod place;
mod plan_run;
pub mod scheduler;
mod settings;
mod sfx_output;
pub mod sound_mix;
pub mod sound_resolve;
mod system;
pub mod wav_tap;
pub mod weather;
mod weather_output;
pub mod world_music;
pub mod world_music_loader;
mod world_playback;

#[cfg(test)]
mod event_tests;
#[cfg(test)]
pub(crate) mod hud_rig;
#[cfg(test)]
mod hud_tests;
#[cfg(test)]
mod open_tests;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod world_tests;

pub use animation_sounds::AnimationSounds;
pub use backend::AudioBackend;
pub use diagnostics::AudioDiagnostics;
pub use error::AudioError;
pub use footsteps::{FootstepError, Footsteps};
pub use hud_sounds::HudSoundEvent;
pub use instances::{FileSoundRequest, NO_INSTANCE};
pub use item_sounds::{ItemSoundError, ItemSoundKind, ItemSounds};
pub use lazy_resolver::{FileTiming, LazySoundResolver, SoundResolveError};
pub use music::{MusicCommand, MusicDirector};
pub use one_shots::{LabelledRoot, OneShotSoundError, OneShotSounds};
pub use settings::MenuMusicSettings;
pub use system::{AudioFrame, AudioSystem, ScriptSoundStart};
pub use weather::{WeatherAudio, WeatherAudioError, WeatherAudioInput};
pub use world_playback::{PLACE_POLLS_PER_SECOND, PlacePoll};

#[cfg(test)]
#[test]
fn exported_file_request_starts() {
    let fixture = test_support::scene_voice::VoiceAudio::new();
    let (mut audio, _) = fixture.system(false);
    let request: FileSoundRequest<'_> = test_support::scene_voice::request();

    assert!(audio.start_script_file("lines", &request).is_some());
}

#[cfg(test)]
#[test]
fn exported_file_timing_reports_duration() {
    use std::time::Duration;

    use self::test_support::scene_voice::{CATEGORY, FILE, MODEL, VoiceAudio};

    let fixture = VoiceAudio::new();
    let timing: FileTiming = fixture
        .resolver(false)
        .timing_of_file(FILE, MODEL, CATEGORY)
        .unwrap();

    assert_eq!(
        timing.length,
        sound_resolve::SoundLength::Finite(Duration::from_secs(1))
    );
}
