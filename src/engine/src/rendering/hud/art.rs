//! HUD art: the art-manifest clips the HUD draws (the compass's map marker symbols and the
//! player's own marker), parsed at start, rasterised into one [`Atlas`] at the size they are
//! drawn at on the framebuffer and drawn as textured quads multiplied by the HUD tint.
//!
//! The map marker clips are drawn with their bounds scaled to the compass marker height
//! (`fCompMarkerHeight`), the player's own marker at its authored size. Each is rasterised at
//! that size, so no texture is stretched unless a caller asks [`ArtBuilder::frame`] for another
//! size (the player-set marker's, which follows its distance).
//!
//! Every clip must be white mask art: the atlas keeps only coverage, and the HUD tint gives the
//! colour, the way the HUD's rectangles are white art multiplied by the tint.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use resvg::usvg;

use super::atlas::{Atlas, AtlasError, AtlasFrame};
use super::layout::Layout;
use super::quad::PxRect;
use super::shadow;
use crate::assets::pipboy_art::{
    ArtClip, ArtColour, ArtLibrary, ArtManifestError, HUD_PLAYER_SET_CLIP_ID, hud_marker_clip_id,
};
use crate::rendering::svg_raster::MAX_RASTER_EDGE;

/// The scale of a clip drawn at the size it is authored at.
const AUTHORED_SCALE: f32 = 1.0;

/// How far the art's frame may differ from the clip's bounds, in stage pixels: the exporter
/// writes both rounded to the twentieth of a pixel the movie stores.
const SIZE_TOLERANCE: f32 = 0.01;

#[derive(Debug, thiserror::Error)]
pub enum HudArtError {
    #[error(transparent)]
    Manifest(#[from] ArtManifestError),
    #[error("the art manifest has no clip '{0}' for the HUD")]
    MissingClip(String),
    #[error("HUD art clip '{0}' is full-colour art, not the white mask art the HUD tints")]
    NotMask(String),
    #[error("HUD art frame '{path}' cannot be read: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("HUD art frame '{path}' is not valid SVG: {source}")]
    Parse { path: PathBuf, source: usvg::Error },
    #[error("HUD art frame '{path}' {reason}, so it is not white mask art")]
    NotWhite { path: PathBuf, reason: &'static str },
    #[error(
        "HUD art frame '{path}' is {width} x {height} stage pixels, not the {bounds:?} of its clip"
    )]
    SizeMismatch {
        path: PathBuf,
        width: f32,
        height: f32,
        bounds: [f32; 4],
    },
    #[error("the HUD art cannot be drawn at {scale} pixels per stage pixel: {source}")]
    Rasterise { scale: f32, source: AtlasError },
}

/// Which state a location marker shows; the installer exports the discovered frame first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Discovery {
    Discovered,
    Undiscovered,
}

/// One frame of a HUD clip, as [`HudArt`] resolved it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArtFrame {
    clip: usize,
    frame: usize,
}

struct Clip {
    /// The symbol-local bounds as authored.
    bounds: [f32; 4],
    /// Stage pixels the clip is drawn at per authored pixel.
    scale: f32,
    frames: Vec<usvg::Tree>,
    /// How far below the registration point each frame's art ends, in authored pixels.
    art_bottoms: Vec<f32>,
    /// The atlas slot of the first frame; the frames follow it in order.
    first_slot: usize,
}

/// The HUD's clips and the atlas they are drawn from.
pub struct HudArt {
    clips: Vec<Clip>,
    by_id: HashMap<String, usize>,
    atlas: Option<Atlas>,
    /// Counts the atlases built, so the GPU copy knows when to upload.
    generation: u64,
}

impl HudArt {
    /// Reads and parses the player's marker clip, drawn at its authored size, and the compass clip
    /// of every one of `marker_types`, drawn with their bounds `marker_height` stage pixels tall;
    /// any of them missing or not white mask art stops the start.
    pub fn load(
        library: &ArtLibrary,
        marker_types: impl IntoIterator<Item = u16>,
        marker_height: f32,
    ) -> Result<Self, HudArtError> {
        let marker_types: BTreeSet<u16> = marker_types.into_iter().collect();
        library.require_hud_marker_clips(marker_types.iter().copied())?;
        let ids = std::iter::once(HUD_PLAYER_SET_CLIP_ID.to_owned())
            .chain(marker_types.into_iter().map(hud_marker_clip_id));
        let mut art = Self {
            clips: Vec::new(),
            by_id: HashMap::new(),
            atlas: None,
            generation: 0,
        };
        let mut slots = 0;
        for id in ids {
            let clip = library
                .clip(&id)
                .ok_or_else(|| HudArtError::MissingClip(id.clone()))?;
            // The manifest refuses clips whose bounds have no height.
            let [_, y_min, _, y_max] = clip.bounds;
            let scale = if id == HUD_PLAYER_SET_CLIP_ID {
                AUTHORED_SCALE
            } else {
                marker_height / (y_max - y_min)
            };
            let frames = load_frames(library, clip)?;
            let art_bottoms = frames
                .iter()
                .map(|tree| art_bottom(tree, clip.bounds))
                .collect();
            art.clips.push(Clip {
                bounds: clip.bounds,
                scale,
                first_slot: slots,
                frames,
                art_bottoms,
            });
            slots += clip.frames.len();
            art.by_id.insert(id, art.clips.len() - 1);
        }
        Ok(art)
    }

    /// Frame `frame` (0-based) of the clip `id`; `None` when the HUD did not load the clip or the
    /// clip has fewer frames.
    pub fn frame(&self, id: &str, frame: usize) -> Option<ArtFrame> {
        let clip = *self.by_id.get(id)?;
        (frame < self.clips[clip].frames.len()).then_some(ArtFrame { clip, frame })
    }

    /// The number of frames of the clip `id`, if the HUD loaded it.
    pub fn frame_count(&self, id: &str) -> Option<usize> {
        self.by_id
            .get(id)
            .map(|&clip| self.clips[clip].frames.len())
    }

    /// The compass frame of a map marker of `marker_type` in the state `discovery`; a marker with
    /// one frame shows it in either state.
    pub fn marker(&self, marker_type: u16, discovery: Discovery) -> Option<ArtFrame> {
        let id = hud_marker_clip_id(marker_type);
        let frame = match discovery {
            Discovery::Discovered => 0,
            Discovery::Undiscovered => usize::from(self.frame_count(&id)? > 1),
        };
        self.frame(&id, frame)
    }

    /// The symbol-local bounds of the clip of `frame` as drawn, in stage pixels.
    #[cfg(test)]
    pub fn bounds(&self, frame: ArtFrame) -> [f32; 4] {
        self.clips[frame.clip].drawn_bounds()
    }

