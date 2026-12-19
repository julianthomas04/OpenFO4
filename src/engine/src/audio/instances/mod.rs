//! The sounds scripts start: each play is an instance with an id the script can later stop or turn
//! down. Instances are not positioned yet, they sound at the listener like animation sounds.
//!
//! A sound that cannot start never stops the game: it is logged as an error once per script and
//! descriptor, and the script gets the failure id.

mod loops;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use kira::sound::PlaybackState;
use kira::sound::static_sound::StaticSoundHandle;
use kira::{Decibels, Tween};

use super::decibels::amplitude_to_db;
use super::error::AudioError;
use super::events::{AudioEvent, EventKind};
use super::lazy_resolver::{LazySoundResolver, SoundResolveError};
use super::sfx_output::SfxOutput;
use super::sound_mix::SourcePlacement;
use super::sound_resolve::InstanceLayer;
use crate::assets::db::sound_file_loops::SoundFileLoops;
use crate::utils::finite_or_zero;
pub use loops::LoopError;

/// What a script gets for a sound that did not start; no instance ever has this id.
pub const NO_INSTANCE: u64 = 0;

/// How long stopping an instance takes: none, the sound is cut at once. ASSUMED until the sound
/// panel capture shows what the game does; this is the one place to change it.
pub const STOP_DURATION: Duration = Duration::ZERO;

/// The tracing target of everything the script sounds decide.
pub const LOG_TARGET: &str = "openfo4::audio::instances";

/// Instances sound at the listener until positioned sources exist.
const PLACEMENT: SourcePlacement = SourcePlacement::AtListener;

/// The last id handed out. It is the process's, not a system's, so an id is never reused even by
/// a second audio system after a world reset.
static LAST_INSTANCE_ID: AtomicU64 = AtomicU64::new(NO_INSTANCE);

fn next_instance_id() -> u64 {
    LAST_INSTANCE_ID.fetch_add(1, Ordering::Relaxed) + 1
}

#[derive(Debug, thiserror::Error)]
pub enum InstanceError {
    #[error("the loop points of sound files are not loaded, so no script sound can play")]
    LoopsNotLoaded,
    #[error("no sound resolver is set")]
    NoResolver,
    #[error(transparent)]
    Resolve(#[from] SoundResolveError),
    #[error("no file of the sound is in the install")]
    NoFile,
    #[error(transparent)]
    Loop(#[from] LoopError),
    #[error(transparent)]
    Play(#[from] AudioError),
}

struct RunningLayer {
    handle: StaticSoundHandle,
    layer: InstanceLayer,
}

impl RunningLayer {
    fn is_stopped(&self) -> bool {
        self.handle.state() == PlaybackState::Stopped
    }
}

#[derive(Default)]
pub struct SoundInstances {
    running: HashMap<u64, Vec<RunningLayer>>,
    loops: Option<SoundFileLoops>,
    /// The (script, descriptor) pairs whose failure was logged.
    reported: HashSet<(String, String)>,
}

impl SoundInstances {
    /// Lets script sounds loop where the installer found their loop points.
    pub fn set_loops(&mut self, loops: SoundFileLoops) {
        self.loops = Some(loops);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.running.len()
    }

    /// Starts the sound of the descriptor with the editor id `descriptor` for `script`: every
    /// layer it resolves to, as one instance. A sound that cannot start is logged as an error
    /// once per script and descriptor, and returns `NO_INSTANCE`.
    pub fn play(
        &mut self,
        sfx: &mut SfxOutput,
        resolver: Option<&mut LazySoundResolver>,
        script: &str,
        descriptor: &str,
    ) -> u64 {
        match self.try_play(sfx, resolver, descriptor) {
            Ok(id) => id,
            Err(error) => {
                self.report_failure(script, descriptor, &error);
                NO_INSTANCE
            }
        }
    }

    fn try_play(
        &mut self,
        sfx: &mut SfxOutput,
        resolver: Option<&mut LazySoundResolver>,
        descriptor: &str,
    ) -> Result<u64, InstanceError> {
        let loops = self.loops.as_ref().ok_or(InstanceError::LoopsNotLoaded)?;
        let resolver = resolver.ok_or(InstanceError::NoResolver)?;
        let layers = resolver.instance_layers_of_name(descriptor, PLACEMENT)?;
        if layers.is_empty() {
            return Err(InstanceError::NoFile);
        }
        let mut started: Vec<RunningLayer> = Vec::with_capacity(layers.len());
        for layer in layers {
            match start_layer(sfx, resolver, loops, &layer) {
                Ok(handle) => started.push(RunningLayer { handle, layer }),
                Err(error) => {
                    cut(&mut started);
                    return Err(error);
                }
            }
        }
        let id = next_instance_id();
        self.running.insert(id, started);
        Ok(id)
    }

    fn report_failure(&mut self, script: &str, descriptor: &str, error: &InstanceError) {
        if self
            .reported
            .insert((script.to_owned(), descriptor.to_owned()))
        {
            tracing::error!(
                target: LOG_TARGET,
                "script {script} cannot play the sound {descriptor}: {error}"
            );
        }
    }

    /// Cuts the instance `id` at once and forgets it. An id that is 0, unknown or finished is
    /// ignored.
    pub fn stop(&mut self, sfx: &SfxOutput, id: u64) {
        let Some(mut layers) = self.running.remove(&id) else {
            tracing::debug!(target: LOG_TARGET, "stop of the instance {id} ignored: it is not playing");
            return;
        };
        cut(&mut layers);
        for running in &layers {
            sfx.record_with(|| AudioEvent::of_layer(EventKind::Stop, &running.layer.play));
        }
    }

    /// Sets the volume of the instance `id` to `volume` times the gain its descriptor gives it.
    /// `volume` is linear amplitude, clamped to 0 (silent) through 1 (the descriptor's own gain);
    /// a NaN or infinite value counts as 0. An id that is 0, unknown or finished is ignored.
    pub fn set_volume(&mut self, sfx: &SfxOutput, id: u64, volume: f32) {
        let Some(layers) = self.running.get_mut(&id) else {
            tracing::debug!(target: LOG_TARGET, "volume of the instance {id} ignored: it is not playing");
            return;
        };
        let scale_db = amplitude_to_db(finite_or_zero(volume).clamp(0.0, 1.0));
        for running in layers.iter_mut() {
            let gain_db = (running.layer.play.mix.gain_db + scale_db).max(Decibels::SILENCE.0);
            running
                .handle
                .set_volume(Decibels(gain_db), Tween::default());
            sfx.record_with(|| {
                AudioEvent::of_layer(EventKind::Volume, &running.layer.play).with_gain(gain_db)
            });
        }
    }

    /// Forgets the instances whose every layer kira reports stopped; call once per frame.
    pub fn remove_finished(&mut self) {
        self.running
            .retain(|_, layers| !layers.iter().all(RunningLayer::is_stopped));
    }
}

fn start_layer(
    sfx: &mut SfxOutput,
    resolver: &LazySoundResolver,
    loops: &SoundFileLoops,
    layer: &InstanceLayer,
) -> Result<StaticSoundHandle, InstanceError> {
    let region = if layer.looping {
        let file_key = &layer.play.file_key;
        Some(loops::loop_region(
            file_key,
            resolver.files().info(file_key),
            loops,
        )?)
    } else {
        None
    };
    Ok(sfx.start_layer(&layer.play, region)?)
}

fn cut(layers: &mut [RunningLayer]) {
    let tween = Tween {
        duration: STOP_DURATION,
        ..Tween::default()
    };
    for running in layers {
        running.handle.stop(tween);
    }
}
