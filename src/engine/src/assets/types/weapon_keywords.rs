//! The keywords a weapon has once its default mods are on: the keywords of the WEAP record with
//! the keyword edits of each default mod applied. Animation subgraphs are chosen on these.

/// One entry of an object modification's `Keywords` property.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeywordEdit {
    Add(String),
    Remove(String),
}

/// `base` with the edits of each mod applied in turn, mods in the order of the default
/// combination and each mod's edits in record order. A keyword is kept once, in the position it
/// first appeared; removing one that is absent changes nothing.
///
/// The order across mods is assumed, not read from the data: every edit's `step` is 0, so nothing
/// else orders them. It decides the result only where one mod removes a keyword another adds
/// (one weapon in the base game).
pub fn effective_keywords<'a>(
    base: &[String],
    mod_edits: impl IntoIterator<Item = &'a [KeywordEdit]>,
) -> Vec<String> {
    let mut keywords = base.to_vec();
    for edit in mod_edits.into_iter().flatten() {
        match edit {
            KeywordEdit::Add(keyword) => {
                if !keywords.contains(keyword) {
                    keywords.push(keyword.clone());
                }
            }
            KeywordEdit::Remove(keyword) => keywords.retain(|have| have != keyword),
        }
    }
    keywords
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(list: &[&str]) -> Vec<String> {
        list.iter().map(|key| (*key).to_owned()).collect()
    }

    fn add(key: &str) -> KeywordEdit {
        KeywordEdit::Add(key.to_owned())
    }

    fn remove(key: &str) -> KeywordEdit {
        KeywordEdit::Remove(key.to_owned())
    }

    #[test]
    fn a_mod_adds_its_keywords_after_the_records_own() {
        let edits = [add("grip"), add("mag")];
        assert_eq!(
            effective_keywords(&keys(&["base"]), [edits.as_slice()]),
            keys(&["base", "grip", "mag"])
        );
    }

    #[test]
    fn a_mod_removes_a_keyword_of_the_record_or_of_an_earlier_mod() {
        let first = [add("grip"), add("auto")];
        let second = [remove("base"), remove("auto")];
        assert_eq!(
            effective_keywords(
                &keys(&["base", "other"]),
                [first.as_slice(), second.as_slice()]
            ),
            keys(&["other", "grip"])
        );
    }

    #[test]
    fn a_mod_without_keyword_edits_changes_nothing() {
        let nothing: [KeywordEdit; 0] = [];
        assert_eq!(
            effective_keywords(&keys(&["base"]), [nothing.as_slice()]),
            keys(&["base"])
        );
        assert_eq!(effective_keywords(&keys(&["base"]), []), keys(&["base"]));
    }

    #[test]
    fn adding_a_keyword_already_present_does_not_repeat_it() {
        let edits = [add("base"), add("grip"), add("grip")];
        assert_eq!(
            effective_keywords(&keys(&["base"]), [edits.as_slice()]),
            keys(&["base", "grip"])
        );
    }

    #[test]
    fn removing_an_absent_keyword_changes_nothing() {
        let edits = [remove("missing")];
        assert_eq!(
            effective_keywords(&keys(&["base"]), [edits.as_slice()]),
            keys(&["base"])
        );
    }

    #[test]
    fn mods_apply_in_the_order_given_so_a_later_add_restores_a_removed_keyword() {
        let removes = [remove("auto")];
        let adds = [add("auto")];
        assert_eq!(
            effective_keywords(&keys(&[]), [adds.as_slice(), removes.as_slice()]),
            keys(&[])
        );
        assert_eq!(
            effective_keywords(&keys(&[]), [removes.as_slice(), adds.as_slice()]),
            keys(&["auto"])
        );
    }
}