    /// How far below the registration point the art of `frame` ends as drawn, in stage pixels:
    /// the bottom of what it paints, which may lie above the bottom of its clip's bounds.
    pub fn art_bottom(&self, frame: ArtFrame) -> f32 {
        let clip = &self.clips[frame.clip];
        clip.art_bottoms[frame.frame] * clip.scale
    }

    /// Rasterises every frame at `scale` framebuffer pixels per stage pixel unless the atlas is
    /// already at that scale. The art the HUD needs cannot be drawn at a scale it fails at, so
    /// the failure is the caller's error to end the game with.
    pub fn prepare(&mut self, scale: f32) -> Result<(), HudArtError> {
        if self
            .atlas
            .as_ref()
            .is_some_and(|atlas| atlas.scale.to_bits() == scale.to_bits())
        {
            return Ok(());
        }
        let frames: Vec<AtlasFrame<'_>> = self
            .clips
            .iter()
            .flat_map(|clip| {
                clip.frames.iter().map(|tree| AtlasFrame {
                    tree,
                    bounds: clip.drawn_bounds(),
                })
            })
            .collect();
        let atlas = Atlas::rasterise(&frames, scale, MAX_RASTER_EDGE)
            .map_err(|source| HudArtError::Rasterise { scale, source })?;
        self.atlas = Some(atlas);
        self.generation += 1;
        Ok(())
    }

    /// The atlas the frames are drawn from and how many atlases were built before it; `None`
    /// before the first [`Self::prepare`].
    pub fn atlas(&self) -> Option<(&Atlas, u64)> {
        self.atlas.as_ref().map(|atlas| (atlas, self.generation))
    }
}

impl Clip {
    fn drawn_bounds(&self) -> [f32; 4] {
        self.bounds.map(|edge| edge * self.scale)
    }
}

/// The symbol-local y (authored pixels) where what `tree` paints ends; the bottom of `bounds`
/// for a frame that paints nothing (its box is empty, though the viewBox may still wrap it in a
/// group). The tree spans `bounds` one to one, as [`load_frames`]
/// checks.
fn art_bottom(tree: &usvg::Tree, bounds: [f32; 4]) -> f32 {
    let [_, y_min, _, y_max] = bounds;
    let painted = tree.root().abs_stroke_bounding_box();
    if painted.width() > 0.0 || painted.height() > 0.0 {
        y_min + painted.bottom()
    } else {
        y_max
    }
}

fn load_frames(library: &ArtLibrary, clip: &ArtClip) -> Result<Vec<usvg::Tree>, HudArtError> {
    if clip.colour != ArtColour::Mask {
        return Err(HudArtError::NotMask(clip.id.clone()));
    }
    let [x_min, y_min, x_max, y_max] = clip.bounds;
    (0..clip.frames.len())
        .map(|index| {
            let path = library.frame_path(clip, index);
            let svg = std::fs::read(&path).map_err(|source| HudArtError::Read {
                path: path.clone(),
                source,
            })?;
            let tree =
                usvg::Tree::from_data(&svg, &usvg::Options::default()).map_err(|source| {
                    HudArtError::Parse {
                        path: path.clone(),
                        source,
                    }
                })?;
            let (width, height) = (tree.size().width(), tree.size().height());
            if (width - (x_max - x_min)).abs() > SIZE_TOLERANCE
                || (height - (y_max - y_min)).abs() > SIZE_TOLERANCE
            {
                return Err(HudArtError::SizeMismatch {
                    path,
                    width,
                    height,
                    bounds: clip.bounds,
                });
            }
            paints_only_white(tree.root()).map_err(|reason| HudArtError::NotWhite {
                path: path.clone(),
                reason,
            })?;
            Ok(tree)
        })
        .collect()
}

/// Whether everything `group` draws is plain white, so its coverage is all the HUD needs.
fn paints_only_white(group: &usvg::Group) -> Result<(), &'static str> {
    if !group.filters().is_empty() {
        return Err("is filtered");
    }
    let white = usvg::Paint::Color(usvg::Color::white());
    for node in group.children() {
        match node {
            usvg::Node::Group(group) => paints_only_white(group)?,
            usvg::Node::Path(path) => {
                let fill = path.fill().map(usvg::Fill::paint);
                let stroke = path.stroke().map(usvg::Stroke::paint);
                if fill.into_iter().chain(stroke).any(|paint| *paint != white) {
                    return Err("paints in something other than plain white");
                }
            }
            usvg::Node::Image(_) => return Err("holds an image"),
            usvg::Node::Text(_) => return Err("holds text"),
        }
    }
    Ok(())
}

/// A corner of a textured HUD quad.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ArtVertex {
    /// Clip-space position (x, y in [-1, 1], y up).
    pub pos: [f32; 2],
    /// Atlas coordinates, 0 to 1 across the texture.
    pub uv: [f32; 2],
    /// The opacity of the art, multiplied by its coverage and the HUD opacity.
    pub alpha: f32,
    /// The factor on the display bytes of the HUD colour (not on its linear light), each channel
    /// limited at the byte range: 1 for the HUD colour, 0 for black (a shadow).
    pub colour_weight: f32,
}

const SHADOW: f32 = 0.0;

impl ArtVertex {
    pub fn desc() -> wgpu::VertexBufferLayout<'static> {
        const ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
            0 => Float32x2, 1 => Float32x2, 2 => Float32, 3 => Float32
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<ArtVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRS,
        }
    }
}

/// `quad` and its atlas coordinates `uv` (`[left, top, right, bottom]`) cut down to the part
/// inside `clip`; `None` when nothing of it is inside.
pub fn crop(quad: PxRect, uv: [f32; 4], clip: PxRect) -> Option<(PxRect, [f32; 4])> {
    let left = quad.x.max(clip.x);
    let top = quad.y.max(clip.y);
    let right = (quad.x + quad.w).min(clip.x + clip.w);
    let bottom = (quad.y + quad.h).min(clip.y + clip.h);
    if right <= left || bottom <= top {
        return None;
    }
    let u = |x: f32| uv[0] + (x - quad.x) / quad.w * (uv[2] - uv[0]);
    let v = |y: f32| uv[1] + (y - quad.y) / quad.h * (uv[3] - uv[1]);
    Some((
        PxRect {
            x: left,
            y: top,
            w: right - left,
            h: bottom - top,
        },
        [u(left), v(top), u(right), v(bottom)],
    ))
}

