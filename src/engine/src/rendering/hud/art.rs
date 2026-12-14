//! HUD art: the art-manifest clips the HUD draws (the compass's map marker symbols and the
//! player's own marker), parsed at start, rasterised into a [`RasterCache`] at the size and
//! sub-pixel place each is drawn at on the framebuffer, and drawn texel for pixel as quads
//! multiplied by the HUD tint, the way a vector renderer computes coverage at the device size.
//!
//! The map marker clips are drawn with their bounds scaled to the compass marker height
//! (`fCompMarkerHeight`), the player's own marker at its authored size; a caller may ask
//! [`ArtBuilder::frame`] for another size (a near location icon's, the player-set marker's), which
//! is rasterised at that size, not stretched.
//!
//! Every clip must be white mask art: the atlas keeps only coverage, and the HUD tint gives the
//! colour, the way the HUD's rectangles are white art multiplied by the tint.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use resvg::usvg;

use super::atlas::{self, Atlas, AtlasError, RasterCache, largest_raster};
use super::layout::Layout;
use super::quad::PxRect;
use super::shadow;
use crate::assets::pipboy_art::{
    ArtClip, ArtColour, ArtLibrary, ArtManifestError, HUD_PLAYER_SET_CLIP_ID, hud_marker_clip_id,
};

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
    /// The index of the first frame among the frames of all clips; the frames follow it in order.
    first_frame: usize,
}

/// The HUD's clips and the rasters they are drawn from.
pub struct HudArt {
    clips: Vec<Clip>,
    by_id: HashMap<String, usize>,
    cache: Option<RasterCache>,
    /// A raster a frame could not make, reported by the next [`Self::prepare`]: drawing cannot
    /// return it.
    failure: Option<HudArtError>,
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
            cache: None,
            failure: None,
        };
        let mut frames_before = 0;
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
                first_frame: frames_before,
                frames,
                art_bottoms,
            });
            frames_before += clip.frames.len();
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
        let clip = &self.clips[frame.clip];
        clip.bounds.map(|edge| edge * clip.scale)
    }

    /// How far below the registration point the art of `frame` ends as drawn, in stage pixels:
    /// the bottom of what it paints, which may lie above the bottom of its clip's bounds.
    pub fn art_bottom(&self, frame: ArtFrame) -> f32 {
        let clip = &self.clips[frame.clip];
        clip.art_bottoms[frame.frame] * clip.scale
    }

    /// Readies the rasters for `scale` framebuffer pixels per stage pixel: a new, empty cache
    /// unless the cache is already for that scale, refused when a frame at its unscaled size
    /// could not be rasterised at the scale. A raster an earlier frame could not make is reported
    /// here. The art the HUD needs cannot be drawn at a scale it fails at, so the failure is the
    /// caller's error to end the game with.
    pub fn prepare(&mut self, scale: f32) -> Result<(), HudArtError> {
        if let Some(failure) = self.failure.take() {
            return Err(failure);
        }
        if self
            .cache
            .as_ref()
            .is_some_and(|cache| cache.scale.to_bits() == scale.to_bits())
        {
            return Ok(());
        }
        let largest = self.clips.iter().flat_map(|clip| {
            std::iter::repeat_n(
                largest_raster(clip.bounds, scale * clip.scale),
                clip.frames.len(),
            )
        });
        let revision = self
            .cache
            .as_ref()
            .map_or(0, |cache| cache.atlas().revision());
        let cache = RasterCache::new(scale, largest, revision)
            .map_err(|source| HudArtError::Rasterise { scale, source })?;
        self.cache = Some(cache);
        Ok(())
    }

    /// The atlas the frames are drawn from and its revision, which rises with every change;
    /// `None` before the first [`Self::prepare`].
    pub fn atlas(&self) -> Option<(&Atlas, u64)> {
        self.cache
            .as_ref()
            .map(|cache| (cache.atlas(), cache.atlas().revision()))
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
    /// Atlas coordinates in texels, which the shader divides by the atlas size, so the atlas may
    /// grow while a frame's quads are laid out.
    pub texel: [f32; 2],
    /// The texels of the quad's raster, `[left, top, right, bottom]`; outside them the art has no
    /// coverage.
    pub slot: [f32; 4],
    /// The opacity of the art, multiplied by its coverage and the HUD opacity.
    pub alpha: f32,
    /// The factor on the display bytes of the HUD colour (not on its linear light), each channel
    /// limited at the byte range: 1 for the HUD colour; 0 on a shadow quad, which is black.
    pub colour_weight: f32,
    /// On a shadow quad the alpha of the shadow where the art covers nothing; 0 on the art's own
    /// quad.
    pub shadow: f32,
    /// On a shadow quad how far the art is swept down and right, in framebuffer pixels (which are
    /// texels); 0 on the art's own quad.
    pub reach: f32,
}

