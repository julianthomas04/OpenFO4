//! Engine diagnostics that are off unless `OPENFO4_DIAG` asks for them: one line per watched
//! event or frame on the `openfo4::diag` target at info level, so they land in the session log.
//!
//! The value is a comma-separated list of `channel[=value][:param=value]...` items, ASCII case
//! insensitive. Later items override earlier ones for the same channel.
//!
//! | channel | what it logs |
//! |---|---|
//! | `natives[=Script.Function+...]` | every call of a watched native with its arguments (bare: the default set; with a list: that list instead of it) |
//! | `natives+=Script.Function+...` | the same, with the list added to the default set; not to be combined with `natives=` |
//! | `reveal` | per frame from the reveal fade through the seat animation |
//! | `view` | per frame, rendered and controller look angles across a furniture use |
//! | `position` | per frame feet, eye and camera positions after a location change |
//! | `pipboy-close` | what closed the Pip-Boy |
//! | `stages` | each committed quest stage |
//! | `quest-sound` | each released quest HUD sound |
//! | `activate` | each fresh E press and what became of it |
//! | `physics-contact` | fixed-tick player, hinge and contact observations |
//! | `all` | every channel with its defaults |
//!
//! Window channels (`reveal`, `view`, `position`) take `every=N` (log every Nth frame) and
//! `for=SECONDS` (the longest a window stays open).

pub(crate) mod events;
pub(crate) mod frame;
pub(crate) mod physics_contact;
pub(crate) mod spec;
#[cfg(test)]
pub(crate) mod test_support;
pub(crate) mod window;

#[cfg(test)]
mod tests;

use std::ffi::OsStr;
use std::sync::OnceLock;

pub(crate) use spec::{DiagnosticsConfig, NativeName, SpecError};

/// The log target of every line the diagnostics write.
pub const DIAG_TARGET: &str = "openfo4::diag";

/// The environment variable that switches the diagnostics on.
pub const ENV_VAR: &str = "OPENFO4_DIAG";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Channel {
    Natives,
    Reveal,
    View,
    Position,
    PipboyClose,
    Stages,
    QuestSound,
    Activate,
    PhysicsContact,
}

/// The configuration of this process, read from the environment on first use.
pub(crate) fn config() -> DiagnosticsConfig {
    #[cfg(test)]
    if let Some(config) = test_support::current() {
        return config;
    }
    process_config().clone()
}

/// Reads a raw environment value: unset or empty is off, a value that does not parse is off with
/// a warning that names it.
pub(crate) fn load(raw: Option<&OsStr>) -> DiagnosticsConfig {
    let Some(raw) = raw else {
        return DiagnosticsConfig::default();
    };
    let Some(text) = raw.to_str() else {
        tracing::warn!(target: DIAG_TARGET, "{ENV_VAR} is not unicode; the diagnostics stay off");
        return DiagnosticsConfig::default();
    };
    text.parse().unwrap_or_else(|error: SpecError| {
        tracing::warn!(target: DIAG_TARGET, "{ENV_VAR}={text:?}: {error}; the diagnostics stay off");
        DiagnosticsConfig::default()
    })
}

/// Logs the banner of a configuration with something on.
pub(crate) fn announce(config: &DiagnosticsConfig) {
    if !config.is_empty() {
        tracing::info!(target: DIAG_TARGET, "{}", banner(config));
    }
}

/// The banner line of a configuration: empty when nothing is on.
pub(crate) fn banner(config: &DiagnosticsConfig) -> String {
    if config.is_empty() {
        String::new()
    } else {
        format!("diag: on: {config}")
    }
}

pub(crate) fn enabled(channel: Channel) -> bool {
    #[cfg(test)]
    if let Some(config) = test_support::current() {
        return config.enabled(channel);
    }
    process_config().enabled(channel)
}

/// Writes `line` on the diagnostics target when `channel` is on.
pub(crate) fn emit_event(channel: Channel, line: &str) {
    if enabled(channel) {
        tracing::info!(target: DIAG_TARGET, "{line}");
    }
}

fn process_config() -> &'static DiagnosticsConfig {
    static CONFIG: OnceLock<DiagnosticsConfig> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let config = load(std::env::var_os(ENV_VAR).as_deref());
        announce(&config);
        config
    })
}