/// Accumulates textured HUD quads into a retained vertex vector (cleared on creation, capacity
/// kept) from the atlas `art` holds at the layout's scale, each with its drop shadow.
/// [`Self::finish`] puts the shadows beneath the icons.
pub struct ArtBuilder<'a> {
    art: &'a HudArt,
    verts: &'a mut Vec<ArtVertex>,
    shadows: Vec<ArtVertex>,
    layout: &'a Layout,
    target: (u32, u32),
    /// The offset of a shadow down and to the right, in framebuffer pixels.
    shadow_offset: f32,
}

impl<'a> ArtBuilder<'a> {
    pub fn new(
        art: &'a HudArt,
        verts: &'a mut Vec<ArtVertex>,
        layout: &'a Layout,
        target: (u32, u32),
        shadow_offset: f32,
    ) -> Self {
        verts.clear();
        Self {
            art,
            verts,
            shadows: Vec::new(),
            layout,
            target,
            shadow_offset,
        }
    }

    /// Draws `frame` with its registration point at the stage point `at`, at the size it was
    /// rasterised at times `size` (the art grows or shrinks about its registration point; 1 is one
    /// texel per pixel; another size stretches the same texture quad, which the linear filter
    /// samples), and only what lies inside the framebuffer rectangle `clip`. Its top edge lies on
    /// a whole pixel row; horizontally it keeps the exact position, so art sliding along the
    /// compass strip moves smoothly (the linear filter blends it between pixel columns) the way
    /// the original places its icons at fractional pixels. Nothing is drawn while the atlas is not
    /// at the layout's scale.
    ///
    /// `alpha` is the opacity of the element, icon and shadow alike; `icon_brightness` is the
    /// factor on the display bytes of the icon's colour alone ([`ArtVertex::colour_weight`]), at
    /// the icon's full opacity, so a dimmed icon keeps its black shadow. The shadow is the icon
    /// swept to the shadow offset: copies of its quad moved by every pair of [`shadow::sweep_steps`], each cut
    /// at `clip` like the icon itself; an icon with nothing inside `clip` has no shadow either.
    /// The copies overlap, so each has the alpha ([`shadow::copy_alpha`]) at which all of them
    /// together give the shadow its alpha; along the edge of the swept shape, where fewer overlap,
    /// the shadow is lighter.
    pub fn frame(
        &mut self,
        frame: ArtFrame,
        at: (f32, f32),
        size: f32,
        alpha: f32,
        icon_brightness: f32,
        clip: PxRect,
    ) {
        let Some((atlas, _)) = self.art.atlas() else {
            return;
        };
        if atlas.scale.to_bits() != self.layout.scale().to_bits() || alpha <= 0.0 {
            return;
        }
        let entry = &self.art.clips[frame.clip];
        let slot = atlas.packing.slots[entry.first_slot + frame.frame];
        let [x_min, y_min, _, _] = entry.drawn_bounds();
        let (x, y) = self
            .layout
            .stage_point(at.0 + x_min * size, at.1 + y_min * size);
        let quad = PxRect {
            x,
            y: y.round(),
            w: slot.w as f32 * size,
            h: slot.h as f32 * size,
        };
        let (width, height) = (atlas.packing.size.0 as f32, atlas.packing.size.1 as f32);
        let uv = [
            slot.x as f32 / width,
            slot.y as f32 / height,
            (slot.x + slot.w) as f32 / width,
            (slot.y + slot.h) as f32 / height,
        ];
        let Some((icon, icon_uv)) = crop(quad, uv, clip) else {
            return;
        };
        push_quad(
            self.verts,
            icon.clip_edges(self.target),
            icon_uv,
            alpha,
            icon_brightness,
        );
        if self.shadow_offset <= 0.0 {
            return;
        }
        let across = shadow::sweep_steps(self.shadow_offset);
        let copies = across.clone().count().pow(2);
        let copy_alpha = shadow::copy_alpha(alpha * shadow::ALPHA, copies);
        for down in shadow::sweep_steps(self.shadow_offset) {
            for right in across.clone() {
                let moved = PxRect {
                    x: quad.x + right,
                    y: quad.y + down,
                    ..quad
                };
                if let Some((shadow, shadow_uv)) = crop(moved, uv, clip) {
                    push_quad(
                        &mut self.shadows,
                        shadow.clip_edges(self.target),
                        shadow_uv,
                        copy_alpha,
                        SHADOW,
                    );
                }
            }
        }
    }

    /// Puts the drop shadows beneath the icons, all of them before every icon so that a shadow
    /// never covers a neighbouring icon.
    pub fn finish(self) {
        let icons = self.verts.len();
        self.verts.extend_from_slice(&self.shadows);
        self.verts.rotate_left(icons);
    }
}

/// The two triangles of the quad with clip-space `[left, top, right, bottom]` and atlas
/// coordinates `uv`.
fn push_quad(
    verts: &mut Vec<ArtVertex>,
    [left, top, right, bottom]: [f32; 4],
    uv: [f32; 4],
    alpha: f32,
    colour_weight: f32,
) {
    let vertex = |x, y, u, v| ArtVertex {
        pos: [x, y],
        uv: [u, v],
        alpha,
        colour_weight,
    };
    let top_left = vertex(left, top, uv[0], uv[1]);
    let bottom_right = vertex(right, bottom, uv[2], uv[3]);
    verts.extend_from_slice(&[
        top_left,
        vertex(left, bottom, uv[0], uv[3]),
        bottom_right,
        top_left,
        bottom_right,
        vertex(right, top, uv[2], uv[1]),
    ]);
}

/// The quads of `verts` (as [`ArtBuilder`] writes them) in framebuffer pixels with their atlas
/// coordinates.
#[cfg(test)]
pub(crate) fn recorded_quads(verts: &[ArtVertex], fb: (u32, u32)) -> Vec<(PxRect, [f32; 4])> {
    verts
        .chunks(6)
        .map(|quad| {
            let to_px = |pos: [f32; 2]| {
                (
                    f32::midpoint(pos[0], 1.0) * fb.0 as f32,
                    f32::midpoint(-pos[1], 1.0) * fb.1 as f32,
                )
            };
            let (left, top) = to_px(quad[0].pos);
            let (right, bottom) = to_px(quad[2].pos);
            let rect = PxRect {
                x: left,
                y: top,
                w: right - left,
                h: bottom - top,
            };
            (
                rect,
                [quad[0].uv[0], quad[0].uv[1], quad[2].uv[0], quad[2].uv[1]],
            )
        })
        .collect()
}

/// An art library on disk holding the HUD clips the tests draw, for this and sibling modules.
#[cfg(test)]
pub(crate) mod test_support {
    use std::path::Path;

    use serde_json::{Value, json};

    use crate::assets::layout::{INTERFACE_DIR, PIPBOY_ART_MANIFEST_FILE, PIPBOY_DIR};
    use crate::assets::pipboy_art::{
        ArtLibrary, FixedArt, HUD_PLAYER_SET_CLIP_ID, MANIFEST_FORMAT, hud_marker_clip_id,
    };

