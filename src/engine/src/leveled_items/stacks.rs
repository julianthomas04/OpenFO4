//! Rolls one leveled entry of a container record into every stack it adds.

use std::collections::HashSet;

use super::{
    ItemStack, LeveledEntryRow, LeveledList, LeveledLists, PERCENT, ResolveError, eligible_entries,
    validate_list,
};
use crate::random::RandomSource;
use crate::utils::warn_once;

/// Rolls `count` units of the list `root` for a player of `player_level` into the stacks they add,
/// in the order they are drawn. The same item can come in several stacks (from different entries
/// or rolls); the caller merges them.
///
/// Before the first draw the tree is validated as [`super::resolve`] does it, except for its
/// leaves: an unknown list, a cycle, player level 0 and a `count` of 0 are errors. A leaf that is
/// no list and fails `is_item` (an item the catalog lacks, a component or a reference form) is left
/// out with one warning per leaf, and the rest of its list still rolls. A count that overflows when
/// multiplied is logged and its stack left out.
///
/// Draws per roll of a list: the chance none, then the pick over the candidates (none with "use
/// all"); nested lists draw the same way, in the order they are entered. Chance none and the
/// candidates by level follow rules 1 and 2 of [`super::resolve`].
///
/// Named assumptions, pending a vanilla measurement:
/// - Flag bits: as the installer stores them, the number of Mutagen's `LeveledItem.Flag`
///   (`src/installer/file_converters/esm_loader.cs`, `LeveledItemProcessor`, writes
///   `record.Flags`; the names are listed at `crate::assets::db::leveled_items::LeveledItemRow`):
///   1 `CalculateFromAllLevelsLessThanOrEqualPlayer`, 2 `CalculateForEachItemInCount`, 4 `UseAll`.
/// - `UseAll` keeps the level selection: every candidate of rule 2 contributes, in record order,
///   and no entry above the player's level does.
/// - `CalculateForEachItemInCount`: the list is rolled once per unit of the count asked of it,
///   each roll independent, its chance none included. Without the flag the list is rolled once
///   and every stack of that roll multiplied by the count.
/// - When: a container is rolled the first time the player aims at it, at the player's level at
///   that moment, and keeps its contents for the session.
pub fn resolve_stacks(
    lists: &LeveledLists,
    is_item: &dyn Fn(&str) -> bool,
    root: &str,
    count: u32,
    player_level: u32,
    rng: &mut dyn RandomSource,
) -> Result<Vec<ItemStack>, ResolveError> {
    if player_level == 0 {
        return Err(ResolveError::InvalidLevel(player_level));
    }
    if count == 0 {
        return Err(ResolveError::ZeroCount(root.to_owned()));
    }
    validate_list(lists, &|_| true, root, &mut Vec::new(), &mut HashSet::new())?;
    let mut roller = Roller {
        lists,
        is_item,
        player_level,
        rng,
        stacks: Vec::new(),
    };
    roller.roll(root, count)?;
    Ok(roller.stacks)
}

struct Roller<'a> {
    lists: &'a LeveledLists,
    is_item: &'a dyn Fn(&str) -> bool,
    player_level: u32,
    rng: &'a mut dyn RandomSource,
    stacks: Vec<ItemStack>,
}

