//! What the HUD's rollover widget shows for the aimed object: its name and, beside the key hint,
//! a verb, with an optional detail line below the verb.

use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RolloverPrompt {
    pub name: Arc<str>,
    /// `None` for a prompt that is only a name, with no key hint.
    pub verb: Option<Verb>,
}

impl RolloverPrompt {
    /// Whether the verb is a warning, which colours the whole prompt and the crosshair.
    pub(super) fn is_warning(&self) -> bool {
        self.verb.as_ref().map(|verb| verb.tone) == Some(VerbTone::Warning)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Verb {
    pub text: Arc<str>,
    /// A second line of the hint's label, such as a lock's level.
    pub detail: Option<Arc<str>>,
    pub tone: VerbTone,
}

impl Verb {
    pub(super) fn normal(text: Arc<str>) -> Self {
        Self {
            text,
            detail: None,
            tone: VerbTone::Normal,
        }
    }

    pub(super) fn warning(text: Arc<str>) -> Self {
        Self {
            text,
            detail: None,
            tone: VerbTone::Warning,
        }
    }

    #[must_use]
    pub(super) fn with_detail(self, detail: Arc<str>) -> Self {
        Self {
            detail: Some(detail),
            ..self
        }
    }
}

/// How the whole prompt is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VerbTone {
    /// The HUD colour.
    Normal,
    /// The colour of an action the game flags as a theft.
    Warning,
}
