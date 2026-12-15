//! The script variables the quest system's conditions read (`GetVMQuestVariable`,
//! `GetVMScriptVariable`), answered from the machine's live instances.

use crate::papyrus::ScriptVm;
use crate::sim::{QuestKey, RefKey, ScriptVariables};

/// Answers from a machine that no run is using: for engine callers of quest operations outside a
/// script run (the new game starting its quests).
pub(crate) struct VmVariables<'a>(pub &'a ScriptVm);

impl ScriptVariables for VmVariables<'_> {
    fn quest_variable(&self, quest: &QuestKey, variable: &str) -> Option<f32> {
        self.0.read_variable(quest.as_str(), None, variable)
    }

    fn reference_variable(&self, reference: &RefKey, script: &str, variable: &str) -> Option<f32> {
        self.0
            .read_variable(reference.as_str(), Some(script), variable)
    }
}

#[cfg(test)]
mod tests {
    use super::VmVariables;
    use crate::papyrus::test_pex::{boolean, float, int, script, string};
    use crate::papyrus::test_vm::{Harness, REF, Scripts};
    use crate::sim::{QuestKey, RefKey, ScriptVariables};

    fn harness() -> Harness {
        let first = script("First")
            .parent("ObjectReference")
            .variable("count", "Int", int(3))
            .variable("ratio", "Float", float(1.5))
            .variable("flag", "Bool", boolean(true))
            .variable("name", "String", string("x"));
        let second = script("Second")
            .parent("ObjectReference")
            .variable("count", "Int", int(9));
        let mut harness = Harness::new(Scripts::with_base_types().add(first).add(second));
        harness.attach(REF, "First");
        harness.attach(REF, "Second");
        harness
    }

    #[test]
    fn a_quest_variable_is_read_from_whichever_script_of_the_quest_declares_it() {
        let harness = harness();
        let variables = VmVariables(&harness.vm);
        let quest = QuestKey::new(REF);

        assert_eq!(variables.quest_variable(&quest, "ratio"), Some(1.5));
        assert_eq!(variables.quest_variable(&quest, "flag"), Some(1.0));
        assert_eq!(variables.quest_variable(&quest, "name"), None);
        assert_eq!(
            variables.quest_variable(&QuestKey::new("other"), "ratio"),
            None
        );
    }

    #[test]
    fn a_reference_variable_is_read_from_the_named_script() {
        let harness = harness();
        let variables = VmVariables(&harness.vm);
        let reference = RefKey::new(REF);

        assert_eq!(
            variables.reference_variable(&reference, "Second", "count"),
            Some(9.0)
        );
        assert_eq!(
            variables.reference_variable(&reference, "First", "count"),
            Some(3.0)
        );
        assert_eq!(
            variables.reference_variable(&reference, "Third", "count"),
            None
        );
    }
}
