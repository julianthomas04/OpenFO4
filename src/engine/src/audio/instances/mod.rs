//! The sounds scripts start: each play is an instance with an id the script can later stop or turn
//! down. An instance sounds at the listener, or, when it is given a position, from that point of
//! the world: its level then follows the distance to the listener (see `distance_gain`), which
//! is re-read every frame, while the position itself stays where it was at the start.
//!
//! A sound that cannot start never stops the game: it is logged as an error once per script and
//! descriptor, and the script gets the failure id.
//!
//! kira's spatial track is not used. Its distance falloff is a dB easing that cannot draw the
//! amplitude curve of the output models, and its spatialization sums the source to mono and
//! weighs the ears by direction, which the original shows no sign of (a stereo source measured
//! the same level on both sides within 0.7 dB at five distances and directions).

mod loops;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use glam::Vec3;
use kira::sound::PlaybackState;
use kira::sound::static_sound::StaticSoundHandle;
use kira::{Decibels, Tween};

use super::decibels::amplitude_to_db;
use super::error::AudioError;
use super::events::{AudioEvent, EventKind};
use super::lazy_resolver::{LazySoundResolver, SoundResolveError};
use super::sfx_output::SfxOutput;
use super::sound_mix::SourcePlacement;
use super::sound_resolve::{InstanceLayer, SoundLength, length_of_layers};
use crate::assets::db::sound_file_loops::SoundFileLoops;
use crate::game_flow::Phase;
use crate::utils::finite_or_zero;
pub use loops::LoopError;

/// What a script gets for a sound that did not start; no instance ever has this id.
pub const NO_INSTANCE: u64 = 0;

/// How long cutting a layer takes: none, it is cut at once. This is how a stop ends a layer that is
/// paused or does not loop (ASSUMED for the latter: vanilla is unmeasured); a running looping layer
/// plays out its tail instead (see `SoundInstances::stop`).
pub const STOP_DURATION: Duration = Duration::ZERO;

/// How many sounds the track of the script sounds plays at once. A sound started beyond it fails
/// like any sound that cannot start; it never takes the place of another.
pub const SCRIPT_SOUND_CAPACITY: usize = 128;

/// The tracing target of everything the script sounds decide.
pub const LOG_TARGET: &str = "openfo4::audio::instances";

#[derive(Debug, Clone, Copy)]
pub struct FileSoundRequest<'a> {
    pub file_key: &'a str,
    pub source: Option<Vec3>,
    pub output_model: &'a str,
    pub category: &'a str,
}

/// The placement of an instance that is not given a position.
const UNPOSITIONED: SourcePlacement = SourcePlacement::AtListener;

/// The last id handed out. It is the process's, not a system's, so an id is never reused even by
/// a second audio system after a world reset.
static LAST_INSTANCE_ID: AtomicU64 = AtomicU64::new(NO_INSTANCE);

fn next_instance_id() -> u64 {
    LAST_INSTANCE_ID.fetch_add(1, Ordering::Relaxed) + 1
}

/// The id as long as a Papyrus int holds it; checked before the sound starts, as a sound whose id
/// the script cannot hold could never be stopped.
fn papyrus_id(id: u64) -> Result<u64, InstanceError> {
    i32::try_from(id)
        .map(|_| id)
        .map_err(|_| InstanceError::IdsExhausted)
}

