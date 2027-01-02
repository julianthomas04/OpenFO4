//! Assets the world needs but cannot use. A file that is absent is not broken: its stand-in
//! is drawn and a warning names it. A file that exists but cannot be read, parsed or uploaded
//! ends the game, and so does a load that never finishes.

use std::fmt;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrokenAsset {
    Texture {
        path: String,
        reason: String,
    },
    LodCell {
        grid: (i32, i32),
        reason: String,
    },
    /// A cell waited `waited` for the textures in `waiting`, described with their state.
    TexturesOverdue {
        grid: (i32, i32),
        lod: bool,
        waited: Duration,
        waiting: Vec<String>,
    },
    /// The weapon in the player's hand waited `waited` for the textures in `waiting`.
    HeldWeaponTexturesOverdue {
        waited: Duration,
        waiting: Vec<String>,
    },
    /// An attachment model waited `waited` for the textures in `waiting`.
    AttachmentTexturesOverdue {
        model: String,
        waited: Duration,
        waiting: Vec<String>,
    },
}

impl fmt::Display for BrokenAsset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Texture { path, reason } => write!(f, "texture '{path}' is broken: {reason}"),
            Self::LodCell { grid, reason } => {
                write!(
                    f,
                    "LOD cell ({}, {}) failed to load: {reason}",
                    grid.0, grid.1
                )
            }
            Self::TexturesOverdue {
                grid,
                lod,
                waited,
                waiting,
            } => write!(
                f,
                "the textures of the {} cell ({}, {}) are not ready after {:.1}s: {}",
                if *lod { "LOD" } else { "full-detail" },
                grid.0,
                grid.1,
                waited.as_secs_f32(),
                waiting.join(", "),
            ),
            Self::HeldWeaponTexturesOverdue { waited, waiting } => write!(
                f,
                "the textures of the weapon in hand are not ready after {:.1}s: {}",
                waited.as_secs_f32(),
                waiting.join(", "),
            ),
            Self::AttachmentTexturesOverdue {
                model,
                waited,
                waiting,
            } => write!(
                f,
                "the textures of attachment '{model}' are not ready after {:.1}s: {}",
                waited.as_secs_f32(),
                waiting.join(", "),
            ),
        }
    }
}

/// Every broken asset one frame ran into.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub struct BrokenAssets(pub Vec<BrokenAsset>);

impl fmt::Display for BrokenAssets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} broken asset(s): ", self.0.len())?;
        for (index, asset) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str("; ")?;
            }
            write!(f, "{asset}")?;
        }
        Ok(())
    }
}

/// Collects the broken assets found while a frame runs, for the frame to end the game with.
#[derive(Debug, Default)]
pub struct BrokenAssetSink(Vec<BrokenAsset>);

impl BrokenAssetSink {
    pub fn push(&mut self, asset: BrokenAsset) {
        self.0.push(asset);
    }

    pub fn extend(&mut self, assets: impl IntoIterator<Item = BrokenAsset>) {
        self.0.extend(assets);
    }

    /// `Err` with everything collected since the last call, `Ok` when nothing was.
    pub fn take(&mut self) -> Result<(), BrokenAssets> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(BrokenAssets(std::mem::take(&mut self.0)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture(path: &str) -> BrokenAsset {
        BrokenAsset::Texture {
            path: path.to_owned(),
            reason: "invalid DDS".to_owned(),
        }
    }

    #[test]
    fn an_empty_sink_is_fine() {
        assert_eq!(BrokenAssetSink::default().take(), Ok(()));
    }

    #[test]
    fn the_sink_hands_over_everything_collected_once() {
        let mut sink = BrokenAssetSink::default();
        sink.push(texture("a.dds"));
        sink.extend([texture("b.dds")]);

        assert_eq!(
            sink.take(),
            Err(BrokenAssets(vec![texture("a.dds"), texture("b.dds")]))
        );
        assert_eq!(sink.take(), Ok(()));
    }

    #[test]
    fn the_report_names_every_broken_asset() {
        let lod_cell = BrokenAsset::LodCell {
            grid: (-3, 12),
            reason: "the cell row has no form_key".to_owned(),
        };
        let overdue = BrokenAsset::TexturesOverdue {
            grid: (4, -2),
            lod: false,
            waited: Duration::from_secs(30),
            waiting: vec![
                "'a.dds' (read in flight)".to_owned(),
                "'b.dds' (resident)".to_owned(),
            ],
        };
        let held_weapon = BrokenAsset::HeldWeaponTexturesOverdue {
            waited: Duration::from_secs(30),
            waiting: vec!["'c.dds' (waiting for its read to start)".to_owned()],
        };
        let attachment = BrokenAsset::AttachmentTexturesOverdue {
            model: "model.glb".to_owned(),
            waited: Duration::from_secs(30),
            waiting: vec!["'d.dds' (read in flight)".to_owned()],
        };
        let report = BrokenAssets(vec![
            texture("a.dds"),
            lod_cell,
            overdue,
            held_weapon,
            attachment,
        ])
        .to_string();
        assert_eq!(
            report,
            "5 broken asset(s): texture 'a.dds' is broken: invalid DDS; \
             LOD cell (-3, 12) failed to load: the cell row has no form_key; \
             the textures of the full-detail cell (4, -2) are not ready after 30.0s: \
             'a.dds' (read in flight), 'b.dds' (resident); \
             the textures of the weapon in hand are not ready after 30.0s: \
             'c.dds' (waiting for its read to start); \
             the textures of attachment 'model.glb' are not ready after 30.0s: 'd.dds' (read in flight)"
        );
    }
}