    /// The bounds of every test clip: 20 x 10 stage pixels around the registration point.
    pub const BOUNDS: [f32; 4] = [-10.0, -6.0, 10.0, 4.0];
    /// The compass marker height that draws the test clips at their authored size.
    pub const MARKER_HEIGHT: f32 = 10.0;
    /// A marker type with a discovered and an undiscovered frame.
    pub const TWO_FRAME_TYPE: u16 = 3;
    /// A marker type with one frame.
    pub const ONE_FRAME_TYPE: u16 = 84;

    /// White art filling the left `left_width` stage pixels of [`BOUNDS`].
    pub fn svg(left_width: u32) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10" viewBox="-10 -6 20 10"><rect x="-10" y="-6" width="{left_width}" height="10" fill="white"/></svg>"#
        )
    }

    pub fn clip(id: &str, frames: &[&str]) -> Value {
        json!({
            "id": id, "source": "HUDMenu.swf", "colour": "mask", "fps": 30.0,
            "script": [], "bounds": BOUNDS, "frames": frames,
        })
    }

    /// The fixed clips, the player's marker, [`TWO_FRAME_TYPE`], [`ONE_FRAME_TYPE`] and `extra`,
    /// with the files `svgs` (name and text) written below the art folder.
    pub fn library(dir: &Path, extra: Vec<Value>, svgs: &[(&str, String)]) -> ArtLibrary {
        let root = dir.join(INTERFACE_DIR).join(PIPBOY_DIR);
        std::fs::create_dir_all(&root).unwrap();
        let standard = [
            ("full.svg", svg(20)),
            ("discovered.svg", svg(20)),
            ("undiscovered.svg", svg(10)),
        ];
        for (name, text) in standard.iter().cloned().chain(svgs.iter().cloned()) {
            std::fs::write(root.join(name), text).unwrap();
        }
        let mut clips: Vec<Value> = FixedArt::all()
            .map(|art| clip(&art.clip_id(), &["full.svg"]))
            .collect();
        clips.push(clip(HUD_PLAYER_SET_CLIP_ID, &["full.svg"]));
        clips.push(clip(
            &hud_marker_clip_id(TWO_FRAME_TYPE),
            &["discovered.svg", "undiscovered.svg"],
        ));
        clips.push(clip(&hud_marker_clip_id(ONE_FRAME_TYPE), &["full.svg"]));
        clips.extend(extra);
        let manifest = json!({ "format": MANIFEST_FORMAT, "clips": clips });
        std::fs::write(root.join(PIPBOY_ART_MANIFEST_FILE), manifest.to_string()).unwrap();
        ArtLibrary::load(dir).unwrap()
    }
}

#[cfg(test)]
#[allow(
    clippy::float_cmp,
    reason = "the fixture geometry stays on exactly representable values"
)]
mod tests {
    use serde_json::json;

    use super::test_support::{
        BOUNDS, MARKER_HEIGHT, ONE_FRAME_TYPE, TWO_FRAME_TYPE, clip, library, svg,
    };
    use super::*;

    const WHOLE: PxRect = PxRect {
        x: 0.0,
        y: 0.0,
        w: 4000.0,
        h: 4000.0,
    };

    fn load(extra: Vec<serde_json::Value>, svgs: &[(&str, String)]) -> Result<HudArt, HudArtError> {
        let dir = tempfile::tempdir().unwrap();
        let library = library(dir.path(), extra, svgs);
        HudArt::load(&library, [TWO_FRAME_TYPE, ONE_FRAME_TYPE], MARKER_HEIGHT)
    }

    fn art() -> HudArt {
        load(vec![], &[]).unwrap()
    }

    #[test]
    fn a_location_marker_shows_its_first_frame_discovered_and_its_second_undiscovered() {
        let art = art();
        let id = hud_marker_clip_id(TWO_FRAME_TYPE);
        assert_eq!(
            art.marker(TWO_FRAME_TYPE, Discovery::Discovered),
            art.frame(&id, 0)
        );
        assert_eq!(
            art.marker(TWO_FRAME_TYPE, Discovery::Undiscovered),
            art.frame(&id, 1)
        );
        assert_ne!(art.frame(&id, 0), art.frame(&id, 1));
    }

    #[test]
    fn a_marker_with_one_frame_shows_it_in_either_state() {
        let art = art();
        let only = art.frame(&hud_marker_clip_id(ONE_FRAME_TYPE), 0);
        assert!(only.is_some());
        assert_eq!(art.marker(ONE_FRAME_TYPE, Discovery::Discovered), only);
        assert_eq!(art.marker(ONE_FRAME_TYPE, Discovery::Undiscovered), only);
    }

    #[test]
    fn frames_past_the_end_and_clips_the_hud_did_not_load_resolve_to_nothing() {
        let art = art();
        assert_eq!(art.frame(&hud_marker_clip_id(TWO_FRAME_TYPE), 2), None);
        assert_eq!(art.frame("icon/caps", 0), None);
        assert_eq!(art.marker(40, Discovery::Discovered), None);
        assert!(art.frame(HUD_PLAYER_SET_CLIP_ID, 0).is_some());
    }

