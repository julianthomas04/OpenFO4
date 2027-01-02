//! The lines of the event channels and the choices that feed them.

use std::fmt::{Debug, Display};

use super::{Channel, emit_event};

/// What closed the Pip-Boy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseSource {
    /// The Pip-Boy key was released with the menu open.
    TabRelease,
    /// A shell input the key table made of a key.
    KeyTable,
}

/// What became of a fresh E press.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ActivateOutcome {
    Preview,
    InputOff,
    ContainerScreen,
    ScriptDisabled,
    NotLive,
    Synthetic,
    Carrying,
    Aimed(String),
    Nothing,
}

pub(crate) fn pipboy_close_line(source: CloseSource) -> String {
    let source = match source {
        CloseSource::TabRelease => "tab-release",
        CloseSource::KeyTable => "key-table",
    };
    format!("pipboy-close: source={source}")
}

pub(crate) fn stage_line(quest: impl Display, stage: u16, source: impl Debug) -> String {
    format!("stage: quest={quest} stage={stage} source={source:?}")
}

pub(crate) fn quest_sound_line(event: impl Debug) -> String {
    format!("quest-sound: event={event:?}")
}

pub(crate) fn activate_line(outcome: &ActivateOutcome, aimed_ref: Option<&str>) -> String {
    let outcome = match outcome {
        ActivateOutcome::Preview => "preview".to_owned(),
        ActivateOutcome::InputOff => "input-off".to_owned(),
        ActivateOutcome::ContainerScreen => "container-screen".to_owned(),
        ActivateOutcome::ScriptDisabled => "script-disabled".to_owned(),
        ActivateOutcome::NotLive => "not-live".to_owned(),
        ActivateOutcome::Synthetic => "synthetic".to_owned(),
        ActivateOutcome::Carrying => "carrying".to_owned(),
        ActivateOutcome::Aimed(kind) => format!("aimed:{kind}"),
        ActivateOutcome::Nothing => "nothing".to_owned(),
    };
    format!(
        "activate: press outcome={outcome} ref={}",
        aimed_ref.unwrap_or("none")
    )
}

/// The flags of a key event that decide whether it is a fresh press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeyPress {
    pub pressed: bool,
    pub repeat: bool,
}

/// Whether the carry controls were live when a press arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ControlsLive(pub bool);

/// Whether the platform made a key event up across a focus change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Synthetic(pub bool);

/// The line of a key event, or `None` unless it is a fresh press of the activate key.
pub(crate) fn activate_trace_line(
    is_activate_key: bool,
    press: KeyPress,
    outcome: &ActivateOutcome,
    aimed_ref: Option<&str>,
) -> Option<String> {
    (is_activate_key && press.pressed && !press.repeat).then(|| activate_line(outcome, aimed_ref))
}

/// The outcome of a press the carry controls refused: the controls were not live, or the event
/// was made up across a focus change. `None` when the controls were live and the event real: only
/// a repeat is refused then, and a repeat is not a fresh press.
pub(crate) fn dropped_outcome(
    controls: ControlsLive,
    synthetic: Synthetic,
) -> Option<ActivateOutcome> {
    if !controls.0 {
        Some(ActivateOutcome::NotLive)
    } else if synthetic.0 {
        Some(ActivateOutcome::Synthetic)
    } else {
        None
    }
}

/// The outcome of a press the carry controls took: a carried body is dropped whatever is aimed
/// at, otherwise the kind aimed at or nothing.
pub(crate) fn aimed_outcome(carrying: bool, aim_kind: Option<&str>) -> ActivateOutcome {
    match (carrying, aim_kind) {
        (true, _) => ActivateOutcome::Carrying,
        (false, Some(kind)) => ActivateOutcome::Aimed(kind.to_owned()),
        (false, None) => ActivateOutcome::Nothing,
    }
}

/// Writes the line of a key event on the `activate` channel when it is a fresh press. The aimed
/// ref is looked up only when a line is written.
pub(crate) fn trace_activate(
    is_activate_key: bool,
    press: KeyPress,
    outcome: &ActivateOutcome,
    aimed_ref: impl FnOnce() -> Option<String>,
) {
    let fresh_press = activate_trace_line(is_activate_key, press, outcome, None);
    if fresh_press.is_none() || !super::enabled(Channel::Activate) {
        return;
    }
    let aimed_ref = aimed_ref();
    emit_event(
        Channel::Activate,
        &activate_line(outcome, aimed_ref.as_deref()),
    );
}
