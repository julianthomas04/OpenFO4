//! The `OPENFO4_DIAG` grammar: which channels are on and with what settings.

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use super::Channel;

/// A native function as `Script.Function`, compared ASCII-case-insensitively like Papyrus names.
/// Plain strings, so a configuration can sit in a process-wide static.
#[derive(Clone, Debug)]
pub(crate) struct NativeName {
    script: String,
    function: String,
}

impl NativeName {
    pub(crate) fn new(script: &str, function: &str) -> Self {
        Self {
            script: script.to_owned(),
            function: function.to_owned(),
        }
    }

    /// Whether this names the function `function` declared by `script`.
    pub(crate) fn is(&self, script: &str, function: &str) -> bool {
        self.script.eq_ignore_ascii_case(script) && self.function.eq_ignore_ascii_case(function)
    }

    fn folded(&self) -> (String, String) {
        (
            self.script.to_ascii_lowercase(),
            self.function.to_ascii_lowercase(),
        )
    }
}

impl PartialEq for NativeName {
    fn eq(&self, other: &Self) -> bool {
        self.is(&other.script, &other.function)
    }
}

impl Eq for NativeName {}

impl PartialOrd for NativeName {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for NativeName {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.folded().cmp(&other.folded())
    }
}

impl fmt::Display for NativeName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.script, self.function)
    }
}
/// How long a window channel stays open and how densely it logs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WindowSettings {
    /// Log every Nth frame of the window.
    pub every: u32,
    /// The longest the window stays open, in seconds.
    pub cap_seconds: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct DiagnosticsConfig {
    pub natives: Option<BTreeSet<NativeName>>,
    pub reveal: Option<WindowSettings>,
    pub view: Option<WindowSettings>,
    pub position: Option<WindowSettings>,
    pub pipboy_close: bool,
    pub stages: bool,
    pub quest_sound: bool,
    pub activate: bool,
    pub physics_contact: bool,
}

impl DiagnosticsConfig {
    pub(crate) fn enabled(&self, channel: Channel) -> bool {
        match channel {
            Channel::Natives => self.natives.is_some(),
            Channel::Reveal => self.reveal.is_some(),
            Channel::View => self.view.is_some(),
            Channel::Position => self.position.is_some(),
            Channel::PipboyClose => self.pipboy_close,
            Channel::Stages => self.stages,
            Channel::QuestSound => self.quest_sound,
            Channel::Activate => self.activate,
            Channel::PhysicsContact => self.physics_contact,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

const DEFAULT_NATIVES: [(&str, &str); 9] = [
    ("ObjectReference", "AddItem"),
    ("ObjectReference", "RemoveItem"),
    ("ObjectReference", "RemoveAllItems"),
    ("Actor", "EquipItem"),
    ("Actor", "UnequipItem"),
    ("ImageSpaceModifier", "Apply"),
    ("Actor", "PlayIdle"),
    ("MusicType", "Add"),
    ("MusicType", "Remove"),
];

const REVEAL_DEFAULTS: WindowSettings = WindowSettings {
    every: 1,
    cap_seconds: 60.0,
};
const VIEW_DEFAULTS: WindowSettings = WindowSettings {
    every: 1,
    cap_seconds: 180.0,
};
const POSITION_DEFAULTS: WindowSettings = WindowSettings {
    every: 1,
    cap_seconds: 300.0,
};

/// The nine natives `natives` watches when it names none.
pub(crate) fn default_native_set() -> BTreeSet<NativeName> {
    DEFAULT_NATIVES
        .iter()
        .map(|(script, function)| NativeName::new(script, function))
        .collect()
}

/// Every part of an invalid value is named by its text, so the warning says what to fix.
#[derive(Debug, PartialEq, thiserror::Error)]
pub(crate) enum SpecError {
    #[error("empty item in \"{0}\"")]
    EmptyItem(String),
    #[error("unknown channel \"{0}\"")]
    UnknownChannel(String),
    #[error("\"{0}\" takes no value")]
    ValueNotAllowed(String),
    #[error("\"{0}\" is not Script.Function")]
    BadNativeName(String),
    #[error("\"{0}\" needs a list: natives+=Script.Function+Script.Function")]
    AddNeedsList(String),
    #[error(
        "natives= replaces the set and natives+= adds to it; they cannot be given together in \"{0}\""
    )]
    ConflictingNatives(String),
    #[error("\"{0}\" is a parameter this channel does not take")]
    ParamNotAllowed(String),
    #[error("unknown parameter \"{0}\"")]
    UnknownParam(String),
    #[error("\"{0}\" is not a valid setting")]
    BadParam(String),
}

/// Which forms of the `natives` item a value used: they cannot be mixed.
#[derive(Default)]
struct NativeForms {
    replaces: bool,
    adds: bool,
}

impl DiagnosticsConfig {
    fn everything() -> Self {
        Self {
            natives: Some(default_native_set()),
            reveal: Some(REVEAL_DEFAULTS),
            view: Some(VIEW_DEFAULTS),
            position: Some(POSITION_DEFAULTS),
            pipboy_close: true,
            stages: true,
            quest_sound: true,
            activate: true,
            physics_contact: true,
        }
    }