    #[test]
    fn a_marker_type_without_its_hud_clip_stops_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let library = library(dir.path(), vec![], &[]);
        let error = HudArt::load(&library, [TWO_FRAME_TYPE, 40, 7], MARKER_HEIGHT)
            .err()
            .expect("types 7 and 40 have no clip");
        assert!(
            matches!(
                &error,
                HudArtError::Manifest(ArtManifestError::MissingHudMarkerClips(missing))
                    if *missing == [7, 40]
            ),
            "{error}"
        );
    }

    /// A marker type the manifest of the fixture has no clip for, until a test adds one.
    const ODD_TYPE: u16 = 9;

    fn odd_id() -> String {
        hud_marker_clip_id(ODD_TYPE)
    }

    fn load_error(clip_json: serde_json::Value, svg_text: &str) -> HudArtError {
        let dir = tempfile::tempdir().unwrap();
        let library = library(
            dir.path(),
            vec![clip_json],
            &[("odd.svg", svg_text.to_owned())],
        );
        HudArt::load(&library, [ODD_TYPE], MARKER_HEIGHT)
            .err()
            .expect("the clip is refused")
    }

    #[test]
    fn full_colour_art_is_refused() {
        let mut full = clip(&odd_id(), &["odd.svg"]);
        full["colour"] = json!("full");
        let error = load_error(full, &svg(20));
        assert!(
            matches!(&error, HudArtError::NotMask(id) if *id == odd_id()),
            "{error}"
        );
    }

    #[test]
    fn art_in_a_colour_other_than_white_is_refused() {
        let green = svg(20).replace("fill=\"white\"", "fill=\"#00ff00\"");
        let error = load_error(clip(&odd_id(), &["odd.svg"]), &green);
        assert!(matches!(error, HudArtError::NotWhite { .. }), "{error}");
    }

    #[test]
    fn art_whose_frame_is_not_its_bounds_is_refused() {
        let wide = svg(20).replace("width=\"20\" height=\"10\"", "width=\"30\" height=\"10\"");
        let error = load_error(clip(&odd_id(), &["odd.svg"]), &wide);
        assert!(matches!(error, HudArtError::SizeMismatch { .. }), "{error}");
    }

    #[test]
    fn a_frame_that_is_not_svg_is_refused_naming_its_file() {
        let error = load_error(clip(&odd_id(), &["odd.svg"]), "not svg");
        assert!(matches!(error, HudArtError::Parse { .. }), "{error}");
        assert!(error.to_string().contains("odd.svg"), "{error}");
    }

    fn quads(
        art: &HudArt,
        fb: (u32, u32),
        frame: ArtFrame,
        at: (f32, f32),
        clip: PxRect,
    ) -> Vec<(PxRect, [f32; 4])> {
        let layout = Layout::hud_stage(fb);
        let mut verts = Vec::new();
        let mut builder = ArtBuilder::new(art, &mut verts, &layout, fb, 0.0);
        builder.frame(frame, at, 1.0, 1.0, 1.0, clip);
        recorded_quads(&verts, fb)
    }

    fn assert_rect(actual: PxRect, expected: [f32; 4]) {
        let actual = [actual.x, actual.y, actual.w, actual.h];
        for (a, e) in actual.into_iter().zip(expected) {
            assert!((a - e).abs() < 1e-3, "{actual:?} vs {expected:?}");
        }
    }

    #[test]
    fn at_1280_by_720_a_frame_covers_its_bounds_around_the_registration_point_texel_for_pixel() {
        let mut art = art();
        art.prepare(1.0).unwrap();
        let frame = art.frame(HUD_PLAYER_SET_CLIP_ID, 0).unwrap();
        let drawn = quads(&art, (1280, 720), frame, (640.0, 360.0), WHOLE);
        assert_eq!(drawn.len(), 1);
        let (rect, uv) = drawn[0];
        assert_rect(rect, [630.0, 354.0, 20.0, 10.0]);
        let (atlas, _) = art.atlas().unwrap();
        let size = atlas.packing.size;
        assert_eq!((uv[2] - uv[0]) * size.0 as f32, 20.0);
        assert_eq!((uv[3] - uv[1]) * size.1 as f32, 10.0);
    }

    #[test]
    fn at_1920_by_1080_the_frame_is_one_and_a_half_times_larger() {
        let mut art = art();
        art.prepare(1.5).unwrap();
        let frame = art.frame(HUD_PLAYER_SET_CLIP_ID, 0).unwrap();
        let drawn = quads(&art, (1920, 1080), frame, (640.0, 360.0), WHOLE);
        let (rect, uv) = drawn[0];
        assert_rect(rect, [945.0, 531.0, 30.0, 15.0]);
        let (atlas, _) = art.atlas().unwrap();
        assert_eq!((uv[2] - uv[0]) * atlas.packing.size.0 as f32, 30.0);
    }

    #[test]
    fn a_frame_moves_sideways_by_fractions_of_a_pixel_but_keeps_its_top_on_a_pixel_row() {
        let mut art = art();
        art.prepare(1.5).unwrap();
        let frame = art.frame(HUD_PLAYER_SET_CLIP_ID, 0).unwrap();
        let drawn = quads(&art, (1920, 1080), frame, (640.3, 360.3), WHOLE);
        assert_rect(drawn[0].0, [945.45, 531.0, 30.0, 15.0]);
    }

    /// The fixture's two-frame marker and the markers of `extra_types`, whose clips `extra` adds.
    fn load_with_height(
        marker_height: f32,
        svgs: &[(&str, String)],
        extra: Vec<serde_json::Value>,
        extra_types: &[u16],
    ) -> HudArt {
        let dir = tempfile::tempdir().unwrap();
        let library = library(dir.path(), extra, svgs);
        let types = std::iter::once(TWO_FRAME_TYPE).chain(extra_types.iter().copied());
        HudArt::load(&library, types, marker_height).unwrap()
    }

    #[test]
    fn marker_clips_are_rasterised_and_drawn_with_their_bounds_at_the_marker_height() {
        let mut art = load_with_height(20.0, &[], vec![], &[]);
        art.prepare(1.0).unwrap();
        let frame = art.marker(TWO_FRAME_TYPE, Discovery::Undiscovered).unwrap();
        assert_eq!(art.bounds(frame), [-20.0, -12.0, 20.0, 8.0]);
        let drawn = quads(&art, (1280, 720), frame, (640.0, 360.0), WHOLE);
        assert_rect(drawn[0].0, [620.0, 348.0, 40.0, 20.0]);
        let (atlas, _) = art.atlas().unwrap();
        let texels = (drawn[0].1[2] - drawn[0].1[0]) * atlas.packing.size.0 as f32;
        assert_eq!(texels, 40.0);
    }

    #[test]
    fn the_player_set_clip_is_drawn_at_its_authored_size_whatever_the_marker_height() {
        let mut art = load_with_height(20.0, &[], vec![], &[]);
        art.prepare(1.0).unwrap();
        let frame = art.frame(HUD_PLAYER_SET_CLIP_ID, 0).unwrap();
        assert_eq!(art.bounds(frame), BOUNDS);
        let drawn = quads(&art, (1280, 720), frame, (640.0, 360.0), WHOLE);
        assert_rect(drawn[0].0, [630.0, 354.0, 20.0, 10.0]);
    }

    #[test]
    fn a_frame_drawn_at_another_size_grows_about_its_registration_point() {
        let mut art = art();
        art.prepare(1.0).unwrap();
        let frame = art.frame(HUD_PLAYER_SET_CLIP_ID, 0).unwrap();
        let layout = Layout::hud_stage((1280, 720));
        let mut verts = Vec::new();
        let mut builder = ArtBuilder::new(&art, &mut verts, &layout, (1280, 720), 0.0);
        builder.frame(frame, (640.0, 360.0), 0.5, 1.0, 1.0, WHOLE);
        let drawn = recorded_quads(&verts, (1280, 720));
        assert_rect(drawn[0].0, [635.0, 357.0, 10.0, 5.0]);
        let full = {
            let mut verts = Vec::new();
            let mut builder = ArtBuilder::new(&art, &mut verts, &layout, (1280, 720), 0.0);
            builder.frame(frame, (640.0, 360.0), 1.0, 1.0, 1.0, WHOLE);
            recorded_quads(&verts, (1280, 720))
        };
        assert_eq!(drawn[0].1, full[0].1, "the same texels, only smaller");
    }

    /// White art from the top of the test bounds down to `bottom`.
    fn svg_down_to(bottom: f32) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10" viewBox="-10 -6 20 10"><rect x="-6" y="-6" width="12" height="{}" fill="white"/></svg>"#,
            bottom + 6.0
        )
    }

    const SHORT_TYPE: u16 = 10;

    #[test]
    fn the_art_bottom_is_where_the_painted_art_ends_scaled_like_the_clip() {
        let empty = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10" viewBox="-10 -6 20 10"></svg>"#;
        let svgs = [
            ("short.svg", svg_down_to(1.5)),
            ("empty.svg", empty.to_owned()),
        ];
        let art = load_with_height(
            20.0,
            &svgs,
            vec![clip(
                &hud_marker_clip_id(SHORT_TYPE),
                &["short.svg", "empty.svg"],
            )],
            &[SHORT_TYPE],
        );
        let near = |actual: f32, expected: f32| (actual - expected).abs() < 1e-4;
        let short_id = hud_marker_clip_id(SHORT_TYPE);
        let short = art.frame(&short_id, 0).unwrap();
        assert!(
            near(art.art_bottom(short), 3.0),
            "{}",
            art.art_bottom(short)
        );
        let blank = art.frame(&short_id, 1).unwrap();
        assert!(
            near(art.art_bottom(blank), 8.0),
            "{}",
            art.art_bottom(blank)
        );
        let marker = art.marker(TWO_FRAME_TYPE, Discovery::Discovered).unwrap();
        assert!(
            near(art.art_bottom(marker), 8.0),
            "{}",
            art.art_bottom(marker)
        );
    }

    #[test]
    fn nothing_is_drawn_from_an_atlas_of_another_scale() {
        let mut art = art();
        let frame = art.frame(HUD_PLAYER_SET_CLIP_ID, 0).unwrap();
        assert_eq!(quads(&art, (1280, 720), frame, (640.0, 360.0), WHOLE), []);
        art.prepare(1.5).unwrap();
        assert_eq!(quads(&art, (1280, 720), frame, (640.0, 360.0), WHOLE), []);
    }

    #[test]
    fn a_new_scale_rasterises_the_atlas_again_and_the_same_scale_keeps_it() {
        let mut art = art();
        assert!(art.atlas().is_none());
        art.prepare(1.0).unwrap();
        let (atlas, first) = art.atlas().unwrap();
        assert_eq!(atlas.scale, 1.0);
        let small = atlas.packing.slots[0];
        art.prepare(1.0).unwrap();
        assert_eq!(art.atlas().unwrap().1, first);
        art.prepare(2.0).unwrap();
        let (atlas, second) = art.atlas().unwrap();
        assert!(second > first);
        assert_eq!(atlas.scale, 2.0);
        let large = atlas.packing.slots[0];
        assert_eq!((large.w, large.h), (small.w * 2, small.h * 2));
    }

    #[test]
    fn a_scale_the_art_cannot_be_rasterised_at_is_an_error_naming_it() {
        let mut art = art();
        art.prepare(1.0).unwrap();
        let error = art.prepare(10_000.0).unwrap_err();
        assert!(
            matches!(error, HudArtError::Rasterise { scale, source: AtlasError::Full { .. } } if scale == 10_000.0),
            "{error}"
        );
        assert!(error.to_string().contains("10000"), "{error}");
    }

    #[test]
    fn every_frame_gets_its_own_slot_holding_its_own_coverage() {
        let mut art = art();
        art.prepare(1.0).unwrap();
        let (atlas, _) = art.atlas().unwrap();
        let id = hud_marker_clip_id(TWO_FRAME_TYPE);
        let covered = |frame: usize| {
            let entry = &art.clips[art.frame(&id, frame).unwrap().clip];
            let slot = atlas.packing.slots[entry.first_slot + frame];
            let width = atlas.packing.size.0;
            (slot.y..slot.y + slot.h)
                .flat_map(|y| (slot.x..slot.x + slot.w).map(move |x| (y * width + x) as usize))
                .filter(|&texel| atlas.coverage[texel] == 255)
                .count()
        };
        assert_eq!(covered(0), 200);
        assert_eq!(covered(1), 100);
    }

    const UV: [f32; 4] = [0.25, 0.5, 0.75, 1.0];
    const QUAD: PxRect = PxRect {
        x: 100.0,
        y: 50.0,
        w: 20.0,
        h: 10.0,
    };

    #[test]
    fn a_quad_inside_the_clip_rectangle_is_kept_whole() {
        let (rect, uv) = crop(QUAD, UV, WHOLE).unwrap();
        assert_eq!(rect, QUAD);
        assert_eq!(uv, UV);
    }

    #[test]
    fn a_quad_across_the_clip_rectangle_keeps_the_part_inside_with_its_atlas_coordinates() {
        let clip = PxRect {
            x: 110.0,
            y: 0.0,
            w: 100.0,
            h: 55.0,
        };
        let (rect, uv) = crop(QUAD, UV, clip).unwrap();
        assert_eq!(
            rect,
            PxRect {
                x: 110.0,
                y: 50.0,
                w: 10.0,
                h: 5.0
            }
        );
        assert_eq!(uv, [0.5, 0.5, 0.75, 0.75]);
    }

    #[test]
    fn a_quad_outside_the_clip_rectangle_or_only_touching_it_is_dropped() {
        let beside = PxRect {
            x: 120.0,
            y: 50.0,
            w: 30.0,
            h: 10.0,
        };
        let far = PxRect {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        };
        assert_eq!(crop(QUAD, UV, beside), None);
        assert_eq!(crop(QUAD, UV, far), None);
    }

    #[test]
    fn the_builder_crops_a_frame_to_the_clip_rectangle() {
        let mut art = art();
        art.prepare(1.0).unwrap();
        let frame = art.frame(HUD_PLAYER_SET_CLIP_ID, 0).unwrap();
        let left_half = PxRect {
            x: 0.0,
            y: 0.0,
            w: 640.0,
            h: 720.0,
        };
        let drawn = quads(&art, (1280, 720), frame, (640.0, 360.0), left_half);
        assert_rect(drawn[0].0, [630.0, 354.0, 10.0, 10.0]);
        let right_of = PxRect {
            x: 651.0,
            ..left_half
        };
        assert_eq!(
            quads(&art, (1280, 720), frame, (640.0, 360.0), right_of),
            []
        );
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installed database and art manifest"]
    fn every_installed_map_marker_type_has_its_compass_clip_with_both_states() {
        use crate::assets::db::DbClient;
        use crate::assets::layout::{ASSETS_DIR, data_dir};
        use crate::assets::pipboy_catalog::load_pipboy_catalog;
        let install = std::env::var(crate::assets::INSTALL_DIR_VAR).expect("OPENFO4_INSTALL_DIR");
        let root = format!("{install}/{ASSETS_DIR}");
        let db = DbClient::new(&format!("{}/data.db", data_dir(&root))).unwrap();
        let catalog = load_pipboy_catalog(&db).unwrap();
        let map = catalog.world_map.expect("the Commonwealth map");
        let types: BTreeSet<u16> = map
            .markers
            .iter()
            .map(|marker| marker.marker_type)
            .collect();
        let library = ArtLibrary::load(std::path::Path::new(&root)).unwrap();
        let marker_height = crate::rendering::hud::CompassMarkerSettings::original().height();
        let mut art = HudArt::load(&library, types.iter().copied(), marker_height).unwrap();
        println!("{} marker types: {types:?}", types.len());
        for &marker_type in &types {
            let id = hud_marker_clip_id(marker_type);
            assert_eq!(art.frame_count(&id), Some(2), "{id}");
            let clip = library.clip(&id).unwrap();
            let discovered = std::fs::read(library.frame_path(clip, 0)).unwrap();
            let undiscovered = std::fs::read(library.frame_path(clip, 1)).unwrap();
            assert_ne!(discovered, undiscovered, "{id}: both states look the same");
        }
        assert_eq!(art.frame_count(HUD_PLAYER_SET_CLIP_ID), Some(1));
        for scale in [1.0, 1.25, 1.5, 2.0] {
            art.prepare(scale).unwrap();
            let (atlas, _) = art.atlas().expect("the installed art fits an atlas");
            println!("scale {scale}: atlas {:?}", atlas.packing.size);
        }
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installed art manifest"]
    fn every_installed_marker_clip_rasters_at_the_marker_height_and_the_player_s_at_its_own_times_the_scale()
     {
        let install = std::env::var(crate::assets::INSTALL_DIR_VAR).expect("OPENFO4_INSTALL_DIR");
        let root = format!("{install}/{}", crate::assets::layout::ASSETS_DIR);
        let library = ArtLibrary::load(std::path::Path::new(&root)).unwrap();
        let types: Vec<u16> = (0..=u16::MAX)
            .filter(|&marker_type| library.clip(&hud_marker_clip_id(marker_type)).is_some())
            .collect();
        let marker_height = crate::rendering::hud::CompassMarkerSettings::original().height();
        let mut art = HudArt::load(&library, types.iter().copied(), marker_height).unwrap();
        let mut ids = vec![String::new(); art.clips.len()];
        for (id, &clip) in &art.by_id {
            ids[clip].clone_from(id);
        }
        println!("{} marker clips and the player's", types.len());
        for scale in [1.0, 1.125, 1.25, 1.5, 2.0] {
            art.prepare(scale).unwrap();
            let (atlas, _) = art.atlas().unwrap();
            let rows_at = |height: f32| (f64::from(height) * f64::from(scale)).ceil() as u32;
            let off: Vec<(&str, u32)> = art
                .clips
                .iter()
                .enumerate()
                .flat_map(|(index, clip)| {
                    let height = if ids[index] == HUD_PLAYER_SET_CLIP_ID {
                        clip.bounds[3] - clip.bounds[1]
                    } else {
                        marker_height
                    };
                    std::iter::repeat_n((ids[index].as_str(), rows_at(height)), clip.frames.len())
                })
                .zip(atlas.packing.slots.iter().map(|slot| slot.h))
                .filter(|&((_, expected), rows)| rows != expected)
                .map(|((id, _), rows)| (id, rows))
                .collect();
            assert_eq!(off, [], "clips off their rows at scale {scale}");
        }
    }

    fn drawn_with_shadow(offset: f32, alpha: f32) -> Vec<ArtVertex> {
        let mut art = art();
        art.prepare(1.0).unwrap();
        let frame = art.frame(HUD_PLAYER_SET_CLIP_ID, 0).unwrap();
        let layout = Layout::hud_stage((1280, 720));
        let mut verts = Vec::new();
        let mut builder = ArtBuilder::new(&art, &mut verts, &layout, (1280, 720), offset);
        builder.frame(frame, (640.0, 360.0), 1.0, alpha, 1.0, WHOLE);
        builder.frame(frame, (700.0, 360.0), 1.0, alpha, 1.0, WHOLE);
        builder.finish();
        verts
    }

    /// The offsets of the shadow copies [`drawn_with_shadow`] and [`drawn_clipped`] sweep with
    /// their offset of 2 pixels, rows first: every pair of the sweep's steps.
    fn swept_offsets() -> Vec<(f32, f32)> {
        let steps: Vec<f32> = shadow::sweep_steps(SHADOW_OFFSET).collect();
        steps
            .iter()
            .flat_map(|&down| steps.iter().map(move |&right| (right, down)))
            .collect()
    }

    #[test]
    fn every_shadow_is_drawn_before_every_icon_and_is_the_icon_swept_down_and_right_in_black() {
        let verts = drawn_with_shadow(SHADOW_OFFSET, 0.5);
        let copies = swept_offsets();
        let quads = recorded_quads(&verts, (1280, 720));
        assert_eq!(quads.len(), 2 * copies.len() + 2);
        let (shadows, icons) = quads.split_at(2 * copies.len());
        let (shadow_verts, icon_verts) = verts.split_at(shadows.len() * 6);
        assert!(
            shadow_verts
                .iter()
                .all(|vertex| vertex.colour_weight == 0.0)
        );
        assert!(icon_verts.iter().all(|vertex| vertex.colour_weight == 1.0));
        for (icon, icon_copies) in icons.iter().zip(shadows.chunks(copies.len())) {
            for (&(right, down), (copy, uv)) in copies.iter().zip(icon_copies) {
                assert_rect(
                    *copy,
                    [icon.0.x + right, icon.0.y + down, icon.0.w, icon.0.h],
                );
                assert_eq!(*uv, icon.1);
            }
        }
    }

    #[test]
    fn the_overlapping_shadow_copies_stack_to_the_alpha_of_the_icon_and_no_more() {
        let copies = swept_offsets().len();
        for alpha in [1.0_f32, 0.5, 0.4] {
            let verts = drawn_with_shadow(2.0, alpha);
            let (shadows, _) = verts.split_at(verts.len() - 12);
            for vertex in shadows {
                let stacked = 1.0 - (1.0 - vertex.alpha).powi(copies as i32);
                assert!(
                    (stacked - alpha).abs() < 1e-6,
                    "{alpha}: {copies} copies give {stacked}"
                );
            }
        }
    }

    #[test]
    fn without_an_offset_there_is_no_shadow() {
        assert_eq!(drawn_with_shadow(0.0, 1.0).len(), 12);
    }

    /// What one frame at the stage centre draws against a clip with a [`SHADOW_OFFSET`] shadow:
    /// the quads of the shadow's copies and of the icon with their atlas coordinates (no copy and
    /// `None` for a part not drawn) and all vertices.
    struct Drawn {
        shadows: Vec<(PxRect, [f32; 4])>,
        icon: Option<(PxRect, [f32; 4])>,
        verts: Vec<ArtVertex>,
    }

    const SHADOW_OFFSET: f32 = 2.0;

    fn drawn_clipped(icon_brightness: f32, clip: PxRect) -> Drawn {
        let mut art = art();
        art.prepare(1.0).unwrap();
        let frame = art.frame(HUD_PLAYER_SET_CLIP_ID, 0).unwrap();
        let layout = Layout::hud_stage((1280, 720));
        let mut verts = Vec::new();
        let mut builder = ArtBuilder::new(&art, &mut verts, &layout, (1280, 720), SHADOW_OFFSET);
        builder.frame(frame, (640.0, 360.0), 1.0, 1.0, icon_brightness, clip);
        builder.finish();
        let quads = recorded_quads(&verts, (1280, 720));
        let (shadows, icon) = match quads.split_last() {
            None => (Vec::new(), None),
            Some((icon, shadows)) => (shadows.to_vec(), Some(*icon)),
        };
        Drawn {
            shadows,
            icon,
            verts,
        }
    }

    fn clip_right_of(x: f32) -> PxRect {
        PxRect {
            x: 0.0,
            y: 0.0,
            w: x,
            h: 720.0,
        }
    }

    #[test]
    fn a_frame_across_the_clip_edge_ends_at_it_with_the_atlas_coordinates_of_what_is_left() {
        let whole = drawn_clipped(1.0, WHOLE).icon.unwrap();
        let edge = whole.0.x + whole.0.w / 4.0;
        let (rect, uv) = drawn_clipped(1.0, clip_right_of(edge)).icon.unwrap();
        assert_rect(rect, [whole.0.x, whole.0.y, edge - whole.0.x, whole.0.h]);
        let kept_uv = whole.1[0] + (whole.1[2] - whole.1[0]) / 4.0;
        assert!((uv[2] - kept_uv).abs() < 1e-6, "{uv:?}");
        assert_eq!([uv[0], uv[1], uv[3]], [whole.1[0], whole.1[1], whole.1[3]]);
    }

    #[test]
    fn a_frame_wholly_beyond_the_clip_edge_draws_neither_icon_nor_shadow() {
        let whole = drawn_clipped(1.0, WHOLE).icon.unwrap().0;
        let drawn = drawn_clipped(1.0, clip_right_of(whole.x - 1.0));
        assert_eq!((drawn.icon, drawn.shadows), (None, Vec::new()));
        assert_eq!(drawn.verts, []);
    }

    #[test]
    fn every_shadow_copy_is_cut_at_the_clip_edge_like_the_icon() {
        let whole = drawn_clipped(1.0, WHOLE);
        let icon = whole.icon.unwrap().0;
        let edge = icon.x + icon.w - 1.0;
        let cut = drawn_clipped(1.0, clip_right_of(edge)).shadows;
        assert_eq!(cut.len(), swept_offsets().len());
        for ((shadow, shadow_uv), (uncut, uncut_uv)) in cut.into_iter().zip(whole.shadows) {
            assert_rect(shadow, [uncut.x, uncut.y, edge - uncut.x, uncut.h]);
            let kept = (edge - uncut.x) / uncut.w;
            let expected_uv = uncut_uv[0] + (uncut_uv[2] - uncut_uv[0]) * kept;
            assert!((shadow_uv[2] - expected_uv).abs() < 1e-6, "{shadow_uv:?}");
        }
    }

    #[test]
    fn the_brightness_is_a_colour_factor_on_the_icon_alone_and_the_shadow_stays_black_at_the_alpha_of_the_element()
     {
        for brightness in [0.4, 1.0, 1.1] {
            let verts = drawn_clipped(brightness, WHOLE).verts;
            let (shadows, icons) = verts.split_at(verts.len() - 6);
            assert!(
                icons
                    .iter()
                    .all(|v| v.colour_weight == brightness && v.alpha == 1.0),
                "{brightness}"
            );
            assert!(
                shadows
                    .iter()
                    .all(|v| v.colour_weight == 0.0 && v.alpha == shadow::ALPHA),
                "{brightness}"
            );
        }
    }

    fn drawn_at_size(size: f32, clip: PxRect) -> Drawn {
        let mut art = art();
        art.prepare(1.0).unwrap();
        let frame = art.frame(HUD_PLAYER_SET_CLIP_ID, 0).unwrap();
        let layout = Layout::hud_stage((1280, 720));
        let mut verts = Vec::new();
        let mut builder = ArtBuilder::new(&art, &mut verts, &layout, (1280, 720), SHADOW_OFFSET);
        builder.frame(frame, (640.0, 360.0), size, 1.0, 1.0, clip);
        builder.finish();
        let quads = recorded_quads(&verts, (1280, 720));
        let (icon, shadows) = quads.split_last().unwrap();
        Drawn {
            shadows: shadows.to_vec(),
            icon: Some(*icon),
            verts,
        }
    }

    #[test]
    fn the_shadow_of_a_scaled_icon_follows_the_scaled_shape_and_is_cut_at_the_clip_edge() {
        let whole = drawn_at_size(1.0, WHOLE);
        let big = drawn_at_size(1.4, WHOLE);
        let (small_icon, big_icon) = (whole.icon.unwrap().0, big.icon.unwrap().0);
        assert!((big_icon.w - small_icon.w * 1.4).abs() < 1e-3);
        assert!((big_icon.h - small_icon.h * 1.4).abs() < 1e-3);
        let offsets = swept_offsets();
        assert_eq!(big.shadows.len(), offsets.len());
        for ((shadow, _), (right, down)) in big.shadows.iter().zip(offsets) {
            assert_rect(
                *shadow,
                [
                    big_icon.x + right,
                    big_icon.y + down,
                    big_icon.w,
                    big_icon.h,
                ],
            );
        }
        let edge = big_icon.x + big_icon.w - 1.0;
        for (shadow, _) in drawn_at_size(1.4, clip_right_of(edge)).shadows {
            assert!(shadow.x + shadow.w <= edge + 1e-3, "{shadow:?}");
        }
    }
}
