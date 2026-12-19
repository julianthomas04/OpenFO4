//! The layout keys every screen reads, checked together when the engine boots.

use super::{container_menu, hud, menu, pipboy, quick_loot_input, scaleform};
use crate::ui_layout::KeyCheck;

/// Every key group the screens resolve at boot; a screen missing here fails at its first draw
/// instead of at boot.
pub(super) fn boot_key_checks() -> [&'static dyn KeyCheck; 7] {
    [
        &pipboy::LAYOUT_KEYS,
        &hud::LAYOUT_KEYS,
        &menu::LAYOUT_KEYS,
        &container_menu::LAYOUT_KEYS,
        &scaleform::cursor::LAYOUT_KEYS,
        &scaleform::vignette::LAYOUT_KEYS,
        &quick_loot_input::TRANSFER_KEYS,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_layout::test_support::{layout_with_movie, movie_json};

    #[test]
    fn a_layout_without_the_vignette_movie_fails_the_boot_check_naming_it() {
        let layout = layout_with_movie("Other", &movie_json("Other", &serde_json::json!({})));

        let error = layout.validate(&boot_key_checks()).unwrap_err().to_string();

        assert!(error.contains(scaleform::vignette::MOVIE), "{error}");
    }
}
