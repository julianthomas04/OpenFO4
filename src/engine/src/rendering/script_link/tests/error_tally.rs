//! The errors a run of scripts raised, compared with the native refusals a test accepts.

use std::collections::{BTreeMap, BTreeSet};

use crate::papyrus::ScriptVm;

const NATIVE_FAILED_KIND: &str = "A native function failed";

/// What a machine has counted: every error by kind and every native failure by its message, form
/// keys masked.
#[derive(Debug, Default)]
pub(super) struct ErrorTally {
    by_kind: BTreeMap<String, u64>,
    native_failures: BTreeMap<String, u64>,
}

impl ErrorTally {
    pub(super) fn of(vm: &ScriptVm) -> Self {
        let diagnostics = &vm.machine().diagnostics;
        let by_kind = diagnostics
            .errors_by_kind()
            .into_iter()
            .map(|(kind, count)| (kind.to_owned(), count))
            .collect();
        let mut native_failures = BTreeMap::new();
        for (message, count) in &diagnostics.native_failures {
            *native_failures.entry(mask_forms(message)).or_insert(0) += count;
        }
        Self {
            by_kind,
            native_failures,
        }
    }

    /// What was counted after `before`, a tally of the same machine.
    pub(super) fn since(&self, before: &Self) -> Self {
        let grown = |now: &BTreeMap<String, u64>, then: &BTreeMap<String, u64>| {
            now.iter()
                .filter_map(|(key, count)| {
                    let new = count - then.get(key).copied().unwrap_or(0);
                    (new > 0).then(|| (key.clone(), new))
                })
                .collect()
        };
        Self {
            by_kind: grown(&self.by_kind, &before.by_kind),
            native_failures: grown(&self.native_failures, &before.native_failures),
        }
    }

    /// How this tally differs from exactly the `expected` native failures, each a message and its
    /// count, and no other error of any kind; empty when it does not.
    pub(super) fn differences(&self, expected: &[(&str, u64)]) -> Vec<String> {
        let native_failures = expected
            .iter()
            .map(|&(message, count)| (message.to_owned(), count))
            .collect();
        let total: u64 = expected.iter().map(|(_, count)| count).sum();
        let by_kind = (total > 0)
            .then(|| (NATIVE_FAILED_KIND.to_owned(), total))
            .into_iter()
            .collect();
        let mut differences = mismatches(&self.native_failures, &native_failures);
        differences.extend(mismatches(&self.by_kind, &by_kind));
        differences
    }
}

fn mismatches(counted: &BTreeMap<String, u64>, expected: &BTreeMap<String, u64>) -> Vec<String> {
    let keys: BTreeSet<&String> = counted.keys().chain(expected.keys()).collect();
    keys.into_iter()
        .filter_map(|key| {
            let counted = counted.get(key).copied().unwrap_or(0);
            let expected = expected.get(key).copied().unwrap_or(0);
            (counted != expected).then(|| format!("{key}: {counted}, expected {expected}"))
        })
        .collect()
}

/// A message names the form it is about; which one is the install's data, not the test's.
fn mask_forms(message: &str) -> String {
    let is_form_key = |word: &str| {
        word.split_once(':').is_some_and(|(id, plugin)| {
            id.len() == 6
                && id.chars().all(|c| c.is_ascii_hexdigit())
                && [".esm", ".esp", ".esl"]
                    .iter()
                    .any(|extension| plugin.ends_with(extension))
        })
    };
    let words: Vec<&str> = message
        .split(' ')
        .map(|word| if is_form_key(word) { "_" } else { word })
        .collect();
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::papyrus::test_pex::{boolean, func, id, int, none, script};
    use crate::papyrus::test_vm::{FunctionExt, Harness, REF, Scripts};

    const ADD_REFUSED: &str =
        "ObjectReference.AddItem: only the player's inventory can be changed by a script yet";
    const REMOVE_ALL_REFUSED: &str = "ObjectReference.RemoveAllItems: only the player's inventory can be changed by a script yet";
    const CALL_ON_NONE_KIND: &str = "Cannot call _() on a None object, aborting function call";

    #[derive(Clone, Copy, PartialEq)]
    enum Also {
        Nothing,
        AnotherNative,
        ACallOnNone,
    }

    /// Two `AddItem` refusals on an actor that is not the player, and what `also` adds to them.
    fn tally_of_two_refused_adds(also: Also) -> ErrorTally {
        let add = || vec![none(), int(1), boolean(true)];
        let mut body = func("OnInit")
            .local("nobody", "ObjectReference")
            .method("AddItem", id("self"), "::nonevar", add())
            .method("AddItem", id("self"), "::nonevar", add());
        if also == Also::AnotherNative {
            let args = vec![none(), boolean(false)];
            body = body.method("RemoveAllItems", id("self"), "::nonevar", args);
        }
        if also == Also::ACallOnNone {
            body = body.method("AddItem", id("nobody"), "::nonevar", add());
        }
        let actor = script("T").parent("Actor").function(body);
        let mut harness = Harness::new(Scripts::with_base_types().add(actor));
        harness.attach(REF, "T");
        harness.run();
        ErrorTally::of(&harness.vm)
    }

    #[test]
    fn exactly_the_expected_refusals_are_no_difference() {
        let tally = tally_of_two_refused_adds(Also::Nothing);

        let from_the_start = tally.since(&ErrorTally::default());
        let after_itself = tally.since(&tally);

        assert_eq!(
            from_the_start.differences(&[(ADD_REFUSED, 2)]),
            Vec::<String>::new()
        );
        assert_eq!(after_itself.differences(&[]), Vec::<String>::new());
    }

    #[test]
    fn a_failure_of_another_native_is_a_difference() {
        let tally = tally_of_two_refused_adds(Also::AnotherNative);

        assert_eq!(
            tally.differences(&[(ADD_REFUSED, 2)]),
            [
                format!("{REMOVE_ALL_REFUSED}: 1, expected 0"),
                format!("{NATIVE_FAILED_KIND}: 3, expected 2"),
            ]
        );
    }

    #[test]
    fn the_same_count_for_another_reason_is_a_difference() {
        let tally = tally_of_two_refused_adds(Also::Nothing);
        let another = "ObjectReference.AddItem: the player holds no _";

        assert_eq!(
            tally.differences(&[(another, 2)]),
            [
                format!("{ADD_REFUSED}: 2, expected 0"),
                format!("{another}: 0, expected 2"),
            ]
        );
    }

    #[test]
    fn a_missing_expected_refusal_is_a_difference() {
        let tally = tally_of_two_refused_adds(Also::Nothing);

        assert_eq!(
            tally.differences(&[(ADD_REFUSED, 2), (REMOVE_ALL_REFUSED, 1)]),
            [
                format!("{REMOVE_ALL_REFUSED}: 0, expected 1"),
                format!("{NATIVE_FAILED_KIND}: 2, expected 3"),
            ]
        );
    }

    #[test]
    fn an_error_that_is_no_native_failure_is_a_difference() {
        let tally = tally_of_two_refused_adds(Also::ACallOnNone);

        assert_eq!(
            tally.differences(&[(ADD_REFUSED, 2)]),
            [format!("{CALL_ON_NONE_KIND}: 1, expected 0")]
        );
    }

    #[test]
    fn form_keys_are_masked_and_the_rest_of_a_message_is_kept() {
        assert_eq!(
            mask_forms("Actor.EquipItem: 00000A:Test.esm is not held"),
            "Actor.EquipItem: _ is not held"
        );
    }
}
