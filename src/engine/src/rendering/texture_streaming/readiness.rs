//! Whether a mesh using a texture would draw it as it is meant to look: loaded (or settled on
//! its stand-in because its file is missing) and sampled by the material bind group.

use crate::rendering::gpu_driven::{TextureArray, TextureHandle};
use crate::rendering::texture_streaming::residency::{TextureLoad, TextureResidency};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextureReadiness {
    /// Its file is still being read, or it was found broken and the game is ending.
    Loading,
    /// Loaded, or settled on its stand-in because its file is missing, but the material bind
    /// group still samples the view the slot held before.
    Unbound,
    Ready,
}

impl TextureReadiness {
    pub fn of(load: Option<TextureLoad>, view_bound: bool) -> Self {
        match load {
            Some(TextureLoad::Resident | TextureLoad::Missing) if view_bound => Self::Ready,
            Some(TextureLoad::Resident | TextureLoad::Missing) => Self::Unbound,
            Some(TextureLoad::Pending | TextureLoad::Broken) | None => Self::Loading,
        }
    }

    pub fn of_handle(
        residency: &TextureResidency,
        array: &TextureArray,
        handle: TextureHandle,
    ) -> Self {
        Self::of(residency.load_of(handle), array.view_bound(handle.slot))
    }
}

/// Lets a model that is loaded before it is shown take its first frame only once every texture
/// it uses is ready, so a stand-in is never on screen. Once open it stays open: a texture that
/// later refines (a finer mip is bound) is no reason to take a model that is in sight out again.
#[derive(Debug, Default)]
pub struct FirstShowGate {
    open: bool,
}

impl FirstShowGate {
    /// Whether the model may be drawn this frame, given the readiness of all its textures.
    pub fn admits(&mut self, textures: impl IntoIterator<Item = TextureReadiness>) -> bool {
        if !self.open {
            self.open = textures
                .into_iter()
                .all(|texture| texture == TextureReadiness::Ready);
        }
        self.open
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TextureReadiness::{Loading, Ready, Unbound};

    #[test]
    fn a_texture_is_ready_once_loaded_or_settled_on_its_stand_in_and_bound() {
        for load in [TextureLoad::Resident, TextureLoad::Missing] {
            assert_eq!(TextureReadiness::of(Some(load), true), Ready);
            assert_eq!(TextureReadiness::of(Some(load), false), Unbound);
        }
    }

    #[test]
    fn a_pending_broken_or_untracked_texture_is_still_loading() {
        for load in [Some(TextureLoad::Pending), Some(TextureLoad::Broken), None] {
            assert_eq!(TextureReadiness::of(load, true), Loading);
        }
    }

    #[test]
    fn a_gate_stays_shut_until_every_texture_is_ready() {
        let mut gate = FirstShowGate::default();
        assert!(!gate.admits([Ready, Unbound]));
        assert!(!gate.admits([Ready, Loading]));
        assert!(gate.admits([Ready, Ready]));
    }

    #[test]
    fn a_gate_admits_a_model_without_textures() {
        assert!(FirstShowGate::default().admits([]));
    }

    #[test]
    fn an_open_gate_stays_open_while_a_texture_refines() {
        let mut gate = FirstShowGate::default();
        assert!(gate.admits([Ready]));
        assert!(gate.admits([Unbound, Loading]));
    }
}
