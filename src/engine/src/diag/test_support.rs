//! Fixtures for the tests of the diagnostics: a per-thread configuration override that its guard
//! undoes, and a capture of what the diagnostics target logs.

use std::cell::RefCell;
use std::collections::BTreeSet;

use super::{Channel, DIAG_TARGET, DiagnosticsConfig, NativeName};
use crate::audio::test_support::SharedBuffer;

thread_local! {
    static OVERRIDE: RefCell<Option<DiagnosticsConfig>> = const { RefCell::new(None) };
}

/// Restores the configuration that was active before `with_config`.
#[must_use = "the override ends when the guard is dropped"]
pub(crate) struct ConfigGuard {
    previous: Option<DiagnosticsConfig>,
}

impl Drop for ConfigGuard {
    fn drop(&mut self) {
        OVERRIDE.with(|active| *active.borrow_mut() = self.previous.take());
    }
}

/// Makes `config` the configuration of this thread until the guard is dropped.
pub(crate) fn with_config(config: DiagnosticsConfig) -> ConfigGuard {
    let previous = OVERRIDE.with(|active| active.borrow_mut().replace(config));
    ConfigGuard { previous }
}

/// The override of this thread, if any.
pub(super) fn current() -> Option<DiagnosticsConfig> {
    OVERRIDE.with(|active| active.borrow().clone())
}

/// A configuration with exactly the channel on; for a window channel its defaults.
pub(crate) fn only(channel: Channel) -> DiagnosticsConfig {
    let window = Some(super::spec::WindowSettings {
        every: 1,
        cap_seconds: 60.0,
    });
    let mut config = DiagnosticsConfig::default();
    match channel {
        Channel::Natives => config.natives = Some(BTreeSet::new()),
        Channel::Reveal => config.reveal = window,
        Channel::View => config.view = window,
        Channel::Position => config.position = window,
        Channel::PipboyClose => config.pipboy_close = true,
        Channel::Stages => config.stages = true,
        Channel::QuestSound => config.quest_sound = true,
        Channel::Activate => config.activate = true,
        Channel::PhysicsContact => config.physics_contact = true,
    }
    config
}

/// A configuration watching exactly the natives given as `Script.Function`.
pub(crate) fn watching(names: &[&str]) -> DiagnosticsConfig {
    let natives = names
        .iter()
        .map(|name| {
            let (script, function) = name.split_once('.').expect("Script.Function");
            NativeName::new(script, function)
        })
        .collect();
    DiagnosticsConfig {
        natives: Some(natives),
        ..DiagnosticsConfig::default()
    }
}

/// One captured event.
#[derive(Debug, PartialEq)]
pub(crate) struct Logged {
    pub level: String,
    pub message: String,
}

/// Everything the diagnostics target logs while `run` runs, in order.
pub(crate) fn captured(run: impl FnOnce()) -> Vec<Logged> {
    let log = SharedBuffer::default();
    let guard = log.capture(&format!("{DIAG_TARGET}=trace"));
    run();
    drop(guard);
    log.drain()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (level, message) = line.split_once(' ').unwrap_or((line, ""));
            Logged {
                level: level.to_owned(),
                message: message.to_owned(),
            }
        })
        .collect()
}

/// The messages `captured` saw at info level.
pub(crate) fn infos(run: impl FnOnce()) -> Vec<String> {
    captured(run)
        .into_iter()
        .filter(|event| event.level == "INFO")
        .map(|event| event.message)
        .collect()
}