#[derive(Debug, thiserror::Error)]
pub enum InstanceError {
    #[error("the loop points of sound files are not loaded, so no script sound can play")]
    LoopsNotLoaded,
    #[error("no sound resolver is set")]
    NoResolver,
    #[error("the sound has a position but the listener's is not known yet")]
    NoListener,
    #[error("the sound's position {0} is not a finite point")]
    InvalidSource(Vec3),
    #[error("the instance ids no longer fit a Papyrus int")]
    IdsExhausted,
    #[error("the source {0} of the sound stands nowhere the data knows")]
    UnplacedSource(String),
    #[error("the world is not running (phase {0:?}), so the sound cannot play")]
    NotInWorld(Phase),
    #[error(transparent)]
    Resolve(#[from] SoundResolveError),
    #[error("no layer of the sound applies: its conditions did not hold")]
    NoLayers,
    #[error("files of the sound are missing from the install: {}", .0.join(", "))]
    MissingFiles(Vec<String>),
    #[error(transparent)]
    Loop(#[from] LoopError),
    #[error(transparent)]
    Play(#[from] AudioError),
}

/// Logs a failure once per script and descriptor; both are matched ignoring case, as editor ids
/// are.
#[derive(Default)]
struct FailureLog {
    reported: HashSet<(String, String)>,
}

impl FailureLog {
    fn report(&mut self, script: &str, descriptor: &str, error: &InstanceError) {
        let key = (script.to_ascii_lowercase(), descriptor.to_ascii_lowercase());
        if self.reported.insert(key) {
            tracing::error!(
                target: LOG_TARGET,
                "script {script} cannot play the sound {descriptor}: {error}"
            );
        }
    }
}

struct RunningLayer {
    handle: StaticSoundHandle,
    layer: InstanceLayer,
    /// Started while a menu was open: silent and held at its start until the menu closes.
    held: bool,
}

impl RunningLayer {
    fn is_stopped(&self) -> bool {
        self.handle.state() == PlaybackState::Stopped
    }
}

/// What an instance is now, which decides the gain of each of its layers.
#[derive(Clone, Copy)]
struct Levels {
    /// The script's volume, linear, 0 to 1.
    volume: f32,
    /// Where the sound stands in the world; `None` for a sound at the listener.
    source: Option<Vec3>,
    listener: Option<Vec3>,
}

impl Levels {
    /// The gain of `layer` in dB: its descriptor's, the script's volume and the distance. Never
    /// below kira's silence.
    fn gain_db(&self, layer: &InstanceLayer) -> f32 {
        let mut gain_db = layer.play.mix.gain_db + amplitude_to_db(self.volume);
        if let (Some(curve), Some(source), Some(listener)) =
            (&layer.distance_gain, self.source, self.listener)
        {
            gain_db += amplitude_to_db(curve.amplitude(source.distance(listener)));
        }
        gain_db.max(Decibels::SILENCE.0)
    }
}

struct Instance {
    layers: Vec<RunningLayer>,
    levels: Levels,
    length: SoundLength,
    /// A stop let looping layers play on to the end of their file; they are gone when it is over.
    playing_out: bool,
}

impl Instance {
    fn apply_gain(&mut self) {
        for running in self.layers.iter_mut().filter(|running| !running.held) {
            let gain_db = self.levels.gain_db(&running.layer);
            running
                .handle
                .set_volume(Decibels(gain_db), Tween::default());
        }
    }
}

#[derive(Default)]
pub struct SoundInstances {
    running: HashMap<u64, Instance>,
    loops: Option<SoundFileLoops>,
    failures: FailureLog,
    /// Where the listener was in the latest frame, in game units.
    listener: Option<Vec3>,
    menu_open: bool,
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

    /// Takes in the latest frame: where the listener is, and whether a menu is open. A listener
    /// that moved re-levels the positioned instances (a frame without one keeps the last known);
    /// a menu that opened pauses the layers of the categories that pause, and one that closed
    /// resumes them from where they were. The wanted state is asserted every frame because kira
    /// reads pause and resume from separate single-slot commands, which can swallow each other.
    pub fn update(&mut self, listener: Option<Vec3>, menu_open: bool) {
        if let Some(listener) = listener {
            self.set_listener(listener);
        }
        self.menu_open = menu_open;
        for instance in self.running.values_mut() {
            for running in &mut instance.layers {
                hold_menu_state(running, &instance.levels, menu_open);
            }
        }
    }

    /// Logs that a sound of `script` was refused for `error` before it reached the instances,
    /// once per script and descriptor, and returns `NO_INSTANCE`.
    pub fn refuse(&mut self, script: &str, descriptor: &str, error: &InstanceError) -> u64 {
        self.failures.report(script, descriptor, error);
        NO_INSTANCE
    }

    /// Moves the listener to `listener` (game units) and re-levels the positioned instances.
    pub fn set_listener(&mut self, listener: Vec3) {
        if self.listener == Some(listener) {
            return;
        }
        self.listener = Some(listener);
        for instance in self.running.values_mut() {
            if instance.levels.source.is_some() {
                instance.levels.listener = Some(listener);
                instance.apply_gain();
            }
        }
    }

    /// Starts the sound of the descriptor with the editor id `descriptor` for `script`: every
    /// layer it resolves to, as one instance. With a `source` (game units) it stands in the world
    /// and fades with the distance to the listener, otherwise it sounds at the listener. A sound
    /// that cannot start is logged as an error once per script and descriptor, and returns
    /// `NO_INSTANCE`; a sound of which only some files are missing plays without them and logs
    /// the same error naming them.
    pub fn play(
        &mut self,
        sfx: &mut SfxOutput,
        resolver: Option<&mut LazySoundResolver>,
        script: &str,
        descriptor: &str,
        source: Option<Vec3>,
    ) -> u64 {
        match self.try_play(sfx, resolver, script, descriptor, source) {
            Ok(id) => id,
            Err(error) => {
                self.failures.report(script, descriptor, &error);
                NO_INSTANCE
            }
        }
    }

    pub fn play_file(
        &mut self,
        sfx: &mut SfxOutput,
        resolver: Option<&mut LazySoundResolver>,
        script: &str,
        request: &FileSoundRequest<'_>,
    ) -> u64 {
        match self.try_play_file(sfx, resolver, request) {
            Ok(id) => id,
            Err(error) => {
                self.failures.report(script, request.file_key, &error);
                NO_INSTANCE
            }
        }
    }

    fn try_play_file(
        &mut self,
        sfx: &mut SfxOutput,
        resolver: Option<&mut LazySoundResolver>,
        request: &FileSoundRequest<'_>,
    ) -> Result<u64, InstanceError> {
        if self.loops.is_none() {
            return Err(InstanceError::LoopsNotLoaded);
        }
        let resolver = resolver.ok_or(InstanceError::NoResolver)?;
        let placement = self.placement_of(request.source)?;
        let layer = resolver
            .file_instance_layer(
                request.file_key,
                request.output_model,
                request.category,
                placement,
            )
            .map_err(|error| match error {
                SoundResolveError::MissingFile(file) => InstanceError::MissingFiles(vec![file]),
                other => other.into(),
            })?;
        self.start(sfx, resolver, vec![layer], request.source)
    }

    fn try_play(
        &mut self,
        sfx: &mut SfxOutput,
        resolver: Option<&mut LazySoundResolver>,
        script: &str,
        descriptor: &str,
        source: Option<Vec3>,
    ) -> Result<u64, InstanceError> {
        if self.loops.is_none() {
            return Err(InstanceError::LoopsNotLoaded);
        }
        let resolver = resolver.ok_or(InstanceError::NoResolver)?;
        let placement = self.placement_of(source)?;
        let layers = resolver.instance_layers_of_name(descriptor, placement)?;
        let missing = resolver.missing_files_of_name(descriptor)?;
        if layers.is_empty() {
            return Err(if missing.is_empty() {
                InstanceError::NoLayers
            } else {
                InstanceError::MissingFiles(missing)
            });
        }
        if !missing.is_empty() {
            self.failures
                .report(script, descriptor, &InstanceError::MissingFiles(missing));
        }
        self.start(sfx, resolver, layers, source)
    }

    fn placement_of(&self, source: Option<Vec3>) -> Result<SourcePlacement, InstanceError> {
        if let Some(source) = source.filter(|source| !source.is_finite()) {
            return Err(InstanceError::InvalidSource(source));
        }
        match source {
            Some(_) if self.listener.is_none() => Err(InstanceError::NoListener),
            Some(_) => Ok(SourcePlacement::Positioned),
            None => Ok(UNPOSITIONED),
        }
    }

    fn start(
        &mut self,
        sfx: &mut SfxOutput,
        resolver: &LazySoundResolver,
        layers: Vec<InstanceLayer>,
        source: Option<Vec3>,
    ) -> Result<u64, InstanceError> {
        let loops = self.loops.as_ref().ok_or(InstanceError::LoopsNotLoaded)?;
        let length =
            length_of_layers(&layers, resolver.files()).map_err(SoundResolveError::from)?;
        let levels = Levels {
            volume: 1.0,
            source,
            listener: self.listener,
        };
        let id = papyrus_id(next_instance_id())?;
        let mut started: Vec<RunningLayer> = Vec::with_capacity(layers.len());
        for layer in layers {
            match start_layer(sfx, resolver, loops, &levels, layer, self.menu_open) {
                Ok(running) => started.push(running),
                Err(error) => {
                    cut(&mut started);
                    return Err(error);
                }
            }
        }
        self.running.insert(
            id,
            Instance {
                layers: started,
                levels,
                length,
                playing_out: false,
            },
        );
        Ok(id)
    }

    /// How long the instance `id` plays; none for an id that is 0, unknown or finished.
    pub fn length_of(&self, id: u64) -> Option<SoundLength> {
        self.running.get(&id).map(|instance| instance.length)
    }

    pub fn pauses_in_menus(&self, id: u64) -> Option<bool> {
        self.running.get(&id).map(|instance| {
            instance
                .layers
                .iter()
                .any(|running| running.layer.menu_pause.is_some())
        })
    }

    /// Cuts every instance at once and forgets them: the world they sounded in is gone.
    pub fn stop_all(&mut self, sfx: &SfxOutput) {
        for (_, mut instance) in self.running.drain() {
            end(sfx, &mut instance);
        }
    }

    /// Stops the instance `id`. A looping layer that plays leaves its loop and plays on to the end
    /// of its file, tail included, and the instance is forgotten when kira reports it stopped; every
    /// other layer, one that a menu holds paused (measured: no tail is heard when the menu closes)
    /// or that does not loop, is cut at once. MEASURED twice on the vault klaxon (stopped 0.5 s
    /// before its loop end: full level to the loop end, then the tail): the tail is favoured, not
    /// conclusively separated from a cut at the loop end. The cut of a non-looping layer is
    /// ASSUMED. A stop of an instance
    /// that already plays out is ignored, as is an id that is 0, unknown or finished.
    pub fn stop(&mut self, sfx: &SfxOutput, id: u64) {
        let Some(instance) = self.running.get_mut(&id) else {
            tracing::debug!(target: LOG_TARGET, "stop of the instance {id} ignored: it is not playing");
            return;
        };
        if instance.playing_out {
            tracing::debug!(target: LOG_TARGET, "stop of the instance {id} ignored: it already plays out");
            return;
        }
        if play_out_loops(sfx, instance) {
            instance.playing_out = true;
        } else {
            self.running.remove(&id);
        }
    }

    /// Sets the volume of the instance `id` to `volume` times the gain its descriptor gives it.
    /// `volume` is linear amplitude, clamped to 0 (silent) through 1 (the descriptor's own gain);
    /// a NaN or infinite value counts as 0. An id that is 0, unknown or finished is ignored.
    pub fn set_volume(&mut self, sfx: &SfxOutput, id: u64, volume: f32) {
        let Some(instance) = self.running.get_mut(&id) else {
            tracing::debug!(target: LOG_TARGET, "volume of the instance {id} ignored: it is not playing");
            return;
        };
        instance.levels.volume = finite_or_zero(volume).clamp(0.0, 1.0);
        instance.apply_gain();
        for running in &instance.layers {
            let gain_db = instance.levels.gain_db(&running.layer);
            sfx.record_with(|| {
                AudioEvent::of_layer(EventKind::Volume, &running.layer.play).with_gain(gain_db)
            });
        }
    }

    /// Forgets the instances whose every layer kira reports stopped; call once per frame.
    pub fn remove_finished(&mut self) {
        self.running
            .retain(|_, instance| !instance.layers.iter().all(RunningLayer::is_stopped));
    }
}

fn start_layer(
    sfx: &mut SfxOutput,
    resolver: &LazySoundResolver,
    loops: &SoundFileLoops,
    levels: &Levels,
    layer: InstanceLayer,
    menu_open: bool,
) -> Result<RunningLayer, InstanceError> {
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
    let mut play = layer.play.clone();
    let held = menu_open && layer.menu_pause.is_some();
    play.mix.gain_db = if held {
        Decibels::SILENCE.0
    } else {
        levels.gain_db(&layer)
    };
    let handle = sfx.start_layer(&play, region)?;
    let mut running = RunningLayer {
        handle,
        layer,
        held,
    };
    if held {
        running.handle.pause(Tween {
            duration: Duration::ZERO,
            ..Tween::default()
        });
    }
    Ok(running)
}

/// Brings the layer to what the menu asks of it, if its category is one a menu pauses; it only
/// sends a command when the layer is not already there, so a command another one swallowed is
/// sent again the next frame. A layer held since its start pauses and resumes without a fade and
/// gets its level back when it begins.
fn hold_menu_state(running: &mut RunningLayer, levels: &Levels, menu_open: bool) {
    let Some(pause) = running.layer.menu_pause else {
        return;
    };
    let state = running.handle.state();
    let tween = Tween {
        duration: if running.held {
            Duration::ZERO
        } else {
            pause.duration()
        },
        ..Tween::default()
    };
    if menu_open {
        if state == PlaybackState::Playing {
            running.handle.pause(tween);
        }
    } else if matches!(state, PlaybackState::Pausing | PlaybackState::Paused) {
        if running.held {
            running.held = false;
            let gain_db = levels.gain_db(&running.layer);
            running.handle.set_volume(Decibels(gain_db), tween);
        }
        running.handle.resume(tween);
    }
}

/// Cuts the layers of the instance and records a stop for each that had not ended by itself.
fn end(sfx: &SfxOutput, instance: &mut Instance) {
    record_stops(sfx, instance.layers.iter());
    cut(&mut instance.layers);
}

fn record_stops<'a>(sfx: &SfxOutput, layers: impl Iterator<Item = &'a RunningLayer>) {
    for running in layers.filter(|running| !running.is_stopped()) {
        sfx.record_with(|| AudioEvent::of_layer(EventKind::Stop, &running.layer.play));
    }
}

/// Lets the looping layers that play leave their loop and cut the others. Returns whether any
/// layer plays on.
fn play_out_loops(sfx: &SfxOutput, instance: &mut Instance) -> bool {
    record_stops(sfx, instance.layers.iter());
    let mut any_plays_on = false;
    for running in &mut instance.layers {
        if running.layer.looping
            && !running.held
            && running.handle.state() == PlaybackState::Playing
        {
            running.handle.set_loop_region(None);
            any_plays_on = true;
        } else {
            cut(std::slice::from_mut(running));
        }
    }
    any_plays_on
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
