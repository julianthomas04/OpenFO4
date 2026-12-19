//! Rolls leveled item lists: into the one item stack a placeholder reference stands for
//! ([`resolve`]), or into every stack one entry of a container record adds ([`resolve_stacks`]).

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::assets::db::leveled_items::{LeveledEntryRow, LeveledItemRow};
use crate::random::RandomSource;

mod stacks;
#[cfg(test)]
mod tests;

pub use stacks::resolve_stacks;

const FLAG_ALL_LEVELS_AT_OR_BELOW_PLAYER: u8 = 1;
const FLAG_FOR_EACH_IN_COUNT: u8 = 2;
const FLAG_USE_ALL: u8 = 4;
const PERCENT: usize = 100;

/// The three flag bits of a list (their meanings: [`resolve_stacks`]). [`resolve`] applies bits 1
/// and 4 and leaves bit 2 aside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeveledFlags {
    pub all_levels_at_or_below_player: bool,
    pub for_each_in_count: bool,
    pub use_all: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeveledList {
    pub chance_none: u8,
    /// The global that stands for the list's chance none; carried from the row, not applied here.
    pub chance_none_global: Option<String>,
    /// The largest count of a roll; carried from the row, not applied here.
    pub max_count: Option<u32>,
    pub flags: LeveledFlags,
    pub entries: Vec<LeveledEntryRow>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LeveledLists {
    lists: HashMap<String, LeveledList>,
}

impl LeveledLists {
    pub fn from_rows(rows: Vec<LeveledItemRow>) -> Self {
        let lists = rows
            .into_iter()
            .map(|row| {
                let list = LeveledList {
                    chance_none: row.chance_none,
                    chance_none_global: row.chance_none_global,
                    max_count: row.max_count,
                    flags: LeveledFlags {
                        all_levels_at_or_below_player: row.flags
                            & FLAG_ALL_LEVELS_AT_OR_BELOW_PLAYER
                            != 0,
                        for_each_in_count: row.flags & FLAG_FOR_EACH_IN_COUNT != 0,
                        use_all: row.flags & FLAG_USE_ALL != 0,
                    },
                    entries: row.entries,
                };
                (row.form_key, list)
            })
            .collect();
        Self { lists }
    }

    pub fn get(&self, key: &str) -> Option<&LeveledList> {
        self.lists.get(key)
    }

    /// Every target other than a list that some roll of `root` can reach, at any player level;
    /// empty for an unknown list. Each nested list is entered once, so a cycle ends.
    pub fn possible_items<'a>(&'a self, root: &'a str) -> BTreeSet<&'a str> {
        let mut items = BTreeSet::new();
        let mut entered = HashSet::new();
        let mut pending = vec![root];
        while let Some(key) = pending.pop() {
            let Some(list) = self.get(key).filter(|_| entered.insert(key)) else {
                continue;
            };
            for entry in &list.entries {
                if self.get(&entry.target).is_some() {
                    pending.push(&entry.target);
                } else {
                    items.insert(entry.target.as_str());
                }
            }
        }
        items
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemStack {
    pub base: String,
    pub count: u32,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ResolveError {
    #[error("leveled list {0} does not exist")]
    UnknownList(String),
    #[error("leveled list {list} names {target}, which is neither a list nor an item")]
    UnknownEntry { list: String, target: String },
    #[error("leveled list {0} contains itself")]
    Cycle(String),
    #[error("a player level of {0} is not a level the game has")]
    InvalidLevel(u32),
    #[error("zero units of leveled list {0} were asked for")]
    ZeroCount(String),
}

/// Resolves the list `root` for a player of `player_level` (at least 1: 0 is `InvalidLevel`);
/// `Ok(None)` means nothing spawns.
///
/// The caller owns the randomness and seeds it; the resolver draws from `rng` in a fixed order:
/// per list the chance none first (always one draw), then the pick (one draw over the candidates,
/// none with `use_all`); nested lists draw the same way, in the order they are entered. The whole
/// tree reachable from `root` is validated before the first draw (unknown list or item target,
/// cycle), so a failure is the same for every reference of a list, whatever the roll.
///
/// Rules (public CK wiki: `falloutck.uesp.net` `LeveledCharacter`, `cs.uesp.net` Leveled Item; unverified
/// against the game):
/// 1. `chance_none` percent: `rng.below(100) < chance_none` ends the list with nothing.
/// 2. Candidates: entries with `level <= player_level`; without
///    `flags.all_levels_at_or_below_player` only those of the highest such level. No candidate:
///    `Ok(None)` (the game's behaviour is unverified; the caller logs it at debug level).
/// 3. `flags.use_all`: the first candidate in record order. Otherwise a uniform pick over the
///    candidates; an entry listed twice weighs twice.
/// 4. A picked target that is a list is resolved recursively and its count multiplied by the
///    entry's (saturating); any other target must satisfy `is_item`.
/// 5. Not applied: bit 2, per-entry chance none, max count, the global chance none, per-entry
///    condition data.
pub fn resolve(
    lists: &LeveledLists,
    is_item: &dyn Fn(&str) -> bool,
    root: &str,
    player_level: u32,
    rng: &mut dyn RandomSource,
) -> Result<Option<ItemStack>, ResolveError> {
    if player_level == 0 {
        return Err(ResolveError::InvalidLevel(player_level));
    }
    validate_list(lists, is_item, root, &mut Vec::new(), &mut HashSet::new())?;
    roll_list(lists, root, player_level, rng)
}

fn validate_list<'a>(
    lists: &'a LeveledLists,
    is_item: &dyn Fn(&str) -> bool,
    key: &'a str,
    path: &mut Vec<&'a str>,
    validated: &mut HashSet<&'a str>,
) -> Result<(), ResolveError> {
    let list = lists
        .get(key)
        .ok_or_else(|| ResolveError::UnknownList(key.to_owned()))?;
    if path.contains(&key) {
        return Err(ResolveError::Cycle(key.to_owned()));
    }
    if validated.contains(key) {
        return Ok(());
    }
    path.push(key);
    for entry in &list.entries {
        if lists.get(&entry.target).is_some() {
            validate_list(lists, is_item, &entry.target, path, validated)?;
        } else if !is_item(&entry.target) {
            return Err(ResolveError::UnknownEntry {
                list: key.to_owned(),
                target: entry.target.clone(),
            });
        }
    }
    path.pop();
    validated.insert(key);
    Ok(())
}

fn roll_list(
    lists: &LeveledLists,
    key: &str,
    player_level: u32,
    rng: &mut dyn RandomSource,
) -> Result<Option<ItemStack>, ResolveError> {
    let list = lists
        .get(key)
        .ok_or_else(|| ResolveError::UnknownList(key.to_owned()))?;
    if rng.below(PERCENT) < usize::from(list.chance_none) {
        return Ok(None);
    }
    let candidates = eligible_entries(list, player_level);
    let entry = match candidates.as_slice() {
        [] => return Ok(None),
        [first, ..] if list.flags.use_all => *first,
        _ => candidates[rng.below(candidates.len())],
    };
    if lists.get(&entry.target).is_none() {
        return Ok(Some(ItemStack {
            base: entry.target.clone(),
            count: entry.count,
        }));
    }
    Ok(
        roll_list(lists, &entry.target, player_level, rng)?.map(|nested| ItemStack {
            count: nested.count.saturating_mul(entry.count),
            ..nested
        }),
    )
}

fn eligible_entries(list: &LeveledList, player_level: u32) -> Vec<&LeveledEntryRow> {
    let eligible = list
        .entries
        .iter()
        .filter(|entry| entry.level <= player_level);
    if list.flags.all_levels_at_or_below_player {
        return eligible.collect();
    }
    let eligible: Vec<_> = eligible.collect();
    let highest = eligible.iter().map(|entry| entry.level).max();
    eligible
        .into_iter()
        .filter(|entry| Some(entry.level) == highest)
        .collect()
}