    fn apply(&mut self, item: &str, forms: &mut NativeForms) -> Result<(), SpecError> {
        let mut parts = item.split(':');
        let head = parts.next().unwrap_or_default();
        let params: Vec<&str> = parts.collect();
        let (name, value) = match head.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (head, None),
        };
        let name = name.trim();
        let (channel, adds) = match name.strip_suffix('+') {
            Some(base) => (base.trim_end().to_ascii_lowercase(), true),
            None => (name.to_ascii_lowercase(), false),
        };
        if adds && channel != "natives" {
            return Err(SpecError::UnknownChannel(name.to_owned()));
        }
        match channel.as_str() {
            "natives" => {
                reject_params(&params)?;
                self.natives = Some(match (value, adds) {
                    (None, false) => default_native_set(),
                    (None, true) => return Err(SpecError::AddNeedsList(item.to_owned())),
                    (Some(names), false) => {
                        forms.replaces = true;
                        parse_natives(names)?
                    }
                    (Some(names), true) => {
                        forms.adds = true;
                        let mut set = self.natives.take().unwrap_or_else(default_native_set);
                        set.extend(parse_natives(names)?);
                        set
                    }
                });
            }
            "reveal" => self.reveal = Some(window_settings(item, value, REVEAL_DEFAULTS, &params)?),
            "view" => self.view = Some(window_settings(item, value, VIEW_DEFAULTS, &params)?),
            "position" => {
                self.position = Some(window_settings(item, value, POSITION_DEFAULTS, &params)?);
            }
            "pipboy-close" => self.pipboy_close = plain_channel(item, value, &params)?,
            "stages" => self.stages = plain_channel(item, value, &params)?,
            "quest-sound" => self.quest_sound = plain_channel(item, value, &params)?,
            "activate" => self.activate = plain_channel(item, value, &params)?,
            "physics-contact" => self.physics_contact = plain_channel(item, value, &params)?,
            "all" => {
                plain_channel(item, value, &params)?;
                *self = Self::everything();
            }
            _ => return Err(SpecError::UnknownChannel(name.to_owned())),
        }
        Ok(())
    }
}

fn reject_params(params: &[&str]) -> Result<(), SpecError> {
    match params.first() {
        Some(param) => Err(SpecError::ParamNotAllowed((*param).to_owned())),
        None => Ok(()),
    }
}

/// A channel with neither value nor parameters: reports that it is on.
fn plain_channel(item: &str, value: Option<&str>, params: &[&str]) -> Result<bool, SpecError> {
    if value.is_some() {
        return Err(SpecError::ValueNotAllowed(item.to_owned()));
    }
    reject_params(params)?;
    Ok(true)
}

fn parse_natives(names: &str) -> Result<BTreeSet<NativeName>, SpecError> {
    names
        .split('+')
        .map(|name| match name.trim().split_once('.') {
            Some((script, function)) if !script.is_empty() && !function.is_empty() => {
                Ok(NativeName::new(script, function))
            }
            _ => Err(SpecError::BadNativeName(name.trim().to_owned())),
        })
        .collect()
}

fn window_settings(
    item: &str,
    value: Option<&str>,
    defaults: WindowSettings,
    params: &[&str],
) -> Result<WindowSettings, SpecError> {
    if value.is_some() {
        return Err(SpecError::ValueNotAllowed(item.to_owned()));
    }
    let mut settings = defaults;
    for param in params {
        let param = param.trim();
        let bad = || SpecError::BadParam(param.to_owned());
        match param.split_once('=') {
            Some(("every", count)) => {
                settings.every = count
                    .parse()
                    .ok()
                    .filter(|count| *count >= 1)
                    .ok_or_else(bad)?;
            }
            Some(("for", seconds)) => {
                settings.cap_seconds = seconds
                    .parse::<f32>()
                    .ok()
                    .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
                    .ok_or_else(bad)?;
            }
            _ => return Err(SpecError::UnknownParam(param.to_owned())),
        }
    }
    Ok(settings)
}

impl FromStr for DiagnosticsConfig {
    type Err = SpecError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let text = text.trim();
        let mut config = Self::default();
        let mut forms = NativeForms::default();
        if text.is_empty() {
            return Ok(config);
        }
        for item in text.split(',') {
            let item = item.trim();
            if item.is_empty() {
                return Err(SpecError::EmptyItem(text.to_owned()));
            }
            config.apply(item, &mut forms)?;
            if forms.replaces && forms.adds {
                return Err(SpecError::ConflictingNatives(text.to_owned()));
            }
        }
        Ok(config)
    }
}

impl fmt::Display for DiagnosticsConfig {
    /// The grammar's own spelling of the resolved settings, for the banner.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut items: Vec<String> = Vec::new();
        if let Some(natives) = &self.natives {
            let names: Vec<String> = natives.iter().map(ToString::to_string).collect();
            items.push(format!("natives={}", names.join("+")));
        }
        for (name, window) in [
            ("reveal", self.reveal),
            ("view", self.view),
            ("position", self.position),
        ] {
            if let Some(WindowSettings { every, cap_seconds }) = window {
                items.push(format!("{name}:every={every}:for={cap_seconds}"));
            }
        }
        for (name, on) in [
            ("pipboy-close", self.pipboy_close),
            ("stages", self.stages),
            ("quest-sound", self.quest_sound),
            ("activate", self.activate),
            ("physics-contact", self.physics_contact),
        ] {
            if on {
                items.push(name.to_owned());
            }
        }
        f.write_str(&items.join(", "))
    }
}
