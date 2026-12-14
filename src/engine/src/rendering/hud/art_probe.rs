//! A developer view of the HUD art path: `OPENFO4_HUD_ART_PROBE=<clip id>[,<clip id>...]` draws
//! every frame of the named art-manifest clips in one row centred on the stage, at their authored
//! size (a compass clip at the size the compass draws it), through the same atlas and pipeline the
//! compass icons use.

use super::art::{ArtBuilder, ArtFrame, HudArt};
use super::quad::PxRect;

pub const ART_PROBE_ENV: &str = "OPENFO4_HUD_ART_PROBE";
/// The space between two frames of the row, in stage pixels.
const GAP: f32 = 8.0;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{ART_PROBE_ENV}={0:?} names an empty clip id; expected <clip id>[,<clip id>...]")]
pub struct ArtProbeError(String);

/// The clips the probe shows, in the order named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtProbe {
    clip_ids: Vec<String>,
}

impl ArtProbe {
    /// `None` when `OPENFO4_HUD_ART_PROBE` is unset.
    pub fn from_env() -> Result<Option<Self>, ArtProbeError> {
        crate::utils::optional_env_var(ART_PROBE_ENV)
            .map(|value| Self::parse(&value))
            .transpose()
    }

    pub(super) fn parse(value: &str) -> Result<Self, ArtProbeError> {
        let clip_ids = value
            .split(',')
            .map(|id| {
                let id = id.trim();
                if id.is_empty() {
                    Err(ArtProbeError(value.to_owned()))
                } else {
                    Ok(id.to_owned())
                }
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { clip_ids })
    }

    /// The clips the HUD art has to load for the probe.
    pub fn clip_ids(&self) -> &[String] {
        &self.clip_ids
    }

    /// Every frame of every named clip, in order; `art` must have loaded [`Self::clip_ids`].
    pub fn row(&self, art: &HudArt) -> ProbeRow {
        let frames = self
            .clip_ids
            .iter()
            .flat_map(|id| {
                let count = art.frame_count(id).unwrap_or(0);
                (0..count).filter_map(move |frame| art.frame(id, frame))
            })
            .collect();
        ProbeRow { frames }
    }
}

/// The frames the probe draws.
pub struct ProbeRow {
    frames: Vec<ArtFrame>,
}

impl ProbeRow {
    /// Draws the frames side by side, [`GAP`] apart, the row's bounds centred on the middle of a
    /// stage of `stage` pixels.
    pub fn emit(&self, art: &HudArt, builder: &mut ArtBuilder, stage: (f32, f32), fb: (u32, u32)) {
        let width = |frame: &ArtFrame| {
            let [x_min, _, x_max, _] = art.bounds(*frame);
            x_max - x_min
        };
        let row_width: f32 = self.frames.iter().map(width).sum::<f32>()
            + GAP * self.frames.len().saturating_sub(1) as f32;
        let screen = PxRect {
            x: 0.0,
            y: 0.0,
            w: fb.0 as f32,
            h: fb.1 as f32,
        };
        let mut left = (stage.0 - row_width) / 2.0;
        for frame in &self.frames {
            let [x_min, y_min, _, y_max] = art.bounds(*frame);
            let at = (left - x_min, stage.1 / 2.0 - f32::midpoint(y_min, y_max));
            builder.frame(*frame, at, 1.0, screen);
            left += width(frame) + GAP;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::pipboy_art::hud_marker_clip_id;
    use crate::rendering::hud::art::recorded_quads;
    use crate::rendering::hud::art::test_support::{MARKER_HEIGHT, TWO_FRAME_TYPE, library};
    use crate::rendering::hud::layout::Layout;

    #[test]
    fn a_list_of_clip_ids_is_read_in_order_with_spaces_trimmed() {
        let probe = ArtProbe::parse("hud/player_set, hud/marker/3").unwrap();
        assert_eq!(probe.clip_ids(), ["hud/player_set", "hud/marker/3"]);
    }

    #[test]
    fn an_empty_entry_is_refused() {
        for value in ["", "hud/player_set,", " , hud/marker/3"] {
            assert_eq!(
                ArtProbe::parse(value),
                Err(ArtProbeError(value.to_owned())),
                "{value:?}"
            );
        }
    }

    #[test]
    fn every_frame_of_the_named_clips_is_drawn_side_by_side_centred_on_the_stage() {
        let dir = tempfile::tempdir().unwrap();
        let library = library(dir.path(), vec![], &[]);
        let probe = ArtProbe::parse(&format!(
            "hud/player_set,{}",
            hud_marker_clip_id(TWO_FRAME_TYPE)
        ))
        .unwrap();
        let mut art = HudArt::load(&library, [], MARKER_HEIGHT, probe.clip_ids()).unwrap();
        art.prepare(1.0).unwrap();
        let row = probe.row(&art);
        let fb = (1280, 720);
        let layout = Layout::hud_stage(fb);
        let mut verts = Vec::new();
        let mut builder = ArtBuilder::new(&art, &mut verts, &layout, fb);
        row.emit(&art, &mut builder, (1280.0, 720.0), fb);
        let lefts_and_tops: Vec<(f32, f32, f32)> = recorded_quads(&verts, fb)
            .into_iter()
            .map(|(rect, _)| (rect.x, rect.y, rect.w))
            .collect();
        assert_eq!(
            lefts_and_tops,
            [
                (602.0, 355.0, 20.0),
                (630.0, 355.0, 20.0),
                (658.0, 355.0, 20.0)
            ]
        );
    }
}