impl Roller<'_> {
    /// Adds `count` units of the list `key`.
    fn roll(&mut self, key: &str, count: u32) -> Result<(), ResolveError> {
        let lists = self.lists;
        let list = lists
            .get(key)
            .ok_or_else(|| ResolveError::UnknownList(key.to_owned()))?;
        if list.flags.for_each_in_count {
            for _ in 0..count {
                self.roll_once(key, list)?;
            }
            return Ok(());
        }
        let first_new = self.stacks.len();
        self.roll_once(key, list)?;
        let rolled = self.stacks.split_off(first_new);
        for stack in rolled {
            if let Some(total) = stack.count.checked_mul(count) {
                self.stacks.push(ItemStack {
                    count: total,
                    ..stack
                });
            } else {
                tracing::warn!(
                    "leveled list {key}: {} units of {} times {count} overflow; the stack is left out",
                    stack.count,
                    stack.base
                );
            }
        }
        Ok(())
    }

    /// One roll of `list`: its chance none, then its pick or, with "use all", every candidate.
    fn roll_once(&mut self, key: &str, list: &LeveledList) -> Result<(), ResolveError> {
        if self.rng.below(PERCENT) < usize::from(list.chance_none) {
            return Ok(());
        }
        let candidates = eligible_entries(list, self.player_level);
        if candidates.is_empty() {
            return Ok(());
        }
        if list.flags.use_all {
            for entry in candidates {
                self.add_entry(key, entry)?;
            }
            Ok(())
        } else {
            let entry = candidates[self.rng.below(candidates.len())];
            self.add_entry(key, entry)
        }
    }

    fn add_entry(&mut self, list: &str, entry: &LeveledEntryRow) -> Result<(), ResolveError> {
        let target = entry.target.as_str();
        if entry.count == 0 {
            warn_once(&format!("leveled-zero-count:{list}:{target}"), || {
                format!("leveled list {list}: the entry {target} has a count of 0 and adds nothing")
            });
            return Ok(());
        }
        if self.lists.get(target).is_some() {
            return self.roll(target, entry.count);
        }
        if (self.is_item)(target) {
            self.stacks.push(ItemStack {
                base: target.to_owned(),
                count: entry.count,
            });
        } else {
            warn_once(&format!("leveled-unknown-leaf:{target}"), || {
                format!(
                    "leveled list {list}: {target} is neither a list nor a known item and is left out"
                )
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::db::leveled_items::LeveledItemRow;
    use crate::random::test_support::ScriptedRandom;

    const ALL_LEVELS: u8 = 1;
    const FOR_EACH_IN_COUNT: u8 = 2;
    const USE_ALL: u8 = 4;
    const ALWAYS: usize = 99;

    fn entry(target: &str, level: u32, count: u32) -> LeveledEntryRow {
        LeveledEntryRow {
            target: target.to_owned(),
            level,
            count,
            chance_none: 0,
        }
    }

    fn list(
        key: &str,
        chance_none: u8,
        flags: u8,
        entries: Vec<LeveledEntryRow>,
    ) -> LeveledItemRow {
        LeveledItemRow {
            form_key: key.to_owned(),
            editor_id: None,
            chance_none,
            flags,
            entries,
            chance_none_global: None,
            max_count: None,
        }
    }

    fn is_item(key: &str) -> bool {
        matches!(key, "a" | "b" | "c" | "d")
    }

    fn stack(base: &str, count: u32) -> ItemStack {
        ItemStack {
            base: base.to_owned(),
            count,
        }
    }

    fn run(
        rows: Vec<LeveledItemRow>,
        root: &str,
        count: u32,
        level: u32,
        rng: &mut ScriptedRandom,
    ) -> Result<Vec<ItemStack>, ResolveError> {
        resolve_stacks(
            &LeveledLists::from_rows(rows),
            &is_item,
            root,
            count,
            level,
            rng,
        )
    }

    #[test]
    fn use_all_adds_every_eligible_entry_in_record_order_and_rolls_nested_lists() {
        let rows = vec![
            list(
                "all",
                0,
                USE_ALL | ALL_LEVELS,
                vec![entry("a", 1, 2), entry("inner", 1, 3), entry("d", 5, 1)],
            ),
            list("inner", 0, 0, vec![entry("b", 1, 1), entry("c", 1, 1)]),
        ];
        let mut rng = ScriptedRandom::new(&[ALWAYS, ALWAYS, 1], &[]);

        let stacks = run(rows, "all", 1, 1, &mut rng).unwrap();

        assert_eq!(stacks, [stack("a", 2), stack("c", 3)]);
        assert_eq!(
            rng.asked_below(),
            &[100, 100, 2],
            "no pick for the use-all list"
        );
    }

    #[test]
    fn use_all_without_the_all_levels_flag_keeps_only_the_highest_eligible_level() {
        let rows = vec![list(
            "all",
            0,
            USE_ALL,
            vec![entry("a", 1, 1), entry("b", 2, 1), entry("c", 2, 1)],
        )];
        let mut rng = ScriptedRandom::new(&[ALWAYS], &[]);

        let stacks = run(rows, "all", 1, 2, &mut rng).unwrap();

        assert_eq!(stacks, [stack("b", 1), stack("c", 1)]);
    }

    #[test]
    fn without_for_each_the_list_rolls_once_and_every_stack_is_multiplied_by_the_count() {
        let rows = vec![list(
            "plain",
            0,
            USE_ALL,
            vec![entry("a", 1, 2), entry("b", 1, 3)],
        )];
        let mut rng = ScriptedRandom::new(&[ALWAYS], &[]);

        let stacks = run(rows, "plain", 3, 1, &mut rng).unwrap();

        assert_eq!(stacks, [stack("a", 6), stack("b", 9)]);
        assert_eq!(rng.asked_below(), &[100]);
    }

    #[test]
    fn for_each_rolls_once_per_unit_each_roll_with_its_own_chance_none_and_pick() {
        let rows = vec![list(
            "each",
            50,
            FOR_EACH_IN_COUNT,
            vec![entry("a", 1, 1), entry("b", 1, 1)],
        )];
        let mut rng = ScriptedRandom::new(&[ALWAYS, 1, 10, ALWAYS, 0], &[]);

        let stacks = run(rows, "each", 3, 1, &mut rng).unwrap();

        assert_eq!(stacks, [stack("b", 1), stack("a", 1)]);
        assert_eq!(rng.asked_below(), &[100, 2, 100, 100, 2]);
    }

    #[test]
    fn a_nested_for_each_list_rolls_per_unit_of_its_entry_and_the_outer_count_multiplies_it() {
        let rows = vec![
            list("outer", 0, 0, vec![entry("inner", 1, 2)]),
            list(
                "inner",
                0,
                FOR_EACH_IN_COUNT,
                vec![entry("a", 1, 1), entry("b", 1, 1)],
            ),
        ];
        let mut rng = ScriptedRandom::new(&[ALWAYS, 0, ALWAYS, 0, ALWAYS, 1], &[]);

        let stacks = run(rows, "outer", 3, 1, &mut rng).unwrap();

        assert_eq!(stacks, [stack("a", 3), stack("b", 3)]);
    }

    #[test]
    fn a_root_that_rolls_its_chance_none_adds_nothing() {
        let rows = vec![list("rare", 50, USE_ALL, vec![entry("a", 1, 1)])];
        let mut rng = ScriptedRandom::new(&[49], &[]);

        assert_eq!(run(rows, "rare", 1, 1, &mut rng).unwrap(), []);
    }

    #[test]
    fn an_unknown_leaf_is_left_out_alone_and_the_rest_of_its_list_kept() {
        let rows = vec![list(
            "all",
            0,
            USE_ALL,
            vec![entry("a", 1, 1), entry("component", 1, 4), entry("b", 1, 2)],
        )];
        let mut rng = ScriptedRandom::new(&[ALWAYS], &[]);

        let stacks = run(rows, "all", 1, 1, &mut rng).unwrap();

        assert_eq!(stacks, [stack("a", 1), stack("b", 2)]);
    }

    #[test]
    fn a_picked_unknown_leaf_adds_nothing_and_is_no_error() {
        let rows = vec![list("pick", 0, 0, vec![entry("component", 1, 1)])];
        let mut rng = ScriptedRandom::new(&[ALWAYS, 0], &[]);

        assert_eq!(run(rows, "pick", 1, 1, &mut rng).unwrap(), []);
    }

    #[test]
    fn a_count_that_overflows_leaves_out_its_stack_only() {
        let rows = vec![list(
            "big",
            0,
            USE_ALL,
            vec![entry("a", 1, u32::MAX), entry("b", 1, 2)],
        )];
        let mut rng = ScriptedRandom::new(&[ALWAYS], &[]);

        let stacks = run(rows, "big", 2, 1, &mut rng).unwrap();

        assert_eq!(stacks, [stack("b", 4)]);
    }

    #[test]
    fn a_nested_entry_with_a_count_of_zero_adds_nothing() {
        let rows = vec![
            list(
                "all",
                0,
                USE_ALL,
                vec![entry("inner", 1, 0), entry("a", 1, 1)],
            ),
            list("inner", 0, 0, vec![entry("b", 1, 1)]),
        ];
        let mut rng = ScriptedRandom::new(&[ALWAYS], &[]);

        assert_eq!(run(rows, "all", 1, 1, &mut rng).unwrap(), [stack("a", 1)]);
    }

    #[test]
    fn invalid_requests_and_trees_fail_before_any_draw() {
        let cycle = || {
            vec![
                list("one", 0, 0, vec![entry("two", 1, 1)]),
                list("two", 0, 0, vec![entry("one", 1, 1)]),
            ]
        };
        let cases = [
            (cycle(), "one", 1, 1, ResolveError::Cycle("one".to_owned())),
            (
                cycle(),
                "missing",
                1,
                1,
                ResolveError::UnknownList("missing".to_owned()),
            ),
            (cycle(), "one", 1, 0, ResolveError::InvalidLevel(0)),
            (
                cycle(),
                "one",
                0,
                1,
                ResolveError::ZeroCount("one".to_owned()),
            ),
        ];
        for (rows, root, count, level, expected) in cases {
            let mut rng = ScriptedRandom::silent();
            assert_eq!(run(rows, root, count, level, &mut rng), Err(expected));
        }
    }
}
