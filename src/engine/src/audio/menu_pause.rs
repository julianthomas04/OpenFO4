//! Which sounds a menu pauses: those of a sound category that carries a pause flag.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use super::sound_mix::MixError;
use crate::assets::db::music::SoundCategory;

/// Category flag: the sounds pause at once while a menu is open.
const PAUSE_IMMEDIATELY_FLAG: u32 = 0x08;
/// Category flag: the sounds pause with a fade while a menu is open.
const PAUSE_WITH_FADE_FLAG: u32 = 0x10;

/// How long a pause with a fade takes to reach silence, and the resume to come back. ASSUMED: no
/// record states it, and no capture has measured it.
pub const MENU_PAUSE_FADE: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuPause {
    Immediately,
    WithFade,
}

impl MenuPause {
    /// The time the pause and the resume take.
    pub fn duration(self) -> Duration {
        match self {
            Self::Immediately => Duration::ZERO,
            Self::WithFade => MENU_PAUSE_FADE,
        }
    }
}

/// How a menu pauses the sounds of the category `category`, or `None` when it does not. The
/// nearest category of the chain up to the root that carries a pause flag decides; a category
/// that carries both flags pauses at once. ASSUMED: a child category inherits the flag of its
/// parent, as it inherits the volume.
pub fn menu_pause_of(
    category: &str,
    categories: &HashMap<String, SoundCategory>,
) -> Result<Option<MenuPause>, MixError> {
    let mut key = category;
    let mut visited = HashSet::new();
    loop {
        if !visited.insert(key) {
            return Err(MixError::CategoryCycle(key.to_string()));
        }
        let found = categories
            .get(key)
            .ok_or_else(|| MixError::UnknownCategory(key.to_string()))?;
        if found.flags & PAUSE_IMMEDIATELY_FLAG != 0 {
            return Ok(Some(MenuPause::Immediately));
        }
        if found.flags & PAUSE_WITH_FADE_FLAG != 0 {
            return Ok(Some(MenuPause::WithFade));
        }
        match &found.parent {
            Some(parent) => key = parent,
            None => return Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn category(key: &str, flags: u32, parent: Option<&str>) -> (String, SoundCategory) {
        (
            key.to_string(),
            SoundCategory {
                form_key: key.to_string(),
                editor_id: None,
                parent: parent.map(ToString::to_string),
                static_multiplier: Some(1.0),
                flags,
            },
        )
    }

    fn chain(leaf_flags: u32, parent_flags: u32) -> HashMap<String, SoundCategory> {
        HashMap::from([
            category("leaf", leaf_flags, Some("parent")),
            category("parent", parent_flags, None),
        ])
    }

    #[test]
    fn a_category_without_a_pause_flag_is_not_paused() {
        assert_eq!(menu_pause_of("leaf", &chain(0x04 | 0x20, 0)), Ok(None));
    }

    #[test]
    fn the_immediate_flag_pauses_at_once() {
        assert_eq!(
            menu_pause_of("leaf", &chain(0x08, 0)),
            Ok(Some(MenuPause::Immediately))
        );
    }

    #[test]
    fn the_fade_flag_pauses_with_a_fade() {
        assert_eq!(
            menu_pause_of("leaf", &chain(0x10 | 0x04, 0)),
            Ok(Some(MenuPause::WithFade))
        );
    }

    #[test]
    fn both_flags_pause_at_once() {
        assert_eq!(
            menu_pause_of("leaf", &chain(0x18, 0)),
            Ok(Some(MenuPause::Immediately))
        );
    }

    #[test]
    fn a_category_takes_the_flag_of_the_nearest_ancestor_that_has_one() {
        assert_eq!(
            menu_pause_of("leaf", &chain(0, 0x10)),
            Ok(Some(MenuPause::WithFade))
        );
        assert_eq!(
            menu_pause_of("leaf", &chain(0x08, 0x10)),
            Ok(Some(MenuPause::Immediately))
        );
    }

    #[test]
    fn an_unknown_category_and_a_parent_cycle_are_errors() {
        assert_eq!(
            menu_pause_of("nowhere", &chain(0, 0)),
            Err(MixError::UnknownCategory("nowhere".to_string()))
        );
        let mut cyclic = chain(0, 0);
        cyclic.get_mut("parent").unwrap().parent = Some("leaf".to_string());
        assert!(matches!(
            menu_pause_of("leaf", &cyclic),
            Err(MixError::CategoryCycle(_))
        ));
    }

    #[test]
    fn the_immediate_pause_takes_no_time_and_the_fade_takes_the_assumed_fade() {
        assert_eq!(MenuPause::Immediately.duration(), Duration::ZERO);
        assert_eq!(MenuPause::WithFade.duration(), MENU_PAUSE_FADE);
    }
}
