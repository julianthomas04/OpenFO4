//! The one read the quest system makes through the script side: script variables for conditions.

use super::keys::{QuestKey, RefKey};

/// Read-only access to script variables for condition functions 629 (`GetVMQuestVariable`) and
/// 660 (`GetVMScriptVariable`). Runs no script code and changes nothing. Int, Float and Bool
/// variables answer as f32 (Bool as 0.0 or 1.0); any other type, a missing variable or a script
/// that has no instance answers `None`.
pub trait ScriptVariables {
    /// `GetVMQuestVariable` (629): `variable` as the data names it (`::Foo_var` or a bare name), on
    /// any script attached to `quest`; the data names no script.
    fn quest_variable(&self, quest: &QuestKey, variable: &str) -> Option<f32>;
    /// `GetVMScriptVariable` (660): `variable` of the script named `script` attached to `reference`.
    fn reference_variable(&self, reference: &RefKey, script: &str, variable: &str) -> Option<f32>;
}

/// Answers `None` to everything: debug switches, commands, engine hooks, tests.
pub struct NoScriptVariables;

impl ScriptVariables for NoScriptVariables {
    fn quest_variable(&self, _quest: &QuestKey, _variable: &str) -> Option<f32> {
        None
    }

    fn reference_variable(
        &self,
        _reference: &RefKey,
        _script: &str,
        _variable: &str,
    ) -> Option<f32> {
        None
    }
}

/// What the caller lends to an operation that may evaluate conditions. A struct, so a later
/// addition is a field and not a new parameter on every function.
pub struct ScriptContext<'a> {
    pub variables: &'a dyn ScriptVariables,
}

impl ScriptContext<'static> {
    /// The context of a caller with no script machine.
    pub fn without_scripts() -> Self {
        Self {
            variables: &NoScriptVariables,
        }
    }
}
