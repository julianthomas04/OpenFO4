//! The users of textures that the streamer's demand sweep knows nothing of: they ask for their
//! textures at full detail every frame.

use super::residency::TextureResidency;
use crate::rendering::grass::GrassStage;
use crate::rendering::pipboy::PipBoy;
use crate::rendering::skinning::CharacterSystem;

/// A user of textures that holds them at full detail while it is drawn.
pub trait PinnedTextures {
    /// Notes the demand of this frame; call every frame.
    fn note_texture_demand(&self, residency: &mut TextureResidency);
}

impl PinnedTextures for CharacterSystem {
    fn note_texture_demand(&self, residency: &mut TextureResidency) {
        Self::note_texture_demand(self, residency);
    }
}

impl PinnedTextures for GrassStage {
    fn note_texture_demand(&self, residency: &mut TextureResidency) {
        Self::note_texture_demand(self, residency);
    }
}

impl PinnedTextures for PipBoy {
    fn note_texture_demand(&self, residency: &mut TextureResidency) {
        Self::note_texture_demand(self, residency);
    }
}

/// The frame's pinned-texture users; every one of them is asked, none can be left out.
pub struct FramePinnedTextures<'a> {
    pub characters: &'a dyn PinnedTextures,
    pub grass: &'a dyn PinnedTextures,
    pub pipboy: &'a dyn PinnedTextures,
}

impl FramePinnedTextures<'_> {
    pub fn note_demand(&self, residency: &mut TextureResidency) {
        self.characters.note_texture_demand(residency);
        self.grass.note_texture_demand(residency);
        self.pipboy.note_texture_demand(residency);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::rendering::texture_streaming::ResidencyPolicy;

    #[derive(Default)]
    struct Asked(Cell<u32>);

    impl PinnedTextures for Asked {
        fn note_texture_demand(&self, _: &mut TextureResidency) {
            self.0.set(self.0.get() + 1);
        }
    }

    #[test]
    fn a_frame_asks_the_characters_the_grass_and_the_pipboy_once_each() {
        let mut residency = TextureResidency::new(
            ResidencyPolicy {
                global_skip: 0,
                max_anisotropy: 16,
            },
            "no-such-asset-root",
        );
        let (characters, grass, pipboy) = (Asked::default(), Asked::default(), Asked::default());
        FramePinnedTextures {
            characters: &characters,
            grass: &grass,
            pipboy: &pipboy,
        }
        .note_demand(&mut residency);
        assert_eq!(
            (characters.0.get(), grass.0.get(), pipboy.0.get()),
            (1, 1, 1)
        );
    }
}