impl ArtVertex {
    pub fn desc() -> wgpu::VertexBufferLayout<'static> {
        const ATTRS: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
            0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32, 4 => Float32,
            5 => Float32, 6 => Float32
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
/// kept), each with its drop shadow, rasterising what the cache of `art` lacks.
/// [`Self::finish`] puts the shadows beneath the icons.
pub struct ArtBuilder<'a> {
    art: &'a mut HudArt,
    verts: &'a mut Vec<ArtVertex>,
    shadows: Vec<ArtVertex>,
    layout: &'a Layout,
    target: (u32, u32),
    /// The offset of a shadow down and to the right, in framebuffer pixels.
    shadow_offset: f32,
}

impl<'a> ArtBuilder<'a> {
    /// Starts a frame's art: a cache that grew past its budget in the last frame is emptied.
    pub fn new(
        art: &'a mut HudArt,
        verts: &'a mut Vec<ArtVertex>,
        layout: &'a Layout,
        target: (u32, u32),
        shadow_offset: f32,
    ) -> Self {
        verts.clear();
        if let Some(cache) = art.cache.as_mut() {
            cache.begin_frame();
        }
        Self {
            art,
            verts,
            shadows: Vec::new(),
            layout,
            target,
            shadow_offset,
        }
    }

    /// Draws `frame` with its registration point at the stage point `at`, at its unscaled size
    /// times `size` (the art grows or shrinks about its registration point), and only what lies
    /// inside the framebuffer rectangle `clip`. The frame is drawn from a raster made at that
    /// size and place ([`atlas::plan`]: within 1/32 px of the size at the art's farthest point
    /// and 1/16 px of the place), laid texel for pixel on whole pixels, so its edges are as sharp
    /// as the rasteriser's anti-aliasing and art sliding along the compass strip moves in eighths
    /// of a pixel. Nothing is drawn while the cache is not at the layout's scale, nor is anything
    /// rasterised for a frame with nothing inside `clip`. A raster that cannot be made is not
    /// drawn and is reported by the next [`HudArt::prepare`].
    ///
    /// `alpha` is the opacity of the element, icon and shadow alike; `icon_brightness` is the
    /// factor on the display bytes of the icon's colour alone ([`ArtVertex::colour_weight`]), at
    /// the icon's full opacity, so a dimmed icon keeps its black shadow. The shadow is the icon
    /// swept to the shadow offset, a quad of the raster grown right and down by the offset whose
    /// shader takes the most coverage over the sweep ([`ArtVertex::reach`]) and shows the part of
    /// it the icon itself does not cover, each pixel's share of it at the shadow's alpha: black
    /// right of every right edge and below every bottom edge, nothing under the icon's own
    /// anti-aliased edges. It is cut at `clip` like the icon.
    pub fn frame(
        &mut self,
        frame: ArtFrame,
        at: (f32, f32),
        size: f32,
        alpha: f32,
        icon_brightness: f32,
        clip: PxRect,
    ) {
        let HudArt {
            clips,
            cache,
            failure,
            ..
        } = &mut *self.art;
        let Some(cache) = cache.as_mut() else {
            return;
        };
        let scale = self.layout.scale();
        if cache.scale.to_bits() != scale.to_bits() || alpha <= 0.0 {
            return;
        }
        let entry = &clips[frame.clip];
        let registration = self.layout.stage_point(at.0, at.1);
        let Some(plan) = atlas::plan(
            entry.first_frame + frame.frame,
            entry.bounds,
            registration,
            scale * entry.scale,
            size,
        ) else {
            return;
        };
        let quad = PxRect {
            x: plan.origin.0,
            y: plan.origin.1,
            w: plan.size.0 as f32,
            h: plan.size.1 as f32,
        };
        if crop(quad, [0.0; 4], clip).is_none() {
            return;
        }
        let slot = match cache.slot(&plan, &entry.frames[frame.frame], entry.bounds) {
            Ok(slot) => slot,
            Err(source) => {
                failure.get_or_insert(HudArtError::Rasterise { scale, source });
                return;
            }
        };
        let texels = [
            slot.x as f32,
            slot.y as f32,
            (slot.x + slot.w) as f32,
            (slot.y + slot.h) as f32,
        ];
        let Some((icon, icon_texels)) = crop(quad, texels, clip) else {
            return;
        };
        let look = ArtVertex {
            pos: [0.0; 2],
            texel: [0.0; 2],
            slot: texels,
            alpha,
            colour_weight: icon_brightness,
            shadow: 0.0,
            reach: 0.0,
        };
        push_quad(self.verts, icon.clip_edges(self.target), icon_texels, look);
        if !(self.shadow_offset > 0.0) {
            return;
        }
        // Whole pixels, so the pixels the sweep's far edge covers in part are drawn.
        let grown = self.shadow_offset.ceil();
        let swept = PxRect {
            w: quad.w + grown,
            h: quad.h + grown,
            ..quad
        };
        let swept_texels = [texels[0], texels[1], texels[2] + grown, texels[3] + grown];
        if let Some((shadow, shadow_texels)) = crop(swept, swept_texels, clip) {
            let shadow_look = ArtVertex {
                colour_weight: SHADOW,
                shadow: alpha * shadow::ALPHA,
                reach: self.shadow_offset,
                ..look
            };
            push_quad(
                &mut self.shadows,
                shadow.clip_edges(self.target),
                shadow_texels,
                shadow_look,
            );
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

/// The colour weight of a shadow quad: black.
const SHADOW: f32 = 0.0;

/// The two triangles of the quad with clip-space `[left, top, right, bottom]` and atlas texels
/// `texels`, with the rest of every vertex as in `look`.
fn push_quad(
    verts: &mut Vec<ArtVertex>,
    [left, top, right, bottom]: [f32; 4],
    texels: [f32; 4],
    look: ArtVertex,
) {
    let vertex = |x, y, u, v| ArtVertex {
        pos: [x, y],
        texel: [u, v],
        ..look
    };
    let top_left = vertex(left, top, texels[0], texels[1]);
    let bottom_right = vertex(right, bottom, texels[2], texels[3]);
    verts.extend_from_slice(&[
        top_left,
        vertex(left, bottom, texels[0], texels[3]),
        bottom_right,
        top_left,
        bottom_right,
        vertex(right, top, texels[2], texels[1]),
    ]);
}

/// The quads of `verts` (as [`ArtBuilder`] writes them) in framebuffer pixels with their atlas
/// texels.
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
                [
                    quad[0].texel[0],
                    quad[0].texel[1],
                    quad[2].texel[0],
                    quad[2].texel[1],
                ],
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

    /// What one frame drew: the icon's quad and the shadow's, each with its atlas texels, `None`
    /// for a part not drawn, and all vertices.
    struct Drawn {
        icon: Option<(PxRect, [f32; 4])>,
        shadow: Option<(PxRect, [f32; 4])>,
        verts: Vec<ArtVertex>,
    }

    /// How [`draw`] draws a frame, besides where.
    #[derive(Clone, Copy)]
    struct Look {
        size: f32,
        shadow_offset: f32,
        alpha: f32,
        brightness: f32,
        clip: PxRect,
    }

    const PLAIN: Look = Look {
        size: 1.0,
        shadow_offset: 0.0,
        alpha: 1.0,
        brightness: 1.0,
        clip: WHOLE,
    };

    const SHADOW_OFFSET: f32 = 2.0;

    const SHADOWED: Look = Look {
        shadow_offset: SHADOW_OFFSET,
        ..PLAIN
    };

    fn draw_all(
        art: &mut HudArt,
        fb: (u32, u32),
        frames: &[(ArtFrame, (f32, f32))],
        look: Look,
    ) -> Vec<ArtVertex> {
        let layout = Layout::hud_stage(fb);
        let mut verts = Vec::new();
        let mut builder = ArtBuilder::new(art, &mut verts, &layout, fb, look.shadow_offset);
        for &(frame, at) in frames {
            builder.frame(frame, at, look.size, look.alpha, look.brightness, look.clip);
        }
        builder.finish();
        verts
    }

    fn draw(
        art: &mut HudArt,
        fb: (u32, u32),
        frame: ArtFrame,
        at: (f32, f32),
        look: Look,
    ) -> Drawn {
        let verts = draw_all(art, fb, &[(frame, at)], look);
        let quads = recorded_quads(&verts, fb);
        let (icon, shadow) = match quads[..] {
            [] => (None, None),
            [icon] => (Some(icon), None),
            [shadow, icon] => (Some(icon), Some(shadow)),
            _ => panic!("one icon and at most one shadow, got {quads:?}"),
        };
        Drawn {
            icon,
            shadow,
            verts,
        }
    }

    fn player_set(art: &HudArt) -> ArtFrame {
        art.frame(HUD_PLAYER_SET_CLIP_ID, 0).unwrap()
    }

    fn prepared(scale: f32) -> HudArt {
        let mut art = art();
        art.prepare(scale).unwrap();
        art
    }

    /// The icon `look` draws of the player-set clip at the stage point `at`.
    fn icon_at(art: &mut HudArt, fb: (u32, u32), at: (f32, f32), look: Look) -> (PxRect, [f32; 4]) {
        let frame = player_set(art);
        draw(art, fb, frame, at, look).icon.expect("an icon")
    }

    fn assert_rect(actual: PxRect, expected: [f32; 4]) {
        let actual = [actual.x, actual.y, actual.w, actual.h];
        for (a, e) in actual.into_iter().zip(expected) {
            assert!((a - e).abs() < 1e-3, "{actual:?} vs {expected:?}");
        }
    }

    /// The coverage, 0 to 1, of the atlas texel at `texels` plus `(x, y)`.
    fn coverage(art: &HudArt, texels: [f32; 4], (x, y): (u32, u32)) -> f32 {
        let (atlas, _) = art.atlas().unwrap();
        let width = atlas.size().0;
        let index = (texels[1] as u32 + y) * width + texels[0] as u32 + x;
        f32::from(atlas.coverage()[index as usize]) / 255.0
    }

    /// The summed coverage of the texels of a drawn quad.
    fn ink(art: &HudArt, (rect, texels): (PxRect, [f32; 4])) -> f32 {
        (0..rect.h.round() as u32)
            .flat_map(|y| (0..rect.w.round() as u32).map(move |x| (x, y)))
            .map(|texel| coverage(art, texels, texel))
            .sum()
    }

    #[test]
    fn at_1280_by_720_a_frame_covers_its_bounds_around_the_registration_point_texel_for_pixel() {
        let mut art = prepared(1.0);
        let (rect, texels) = icon_at(&mut art, (1280, 720), (640.0, 360.0), PLAIN);
        assert_rect(rect, [630.0, 354.0, 20.0, 10.0]);
        assert_eq!([texels[2] - texels[0], texels[3] - texels[1]], [20.0, 10.0]);
        assert_eq!(ink(&art, (rect, texels)), 200.0);
    }

    #[test]
    fn at_1920_by_1080_the_frame_is_one_and_a_half_times_larger() {
        let mut art = prepared(1.5);
        let (rect, texels) = icon_at(&mut art, (1920, 1080), (640.0, 360.0), PLAIN);
        assert_rect(rect, [945.0, 531.0, 30.0, 15.0]);
        assert_eq!([texels[2] - texels[0], texels[3] - texels[1]], [30.0, 15.0]);
    }

    #[test]
    fn a_frame_between_pixels_is_laid_on_whole_pixels_from_a_raster_made_at_its_place() {
        let mut art = prepared(1.5);
        let (rect, texels) = icon_at(&mut art, (1920, 1080), (640.3, 360.3), PLAIN);
        // The bounds' corner at (945.45, 531.45), at the nearest eighth: (945.5, 531.5).
        assert_rect(rect, [945.0, 531.0, 31.0, 16.0]);
        assert_eq!([texels[2] - texels[0], texels[3] - texels[1]], [31.0, 16.0]);
        let half = |texel| (coverage(&art, texels, texel) - 0.5).abs() < 0.01;
        assert!(half((0, 8)), "the left column is half covered");
        assert!(half((30, 8)), "the right column is half covered");
        assert!(half((15, 0)), "the top row is half covered");
        assert!(half((15, 15)), "the bottom row is half covered");
        assert_eq!(coverage(&art, texels, (1, 8)), 1.0);
        assert!((ink(&art, (rect, texels)) - 450.0).abs() < 0.5);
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
        let (rect, texels) = draw(&mut art, (1280, 720), frame, (640.0, 360.0), PLAIN)
            .icon
            .unwrap();
        assert_rect(rect, [620.0, 348.0, 40.0, 20.0]);
        assert_eq!(texels[2] - texels[0], 40.0);
        assert_eq!(ink(&art, (rect, texels)), 400.0, "the left half, 20 x 20");
    }

    #[test]
    fn the_player_set_clip_is_drawn_at_its_authored_size_whatever_the_marker_height() {
        let mut art = load_with_height(20.0, &[], vec![], &[]);
        art.prepare(1.0).unwrap();
        assert_eq!(art.bounds(player_set(&art)), BOUNDS);
        let (rect, _) = icon_at(&mut art, (1280, 720), (640.0, 360.0), PLAIN);
        assert_rect(rect, [630.0, 354.0, 20.0, 10.0]);
    }

    #[test]
    fn a_frame_drawn_at_another_size_is_rasterised_at_that_size_about_its_registration_point() {
        let mut art = prepared(1.0);
        let half = Look { size: 0.5, ..PLAIN };
        let (rect, texels) = icon_at(&mut art, (1280, 720), (640.0, 360.0), half);
        assert_rect(rect, [635.0, 357.0, 10.0, 5.0]);
        assert_eq!([texels[2] - texels[0], texels[3] - texels[1]], [10.0, 5.0]);
        assert_eq!(ink(&art, (rect, texels)), 50.0);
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
        let frame = player_set(&art);
        let at = (640.0, 360.0);
        assert!(draw(&mut art, (1280, 720), frame, at, PLAIN).icon.is_none());
        art.prepare(1.5).unwrap();
        assert!(draw(&mut art, (1280, 720), frame, at, PLAIN).icon.is_none());
    }

    #[test]
    fn a_new_scale_starts_an_empty_cache_and_the_same_scale_keeps_it() {
        let mut art = art();
        assert!(art.atlas().is_none());
        art.prepare(1.0).unwrap();
        icon_at(&mut art, (1280, 720), (640.0, 360.0), PLAIN);
        let (_, drawn) = art.atlas().unwrap();
        art.prepare(1.0).unwrap();
        assert_eq!(art.atlas().unwrap().1, drawn);
        assert_eq!(art.cache.as_ref().unwrap().len(), 1);
        art.prepare(2.0).unwrap();
        let (_, rescaled) = art.atlas().unwrap();
        assert!(rescaled > drawn);
        let cache = art.cache.as_ref().unwrap();
        assert_eq!((cache.scale, cache.len()), (2.0, 0));
    }

    #[test]
    fn a_scale_the_art_cannot_be_rasterised_at_is_an_error_naming_it() {
        let mut art = prepared(1.0);
        let error = art.prepare(10_000.0).unwrap_err();
        assert!(
            matches!(error, HudArtError::Rasterise { scale, source: AtlasError::Raster(_) } if scale == 10_000.0),
            "{error}"
        );
        assert!(error.to_string().contains("10000"), "{error}");
    }

    #[test]
    fn a_raster_that_cannot_be_made_is_not_drawn_and_ends_the_next_prepare() {
        let mut art = prepared(1.0);
        let huge = Look {
            size: 1_000.0,
            ..SHADOWED
        };
        let frame = player_set(&art);
        let drawn = draw(&mut art, (1280, 720), frame, (640.0, 360.0), huge);
        assert_eq!(drawn.verts, []);
        let error = art.prepare(1.0).unwrap_err();
        assert!(
            matches!(
                error,
                HudArtError::Rasterise {
                    source: AtlasError::Full { .. },
                    ..
                }
            ),
            "{error}"
        );
        art.prepare(1.0).unwrap();
    }

    #[test]
    fn every_frame_gets_its_own_raster_holding_its_own_coverage() {
        let mut art = prepared(1.0);
        let id = hud_marker_clip_id(TWO_FRAME_TYPE);
        for (frame, covered) in [(0, 200.0), (1, 100.0)] {
            let frame = art.frame(&id, frame).unwrap();
            let icon = draw(&mut art, (1280, 720), frame, (640.0, 360.0), PLAIN)
                .icon
                .unwrap();
            assert_eq!(ink(&art, icon), covered);
        }
        assert_eq!(art.cache.as_ref().unwrap().len(), 2);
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
        let mut art = prepared(1.0);
        let left_half = PxRect {
            x: 0.0,
            y: 0.0,
            w: 640.0,
            h: 720.0,
        };
        let cut = Look {
            clip: left_half,
            ..PLAIN
        };
        let (rect, _) = icon_at(&mut art, (1280, 720), (640.0, 360.0), cut);
        assert_rect(rect, [630.0, 354.0, 10.0, 10.0]);
        let right_of = Look {
            clip: PxRect {
                x: 651.0,
                ..left_half
            },
            ..PLAIN
        };
        let frame = player_set(&art);
        let drawn = draw(&mut art, (1280, 720), frame, (640.0, 360.0), right_of);
        assert_eq!(drawn.verts, []);
        assert_eq!(
            art.cache.as_ref().unwrap().len(),
            1,
            "nothing rasterised for it"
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
            println!("scale {scale}: atlas {:?}", atlas.size());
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
        let art = HudArt::load(&library, types.iter().copied(), marker_height).unwrap();
        let mut ids = vec![String::new(); art.clips.len()];
        for (id, &clip) in &art.by_id {
            ids[clip].clone_from(id);
        }
        println!("{} marker clips and the player's", types.len());
        for scale in [1.0, 1.125, 1.25, 1.5, 2.0] {
            let rows_at = |height: f32| (f64::from(height) * f64::from(scale)).ceil() as u32;
            let off: Vec<(&str, u32)> = art
                .clips
                .iter()
                .enumerate()
                .filter_map(|(index, clip)| {
                    let height = if ids[index] == HUD_PLAYER_SET_CLIP_ID {
                        clip.bounds[3] - clip.bounds[1]
                    } else {
                        marker_height
                    };
                    let base = scale * clip.scale;
                    // The bounds' top-left corner on a whole pixel.
                    let corner = (-clip.bounds[0] * base, -clip.bounds[1] * base);
                    let plan = atlas::plan(clip.first_frame, clip.bounds, corner, base, 1.0)?;
                    let rows = plan.size.1;
                    (rows != rows_at(height)).then_some((ids[index].as_str(), rows))
                })
                .collect();
            assert_eq!(off, [], "clips off their rows at scale {scale}");
        }
    }

    #[test]
    fn the_shadow_is_one_quad_beneath_every_icon_grown_right_and_down_by_the_offset_in_black() {
        let mut art = prepared(1.0);
        let frame = player_set(&art);
        let half = Look {
            alpha: 0.5,
            ..SHADOWED
        };
        let verts = draw_all(
            &mut art,
            (1280, 720),
            &[(frame, (640.0, 360.0)), (frame, (700.0, 360.0))],
            half,
        );
        let quads = recorded_quads(&verts, (1280, 720));
        assert_eq!(quads.len(), 4);
        let (shadows, icons) = quads.split_at(2);
        let (shadow_verts, icon_verts) = verts.split_at(12);
        for ((shadow, shadow_texels), (icon, icon_texels)) in shadows.iter().zip(icons) {
            let grow = |[x, y, w, h]: [f32; 4]| [x, y, w + SHADOW_OFFSET, h + SHADOW_OFFSET];
            assert_rect(*shadow, grow([icon.x, icon.y, icon.w, icon.h]));
            let [left, top, right, bottom] = *icon_texels;
            assert_eq!(
                *shadow_texels,
                [left, top, right + SHADOW_OFFSET, bottom + SHADOW_OFFSET]
            );
        }
        assert!(shadow_verts.iter().all(|v| v.colour_weight == 0.0
            && v.alpha == 0.5
            && v.shadow == 0.5 * shadow::ALPHA
            && v.reach == SHADOW_OFFSET));
        assert!(icon_verts.iter().all(|v| v.colour_weight == 1.0
            && v.alpha == 0.5
            && v.shadow == 0.0
            && v.reach == 0.0));
        for (shadow, icon) in shadow_verts.chunks(6).zip(icon_verts.chunks(6)) {
            assert_eq!(
                shadow[0].slot, icon[0].slot,
                "the shadow reads the icon's raster"
            );
        }
    }

    #[test]
    fn a_shadow_offset_between_pixels_grows_the_quad_to_the_pixel_it_ends_in() {
        let mut art = prepared(1.0);
        let thin = Look {
            shadow_offset: 1.6,
            ..PLAIN
        };
        let frame = player_set(&art);
        let drawn = draw(&mut art, (1280, 720), frame, (640.0, 360.0), thin);
        let (icon, shadow) = (drawn.icon.unwrap().0, drawn.shadow.unwrap().0);
        assert_rect(shadow, [icon.x, icon.y, icon.w + 2.0, icon.h + 2.0]);
        assert!(drawn.verts[..6].iter().all(|v| v.reach == 1.6));
    }

    #[test]
    fn without_an_offset_there_is_no_shadow() {
        let mut art = prepared(1.0);
        let frame = player_set(&art);
        let drawn = draw(&mut art, (1280, 720), frame, (640.0, 360.0), PLAIN);
        assert!(drawn.shadow.is_none());
        assert_eq!(drawn.verts.len(), 6);
    }

    fn clip_right_of(x: f32) -> PxRect {
        PxRect {
            x: 0.0,
            y: 0.0,
            w: x,
            h: 720.0,
        }
    }

    fn drawn_clipped(look: Look) -> Drawn {
        let mut art = prepared(1.0);
        let frame = player_set(&art);
        draw(&mut art, (1280, 720), frame, (640.0, 360.0), look)
    }

    fn cut_at(x: f32) -> Look {
        Look {
            clip: clip_right_of(x),
            ..SHADOWED
        }
    }

    #[test]
    fn a_frame_across_the_clip_edge_ends_at_it_with_the_atlas_texels_of_what_is_left() {
        let whole = drawn_clipped(SHADOWED).icon.unwrap();
        let edge = whole.0.x + 5.0;
        let (rect, texels) = drawn_clipped(cut_at(edge)).icon.unwrap();
        assert_rect(rect, [whole.0.x, whole.0.y, 5.0, whole.0.h]);
        assert_eq!(
            texels,
            [whole.1[0], whole.1[1], whole.1[0] + 5.0, whole.1[3]]
        );
    }

    #[test]
    fn a_frame_wholly_beyond_the_clip_edge_draws_neither_icon_nor_shadow() {
        let whole = drawn_clipped(SHADOWED).icon.unwrap().0;
        let drawn = drawn_clipped(cut_at(whole.x - 1.0));
        assert_eq!(drawn.verts, []);
    }

    #[test]
    fn the_shadow_is_cut_at_the_clip_edge_like_the_icon() {
        let whole = drawn_clipped(SHADOWED);
        let (uncut, uncut_texels) = whole.shadow.unwrap();
        let edge = uncut.x + uncut.w - 1.0;
        let (cut, texels) = drawn_clipped(cut_at(edge)).shadow.unwrap();
        assert_rect(cut, [uncut.x, uncut.y, edge - uncut.x, uncut.h]);
        assert_eq!(texels[2], uncut_texels[2] - 1.0);
    }

    #[test]
    fn the_brightness_is_a_colour_factor_on_the_icon_alone_and_the_shadow_stays_black_at_the_alpha_of_the_element()
     {
        for brightness in [0.4, 1.0, 1.1] {
            let verts = drawn_clipped(Look {
                brightness,
                ..SHADOWED
            })
            .verts;
            let (shadows, icons) = verts.split_at(6);
            assert!(
                icons
                    .iter()
                    .all(|v| v.colour_weight == brightness && v.alpha == 1.0),
                "{brightness}"
            );
            assert!(
                shadows
                    .iter()
                    .all(|v| v.colour_weight == 0.0 && v.shadow == shadow::ALPHA),
                "{brightness}"
            );
        }
    }

    #[test]
    fn the_shadow_of_a_scaled_icon_follows_the_scaled_raster() {
        let big = drawn_clipped(Look {
            size: 1.4,
            ..SHADOWED
        });
        let (icon, shadow) = (big.icon.unwrap().0, big.shadow.unwrap().0);
        // The top at 351.6, at the nearest eighth: 351.625.
        assert_rect(icon, [626.0, 351.0, 28.0, 15.0]);
        assert_rect(shadow, [626.0, 351.0, 30.0, 17.0]);
    }

    /// Where the art ends on each side along the texel row or column `line` of a drawn quad,
    /// in framebuffer pixels: the first texel the art covers, less the share of it the art
    /// leaves empty, and the last, plus the share it covers.
    fn ink_ends(art: &HudArt, (rect, texels): (PxRect, [f32; 4]), line: Line) -> (f32, f32) {
        let (start, count) = match line {
            Line::Row(_) => (rect.x, rect.w.round() as u32),
            Line::Column(_) => (rect.y, rect.h.round() as u32),
        };
        let at = |step: u32| match line {
            Line::Row(row) => coverage(art, texels, (step, row)),
            Line::Column(column) => coverage(art, texels, (column, step)),
        };
        let covered: Vec<u32> = (0..count).filter(|&step| at(step) > 0.0).collect();
        let (first, last) = (covered[0], covered[covered.len() - 1]);
        (
            start + first as f32 + 1.0 - at(first),
            start + last as f32 + at(last),
        )
    }

    #[derive(Clone, Copy)]
    enum Line {
        Row(u32),
        Column(u32),
    }

    /// The bottom line of the location icons as measured in the original at 1920x1080, in stage
    /// pixels: 985.5 to 985.7 framebuffer pixels.
    const ICON_LINE: f32 = 657.03;
    /// The sizes the bottom line is checked at, from the far size to the largest near one.
    const NEAR_SIZES: [f32; 5] = [1.0, 1.1, 1.2345, 1.37, 1.446];

    #[test]
    fn a_location_icon_keeps_its_art_bottom_on_the_line_and_its_size_at_every_near_size() {
        let mut art = prepared(1.5);
        let frame = art.marker(TWO_FRAME_TYPE, Discovery::Discovered).unwrap();
        let line = ICON_LINE * 1.5;
        for size in NEAR_SIZES {
            let at = (640.37, ICON_LINE - size * art.art_bottom(frame));
            let look = Look { size, ..PLAIN };
            let icon = draw(&mut art, (1920, 1080), frame, at, look).icon.unwrap();
            let middle = Line::Column(icon.0.w.round() as u32 / 2);
            let (top, bottom) = ink_ends(&art, icon, middle);
            assert!(
                (bottom - line).abs() <= 0.15,
                "{size}: bottom {bottom} vs {line}"
            );
            let height = 10.0 * size * 1.5;
            assert!(
                (bottom - top - height).abs() < 0.25,
                "{size}: {} vs {height}",
                bottom - top
            );
            let (left, right) = ink_ends(&art, icon, Line::Row(icon.0.h.round() as u32 / 2));
            let centre = 640.37 * 1.5;
            assert!(
                (f32::midpoint(left, right) - centre).abs() <= 0.1,
                "{size}: {left} {right}"
            );
            assert!((right - left - 20.0 * size * 1.5).abs() < 0.25, "{size}");
        }
    }

    #[test]
    fn the_player_set_marker_keeps_its_foot_on_the_bar_bottom_at_every_size() {
        let mut art = prepared(1.5);
        let frame = player_set(&art);
        let foot = 664.37;
        for size in [1.0, 0.9, 0.8, 0.7, 2.0 / 3.0] {
            let look = Look { size, ..PLAIN };
            let icon = draw(&mut art, (1920, 1080), frame, (640.0, foot), look)
                .icon
                .unwrap();
            let (top, bottom) = ink_ends(&art, icon, Line::Column(icon.0.w.round() as u32 / 2));
            // The test clip spans 6 stage pixels above its registration point and 4 below.
            let foot_px = foot * 1.5;
            assert!(
                (top - (foot_px - 9.0 * size)).abs() <= 0.15,
                "{size}: top {top}"
            );
            assert!(
                (bottom - (foot_px + 6.0 * size)).abs() <= 0.15,
                "{size}: {bottom}"
            );
        }
    }

    #[test]
    fn rasters_beyond_the_cache_budget_are_dropped_at_the_next_frame_and_icons_still_drawn_right() {
        let mut art = prepared(1.0);
        let frame = player_set(&art);
        let budget = art.atlas().unwrap().0.size();
        let mut size = 1.0;
        while art.atlas().unwrap().0.size() == budget {
            size += 0.01;
            let look = Look { size, ..PLAIN };
            draw(&mut art, (1280, 720), frame, (640.0, 360.0), look);
        }
        let held = art.cache.as_ref().unwrap().len();
        let look = Look {
            size: 1.25,
            ..PLAIN
        };
        let icon = draw(&mut art, (1280, 720), frame, (640.5, 360.0), look)
            .icon
            .unwrap();
        assert_eq!(art.atlas().unwrap().0.size(), budget);
        assert_eq!(art.cache.as_ref().unwrap().len(), 1, "of {held}");
        assert_rect(icon.0, [628.0, 352.0, 25.0, 13.0]);
        assert!((ink(&art, icon) - 25.0 * 12.5).abs() < 0.5);
    }
}
