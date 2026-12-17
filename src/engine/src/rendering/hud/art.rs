//! HUD art: the art-manifest clips the HUD draws (the compass's map marker symbols and the
//! player's own marker), parsed at start, each frame rasterised once at a fine resolution the
//! first time it is drawn ([`super::fine_raster`]) and drawn as quads multiplied by the HUD tint,
//! whose shader box-filters every pixel's footprint over the fine texels: the coverage a vector
//! renderer computes at the size and place the art is drawn at.
//!
//! The map marker clips are drawn with their bounds scaled to the compass marker height
//! (`fCompMarkerHeight`), the player's own marker at its authored size; a caller may ask
//! [`ArtBuilder::frame`] for another size (a near location icon's, the player-set marker's) up to
//! the largest the HUD was prepared for ([`LargestSizes`]), and down to [`MAX_SIZE_RATIO`] times
//! smaller.
//!
//! Every clip must be white mask art: the atlas keeps only coverage, and the HUD tint gives the
//! colour, the way the HUD's rectangles are white art multiplied by the tint.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use resvg::usvg;

use super::atlas::{Atlas, AtlasError, Slot};
use super::fine_raster::{self, FineRaster, Framing, OVERSAMPLE};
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

/// The most fine texels per framebuffer pixel the art shader filters, on each axis: its
/// footprint loop reads up to one more (`MAX_FOOTPRINT_TEXELS` in `hud_art.wgsl`).
const MAX_TEXELS_PER_PX: f32 = 15.0;

/// How many rasters of a frame's size the atlas is made wide enough for: the frame's own and the
/// swept ones of a few reaches. A frame drawn at more sizes makes more, which the atlas holds
/// until it is more than half full and is then cleared ([`HudArt::make_room`]); what one draw
/// needs, a raster and a swept one for each frame and reach it draws, is far below that half.
const RASTERS_PER_FRAME: u64 = 3;

/// How many times smaller than the largest size it is prepared for a frame can be drawn: the
/// size at which a pixel's footprint reaches [`MAX_TEXELS_PER_PX`].
pub const MAX_SIZE_RATIO: f32 = MAX_TEXELS_PER_PX / OVERSAMPLE;

/// Whether a clip prepared for `largest` can be drawn at `size`, the one test the marker laws
/// and the drawing share so that no size the laws accept fails when drawn.
pub fn drawable_at(largest: f32, size: f32) -> bool {
    largest <= size * MAX_SIZE_RATIO
}

/// The largest size, as a factor on its unscaled size, each kind of clip is drawn at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LargestSizes {
    /// The map marker clips.
    pub markers: f32,
    /// The player-set marker clip.
    pub player_set: f32,
}

impl LargestSizes {
    /// Every clip at its unscaled size at most.
    pub const UNSCALED: Self = Self {
        markers: 1.0,
        player_set: 1.0,
    };
}

/// What the rasters of the frames are made for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RasterSpec {
    /// Framebuffer pixels per stage pixel.
    pub scale: f32,
    /// How far the drop shadow reaches down and right, in framebuffer pixels; 0 for none.
    pub shadow_offset: f32,
    pub largest: LargestSizes,
}

impl RasterSpec {
    fn same_as(&self, other: &Self) -> bool {
        let bits = |spec: &Self| {
            [
                spec.scale,
                spec.shadow_offset,
                spec.largest.markers,
                spec.largest.player_set,
            ]
            .map(f32::to_bits)
        };
        bits(self) == bits(other)
    }
}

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
    #[error(
        "the HUD art cannot be prepared for {scale} pixels per stage pixel, a shadow of {shadow_offset} pixels and largest sizes {largest:?}"
    )]
    Spec {
        scale: f32,
        shadow_offset: f32,
        largest: LargestSizes,
    },
    #[error(
        "a HUD art frame drawn at {size} times its size is more than {MAX_SIZE_RATIO} times smaller than the {largest} it is rasterised for"
    )]
    TooSmall { size: f32, largest: f32 },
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
    /// Whether this is the player-set marker, sized by its own law.
    player_set: bool,
}

impl Clip {
    fn largest(&self, sizes: LargestSizes) -> f32 {
        if self.player_set {
            sizes.player_set
        } else {
            sizes.markers
        }
    }
}

/// The rasters made for one [`RasterSpec`].
struct Prepared {
    spec: RasterSpec,
    atlas: Atlas,
    /// How each clip's frames lie in their rasters.
    framings: Vec<Framing>,
    /// Each frame's raster, by its index among the frames of all clips, once it was drawn.
    slots: Vec<Option<Slot>>,
    /// The geometric coverage of each frame's raster, by its index, once a shadow swept it.
    geometric: Vec<Option<FineRaster>>,
    /// The swept rasters of the frames' shadows, by the frame's index and the reach they sweep
    /// by in fine texels, once they were drawn.
    swept: HashMap<(usize, u32), Slot>,
}

/// The HUD's clips and the rasters they are drawn from.
pub struct HudArt {
    clips: Vec<Clip>,
    by_id: HashMap<String, usize>,
    prepared: Option<Prepared>,
    /// How many atlases were made, so each one is told from the ones before.
    atlases_made: u64,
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
            prepared: None,
            atlases_made: 0,
        };
        let mut frames_before = 0;
        for id in ids {
            let clip = library
                .clip(&id)
                .ok_or_else(|| HudArtError::MissingClip(id.clone()))?;
            // The manifest refuses clips whose bounds have no height.
            let [_, y_min, _, y_max] = clip.bounds;
            let player_set = id == HUD_PLAYER_SET_CLIP_ID;
            let scale = if player_set {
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
                player_set,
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

    /// Readies the rasters for `spec`: a new, empty atlas unless the art is already prepared for
    /// it. Refused for a spec that is not finite and positive (the shadow may be 0) and when a
    /// frame's raster could not be made at it; the art the HUD needs cannot be drawn at a spec it
    /// fails at, so the failure is the caller's error to end the game with.
    pub fn prepare(&mut self, spec: RasterSpec) -> Result<(), HudArtError> {
        if self
            .prepared
            .as_ref()
            .is_some_and(|prepared| prepared.spec.same_as(&spec))
        {
            return Ok(());
        }
        let positive = |value: f32| value.is_finite() && value > 0.0;
        let valid = positive(spec.scale)
            && spec.shadow_offset.is_finite()
            && spec.shadow_offset >= 0.0
            && positive(spec.largest.markers)
            && positive(spec.largest.player_set);
        if !valid {
            return Err(HudArtError::Spec {
                scale: spec.scale,
                shadow_offset: spec.shadow_offset,
                largest: spec.largest,
            });
        }
        // The shadow reaches `shadow_offset` px at up to `MAX_TEXELS_PER_PX` texels a pixel, and
        // the footprint of its last pixel half a pixel beyond.
        let reach = (MAX_TEXELS_PER_PX * (spec.shadow_offset + 0.5)).ceil() as u32 + 1;
        let framings: Vec<Framing> = self
            .clips
            .iter()
            .map(|clip| Framing {
                density: OVERSAMPLE * spec.scale * clip.scale * clip.largest(spec.largest),
                lead: 1,
                trail: reach,
            })
            .collect();
        let (mut widest, mut tallest, mut area) = (0, 0, 0_u64);
        for (clip, framing) in self.clips.iter().zip(&framings) {
            let (width, height) = framing.size(clip.bounds);
            crate::rendering::svg_raster::check_size(width, height).map_err(|source| {
                HudArtError::Rasterise {
                    scale: spec.scale,
                    source: source.into(),
                }
            })?;
            (widest, tallest) = (widest.max(width), tallest.max(height));
            area +=
                u64::from(width) * u64::from(height) * clip.frames.len() as u64 * RASTERS_PER_FRAME;
        }
        let frames = self.clips.iter().map(|clip| clip.frames.len()).sum();
        self.atlases_made += 1;
        self.prepared = Some(Prepared {
            spec,
            atlas: Atlas::new(self.atlases_made, widest, tallest, area),
            framings,
            slots: vec![None; frames],
            geometric: vec![None; frames],
            swept: HashMap::new(),
        });
        Ok(())
    }

    /// Clears the atlas when its rasters fill more than half of it, as a new atlas for the same
    /// spec, so that the rasters of the sizes a frame was drawn at long ago do not pile up while
    /// the room for what is drawn now stays. Called between two draws, because the quads of a
    /// draw point into the atlas it started with; the frames of the next draw are rasterised
    /// again. A draw fits as long as the rasters of the frames and reaches it draws fill no more
    /// than the other half: the atlas is at most 8192 x 8192 texels, and a raster of an installed
    /// frame is about 0.2 million texels at 3840 x 2160, so a draw fits some 80 rasters, 40
    /// frames with a swept raster each.
    fn make_room(&mut self) {
        let Some(prepared) = self.prepared.as_mut() else {
            return;
        };
        if prepared.atlas.is_crowded() {
            self.atlases_made += 1;
            prepared.restart(self.atlases_made);
        }
    }

    /// The atlas the frames are drawn from; `None` before the first [`Self::prepare`].
    pub fn atlas(&self) -> Option<&Atlas> {
        self.prepared.as_ref().map(|prepared| &prepared.atlas)
    }
}

impl Prepared {
    /// Forgets every raster, the atlas becoming the atlas `id`.
    fn restart(&mut self, id: u64) {
        self.atlas.clear(id);
        self.slots.fill(None);
        self.geometric.fill(None);
        self.swept.clear();
    }

    /// The raster of `frame` of `clip` (the clip at `clip_index`), made now if it was not drawn
    /// before. That costs about 0.3 ms a frame (at most 1.4 ms), and its swept raster for a reach
    /// about 0.7 ms (at most 2.4 ms), at 1920 x 1080 over the installed art in the dev profile; it
    /// is not made ahead because the scale and the reaches it is made for are only known once the
    /// HUD is drawn.
    fn slot(&mut self, clip: &Clip, clip_index: usize, frame: usize) -> Result<Slot, AtlasError> {
        let index = clip.first_frame + frame;
        if let Some(slot) = self.slots[index] {
            return Ok(slot);
        }
        let raster =
            fine_raster::rasterise(&clip.frames[frame], clip.bounds, self.framings[clip_index])?;
        let slot = self.atlas.insert(&raster)?;
        self.slots[index] = Some(slot);
        Ok(slot)
    }

    /// The raster of the art of the frame at `index` among all frames, held in `slot`, swept by
    /// `reach` fine texels, made now if it was not drawn before.
    fn swept_slot(&mut self, index: usize, slot: Slot, reach: u32) -> Result<Slot, AtlasError> {
        if let Some(&swept) = self.swept.get(&(index, reach)) {
            return Ok(swept);
        }
        let atlas = &self.atlas;
        let geometric = self.geometric[index]
            .get_or_insert_with(|| fine_raster::geometric(&atlas.raster(slot)));
        let raster = fine_raster::swept(geometric, reach);
        let swept = self.atlas.insert(&raster)?;
        self.swept.insert((index, reach), swept);
        Ok(swept)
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
    /// The corner in fine atlas texels; interpolated, the centre of a pixel's footprint.
    pub texel: [f32; 2],
    /// The texels of the quad's raster, `[left, top, right, bottom]`; outside them the art has no
    /// coverage and casts no shadow.
    pub slot: [f32; 4],
    /// Fine texels per framebuffer pixel: the width and height of a pixel's footprint.
    pub texels_per_px: f32,
    /// The opacity of the art, multiplied by its coverage and the HUD opacity.
    pub alpha: f32,
    /// The factor on the display bytes of the HUD colour (not on its linear light), each channel
    /// limited at the byte range: 1 for the HUD colour; 0 on a shadow quad, which is black.
    pub colour_weight: f32,
    /// On a shadow quad the shadow strength: alpha is this times the swept coverage, also under
    /// the art, which blends over it; 0 on the art's own quad.
    pub shadow: f32,
    /// On a shadow quad where the swept raster lies relative to the quad's raster, in atlas
    /// texels; 0 on the art's own quad.
    pub swept_offset: [f32; 2],
}

impl ArtVertex {
    pub fn desc() -> wgpu::VertexBufferLayout<'static> {
        const ATTRS: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
            0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32, 4 => Float32,
            5 => Float32, 6 => Float32, 7 => Float32x2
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
/// kept), each with its drop shadow, rasterising the frames `art` draws for the first time.
/// [`Self::finish`] puts the shadows beneath the icons.
pub struct ArtBuilder<'a> {
    art: &'a mut HudArt,
    verts: &'a mut Vec<ArtVertex>,
    shadows: Vec<ArtVertex>,
    layout: &'a Layout,
    target: (u32, u32),
}

impl<'a> ArtBuilder<'a> {
    pub fn new(
        art: &'a mut HudArt,
        verts: &'a mut Vec<ArtVertex>,
        layout: &'a Layout,
        target: (u32, u32),
    ) -> Self {
        verts.clear();
        art.make_room();
        Self {
            art,
            verts,
            shadows: Vec::new(),
            layout,
            target,
        }
    }

    /// Draws `frame` with its registration point at the stage point `at`, at its unscaled size
    /// times `size` (the art grows or shrinks about its registration point), and only what lies
    /// inside the framebuffer rectangle `clip`. The quad covers the pixels the frame's bounds
    /// touch, and the shader box-filters each pixel's footprint over the frame's fine raster, so
    /// the art is drawn at its exact size and place. Nothing is drawn while the art is not
    /// prepared for the layout's scale, nor for a size or place that is not a number, nor is
    /// anything rasterised for a frame whose icon and shadow lie wholly outside `clip`. A size more
    /// than [`MAX_SIZE_RATIO`] times smaller than the largest the art is prepared for, and a
    /// raster that cannot be made, are the caller's error to end the game with, as at
    /// [`HudArt::prepare`]; nothing of the frame is drawn then.
    ///
    /// `alpha` is the opacity of the element, icon and shadow alike; `icon_brightness` is the
    /// factor on the display bytes of the icon's colour alone ([`ArtVertex::colour_weight`]), at
    /// the icon's full opacity, so a dimmed icon keeps its black shadow. The shadow is the icon
    /// swept down and right by the prepared shadow offset, on a quad grown right and down to the
    /// pixel the sweep ends in: black right of every right edge and below every bottom edge,
    /// and under the icon itself, where its partly covered rim shows it. It is cut at `clip` like
    /// the icon.
    pub fn frame(
        &mut self,
        frame: ArtFrame,
        at: (f32, f32),
        size: f32,
        alpha: f32,
        icon_brightness: f32,
        clip: PxRect,
    ) -> Result<(), HudArtError> {
        let HudArt {
            clips, prepared, ..
        } = &mut *self.art;
        let Some(prepared) = prepared.as_mut() else {
            return Ok(());
        };
        let scale = self.layout.scale();
        if prepared.spec.scale.to_bits() != scale.to_bits() || !(alpha > 0.0) {
            return Ok(());
        }
        let entry = &clips[frame.clip];
        let framing = prepared.framings[frame.clip];
        let px_per_local = scale * entry.scale * size;
        let registration = self.layout.stage_point(at.0, at.1);
        let finite =
            px_per_local.is_finite() && registration.0.is_finite() && registration.1.is_finite();
        if !finite || px_per_local <= 0.0 {
            return Ok(());
        }
        let texels_per_px = framing.density / px_per_local;
        if !drawable_at(entry.largest(prepared.spec.largest), size) {
            return Err(HudArtError::TooSmall {
                size,
                largest: entry.largest(prepared.spec.largest),
            });
        }
        let [x_min, y_min, x_max, y_max] = entry.bounds;
        let left = registration.0 + x_min * px_per_local;
        let top = registration.1 + y_min * px_per_local;
        let quad = PxRect {
            x: left.floor(),
            y: top.floor(),
            w: (registration.0 + x_max * px_per_local).ceil() - left.floor(),
            h: (registration.1 + y_max * px_per_local).ceil() - top.floor(),
        };
        let shadow_offset = prepared.spec.shadow_offset;
        // Whole pixels, so the pixels the sweep's far edge covers in part are drawn.
        let grown = shadow_offset.ceil();
        let swept = PxRect {
            w: quad.w + grown,
            h: quad.h + grown,
            ..quad
        };
        if crop(swept, [0.0; 4], clip).is_none() {
            return Ok(());
        }
        let rasterise = |source| HudArtError::Rasterise { scale, source };
        let slot = prepared
            .slot(entry, frame.clip, frame.frame)
            .map_err(rasterise)?;
        let lead = framing.lead as f32;
        let fine =
            |px: f32, edge: f32, origin: u32| origin as f32 + lead + (px - edge) * texels_per_px;
        let texels_of = |rect: PxRect| {
            [
                fine(rect.x, left, slot.x),
                fine(rect.y, top, slot.y),
                fine(rect.x + rect.w, left, slot.x),
                fine(rect.y + rect.h, top, slot.y),
            ]
        };
        let look = ArtVertex {
            pos: [0.0; 2],
            texel: [0.0; 2],
            slot: [slot.x, slot.y, slot.x + slot.w, slot.y + slot.h].map(|texel| texel as f32),
            texels_per_px,
            alpha,
            colour_weight: icon_brightness,
            shadow: 0.0,
            swept_offset: [0.0; 2],
        };
        if let Some((icon, icon_texels)) = crop(quad, texels_of(quad), clip) {
            push_quad(self.verts, icon.clip_edges(self.target), icon_texels, look);
        }
        if shadow_offset > 0.0
            && let Some((shadow, shadow_texels)) = crop(swept, texels_of(swept), clip)
        {
            // Whole texels, at most half a texel (1/8 px at the largest size) from the offset.
            let reach = (shadow_offset * texels_per_px).round() as u32;
            let index = entry.first_frame + frame.frame;
            let swept = prepared.swept_slot(index, slot, reach).map_err(rasterise)?;
            let shadow_look = ArtVertex {
                colour_weight: SHADOW,
                shadow: alpha * shadow::ALPHA,
                swept_offset: [
                    swept.x as f32 - slot.x as f32,
                    swept.y as f32 - slot.y as f32,
                ],
                ..look
            };
            push_quad(
                &mut self.shadows,
                shadow.clip_edges(self.target),
                shadow_texels,
                shadow_look,
            );
        }
        Ok(())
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

    use super::super::swept_reference;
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
        alpha: f32,
        brightness: f32,
        clip: PxRect,
    }

    const PLAIN: Look = Look {
        size: 1.0,
        alpha: 1.0,
        brightness: 1.0,
        clip: WHOLE,
    };

    const SHADOW_OFFSET: f32 = 2.0;

    fn spec(scale: f32, shadow_offset: f32) -> RasterSpec {
        RasterSpec {
            scale,
            shadow_offset,
            largest: LargestSizes::UNSCALED,
        }
    }

    /// The test art prepared for `scale` with a shadow of `shadow_offset` pixels.
    fn prepared(scale: f32, shadow_offset: f32) -> HudArt {
        let mut art = art();
        art.prepare(spec(scale, shadow_offset)).unwrap();
        art
    }

    fn draw_all(
        art: &mut HudArt,
        fb: (u32, u32),
        frames: &[(ArtFrame, (f32, f32))],
        look: Look,
    ) -> Vec<ArtVertex> {
        let layout = Layout::hud_stage(fb);
        let mut verts = Vec::new();
        let mut builder = ArtBuilder::new(art, &mut verts, &layout, fb);
        for &(frame, at) in frames {
            builder
                .frame(frame, at, look.size, look.alpha, look.brightness, look.clip)
                .unwrap();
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
        let (icon, shadow) = match (&quads[..], verts.first()) {
            ([], _) => (None, None),
            ([only], Some(first)) if first.shadow > 0.0 => (None, Some(*only)),
            ([icon], _) => (Some(*icon), None),
            ([shadow, icon], _) => (Some(*icon), Some(*shadow)),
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

    fn assert_near(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-3, "{actual} vs {expected}");
    }

    /// The fine texel position a drawn quad maps the framebuffer point `(x, y)` to.
    fn texel_at((rect, texels): (PxRect, [f32; 4]), (x, y): (f32, f32)) -> (f32, f32) {
        (
            texels[0] + (x - rect.x) / rect.w * (texels[2] - texels[0]),
            texels[1] + (y - rect.y) / rect.h * (texels[3] - texels[1]),
        )
    }

    /// The atlas texel the raster of the only frame drawn so far starts at, past its lead.
    fn raster_corner(art: &HudArt) -> (f32, f32) {
        let atlas = art.atlas().unwrap();
        let slot = atlas.slots().first().expect("a raster");
        (slot.x as f32 + 1.0, slot.y as f32 + 1.0)
    }

    /// The fine texels per pixel the vertices of a frame were drawn with.
    fn texels_per_px(verts: &[ArtVertex]) -> f32 {
        verts[0].texels_per_px
    }

    #[test]
    fn at_1280_by_720_a_frame_is_drawn_on_the_pixels_of_its_bounds_from_a_raster_four_times_as_fine()
     {
        let mut art = prepared(1.0, 0.0);
        let frame = player_set(&art);
        let drawn = draw(&mut art, (1280, 720), frame, (640.0, 360.0), PLAIN);
        let icon = drawn.icon.unwrap();
        assert_rect(icon.0, [630.0, 354.0, 20.0, 10.0]);
        assert_eq!(texels_per_px(&drawn.verts), OVERSAMPLE);
        let (x, y) = raster_corner(&art);
        assert_eq!(icon.1, [x, y, x + 80.0, y + 40.0]);
    }

    #[test]
    fn at_1920_by_1080_the_frame_is_one_and_a_half_times_larger() {
        let mut art = prepared(1.5, 0.0);
        let (rect, texels) = icon_at(&mut art, (1920, 1080), (640.0, 360.0), PLAIN);
        assert_rect(rect, [945.0, 531.0, 30.0, 15.0]);
        assert_eq!(
            [texels[2] - texels[0], texels[3] - texels[1]],
            [120.0, 60.0]
        );
    }

    #[test]
    fn a_frame_between_pixels_covers_the_pixels_its_bounds_touch_and_maps_its_bounds_to_the_raster()
    {
        let mut art = prepared(1.5, 0.0);
        let icon = icon_at(&mut art, (1920, 1080), (640.3, 360.3), PLAIN);
        // The bounds from (945.45, 531.45) to (975.45, 546.45).
        assert_rect(icon.0, [945.0, 531.0, 31.0, 16.0]);
        let (x, y) = raster_corner(&art);
        let (left, top) = texel_at(icon, (945.45, 531.45));
        let (right, bottom) = texel_at(icon, (975.45, 546.45));
        for (actual, expected) in [(left, x), (top, y), (right, x + 120.0), (bottom, y + 60.0)] {
            assert!((actual - expected).abs() < 1e-2, "{actual} vs {expected}");
        }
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
    fn marker_clips_are_drawn_with_their_bounds_at_the_marker_height() {
        let mut art = load_with_height(20.0, &[], vec![], &[]);
        art.prepare(spec(1.0, 0.0)).unwrap();
        let frame = art.marker(TWO_FRAME_TYPE, Discovery::Undiscovered).unwrap();
        assert_eq!(art.bounds(frame), [-20.0, -12.0, 20.0, 8.0]);
        let drawn = draw(&mut art, (1280, 720), frame, (640.0, 360.0), PLAIN);
        assert_rect(drawn.icon.unwrap().0, [620.0, 348.0, 40.0, 20.0]);
        assert_eq!(texels_per_px(&drawn.verts), OVERSAMPLE);
    }

    #[test]
    fn the_player_set_clip_is_drawn_at_its_authored_size_whatever_the_marker_height() {
        let mut art = load_with_height(20.0, &[], vec![], &[]);
        art.prepare(spec(1.0, 0.0)).unwrap();
        assert_eq!(art.bounds(player_set(&art)), BOUNDS);
        let (rect, _) = icon_at(&mut art, (1280, 720), (640.0, 360.0), PLAIN);
        assert_rect(rect, [630.0, 354.0, 20.0, 10.0]);
    }

    #[test]
    fn a_frame_drawn_at_another_size_is_drawn_from_the_same_raster_about_its_registration_point() {
        let mut art = prepared(1.0, 0.0);
        let frame = player_set(&art);
        let half = Look { size: 0.5, ..PLAIN };
        let drawn = draw(&mut art, (1280, 720), frame, (640.0, 360.0), half);
        let (rect, texels) = drawn.icon.unwrap();
        assert_rect(rect, [635.0, 357.0, 10.0, 5.0]);
        assert_eq!(texels_per_px(&drawn.verts), 2.0 * OVERSAMPLE);
        assert_eq!([texels[2] - texels[0], texels[3] - texels[1]], [80.0, 40.0]);
    }

    #[test]
    fn the_largest_size_sets_the_raster_s_resolution() {
        let mut art = art();
        let largest = LargestSizes {
            markers: 1.0,
            player_set: 1.5,
        };
        art.prepare(RasterSpec {
            largest,
            ..spec(1.0, 0.0)
        })
        .unwrap();
        for (size, expected) in [(1.5, OVERSAMPLE), (1.0, 1.5 * OVERSAMPLE)] {
            let look = Look { size, ..PLAIN };
            let frame = player_set(&art);
            let drawn = draw(&mut art, (1280, 720), frame, (640.0, 360.0), look);
            assert_near(texels_per_px(&drawn.verts), expected);
        }
        let marker = art.marker(TWO_FRAME_TYPE, Discovery::Discovered).unwrap();
        let drawn = draw(&mut art, (1280, 720), marker, (640.0, 360.0), PLAIN);
        assert_eq!(texels_per_px(&drawn.verts), OVERSAMPLE);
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
        art.prepare(spec(1.5, 0.0)).unwrap();
        assert!(draw(&mut art, (1280, 720), frame, at, PLAIN).icon.is_none());
        assert_eq!(art.atlas().unwrap().slots(), []);
    }

    #[test]
    fn a_frame_is_rasterised_on_its_first_draw_and_kept_for_every_size_and_place() {
        let mut art = prepared(1.0, SHADOW_OFFSET);
        let frame = player_set(&art);
        for (index, size) in [1.0, 0.9, 0.731, 1.0].into_iter().enumerate() {
            let at = (600.0 + index as f32 * 10.37, 360.0 - index as f32 * 0.29);
            draw(&mut art, (1280, 720), frame, at, Look { size, ..PLAIN });
        }
        // The raster and the swept ones of the reaches of 8, 9 and 11 texels (the sizes 1, 0.9
        // and 0.731 at four texels a pixel and a shadow of two).
        assert_eq!(art.atlas().unwrap().slots().len(), 1 + 3);
        let id = hud_marker_clip_id(TWO_FRAME_TYPE);
        for index in 0..2 {
            let other = art.frame(&id, index).unwrap();
            draw(&mut art, (1280, 720), other, (640.0, 360.0), PLAIN);
        }
        assert_eq!(art.atlas().unwrap().slots().len(), 4 + 2 * 2);
    }

    #[test]
    fn a_new_spec_starts_an_empty_atlas_and_the_same_spec_keeps_it() {
        let mut art = art();
        assert!(art.atlas().is_none());
        art.prepare(spec(1.0, SHADOW_OFFSET)).unwrap();
        icon_at(&mut art, (1280, 720), (640.0, 360.0), PLAIN);
        let drawn = art.atlas().unwrap().id();
        art.prepare(spec(1.0, SHADOW_OFFSET)).unwrap();
        assert_eq!(art.atlas().unwrap().id(), drawn);
        assert_eq!(art.atlas().unwrap().slots().len(), 2);
        let larger = RasterSpec {
            largest: LargestSizes {
                markers: 1.5,
                player_set: 1.0,
            },
            ..spec(1.0, SHADOW_OFFSET)
        };
        for other in [spec(2.0, SHADOW_OFFSET), spec(2.0, 3.0), larger] {
            let before = art.atlas().unwrap().id();
            art.prepare(other).unwrap();
            let atlas = art.atlas().unwrap();
            assert!(atlas.id() > before, "{other:?}");
            assert_eq!(atlas.slots(), [], "{other:?}");
        }
    }

    #[test]
    fn a_scale_the_art_cannot_be_rasterised_at_is_an_error_naming_it() {
        let mut art = prepared(1.0, 0.0);
        let error = art.prepare(spec(10_000.0, 0.0)).unwrap_err();
        assert!(
            matches!(error, HudArtError::Rasterise { scale, source: AtlasError::Raster(_) } if scale == 10_000.0),
            "{error}"
        );
        assert!(error.to_string().contains("10000"), "{error}");
    }

    #[test]
    fn a_spec_that_is_not_finite_and_positive_is_refused() {
        let mut art = art();
        let zero_size = RasterSpec {
            largest: LargestSizes {
                markers: 0.0,
                player_set: 1.0,
            },
            ..spec(1.0, 0.0)
        };
        for bad in [
            spec(0.0, 0.0),
            spec(f32::NAN, 0.0),
            spec(1.0, -1.0),
            spec(1.0, f32::INFINITY),
            zero_size,
        ] {
            let error = art.prepare(bad).unwrap_err();
            assert!(
                matches!(error, HudArtError::Spec { .. }),
                "{bad:?}: {error}"
            );
        }
        assert!(art.atlas().is_none());
    }

    #[test]
    fn a_size_beyond_the_footprint_the_shader_filters_is_an_error_of_the_frame_and_draws_nothing() {
        let mut art = prepared(1.0, SHADOW_OFFSET);
        let frame = player_set(&art);
        let layout = Layout::hud_stage((1280, 720));
        let mut verts = Vec::new();
        let mut builder = ArtBuilder::new(&mut art, &mut verts, &layout, (1280, 720));
        let smallest = 1.001 / MAX_SIZE_RATIO;
        builder
            .frame(frame, (640.0, 360.0), smallest, 1.0, 1.0, WHOLE)
            .unwrap();
        let error = builder
            .frame(
                frame,
                (640.0, 360.0),
                0.99 / MAX_SIZE_RATIO,
                1.0,
                1.0,
                WHOLE,
            )
            .unwrap_err();
        assert!(
            matches!(error, HudArtError::TooSmall { largest, .. } if largest == 1.0),
            "{error}"
        );
        builder.finish();
        assert_eq!(verts.len(), 2 * 6, "the frame at the smallest size alone");
    }

    #[test]
    fn every_frame_gets_its_own_raster_holding_its_own_coverage() {
        let mut art = prepared(1.0, 0.0);
        let id = hud_marker_clip_id(TWO_FRAME_TYPE);
        let mut inks = Vec::new();
        for frame in 0..2 {
            let frame = art.frame(&id, frame).unwrap();
            draw(&mut art, (1280, 720), frame, (640.0, 360.0), PLAIN);
            let atlas = art.atlas().unwrap();
            let slot = atlas.slots()[atlas.slots().len() - 1];
            let width = atlas.size().0;
            let ink: f32 = (slot.y..slot.y + slot.h)
                .flat_map(|y| (slot.x..slot.x + slot.w).map(move |x| (x, y)))
                .map(|(x, y)| f32::from(atlas.texels()[(y * width + x) as usize]) / 255.0)
                .sum();
            inks.push(ink / (OVERSAMPLE * OVERSAMPLE));
        }
        // 20 x 10 and 10 x 10 stage pixels at one pixel each.
        assert!((inks[0] - 200.0).abs() < 0.5, "{inks:?}");
        assert!((inks[1] - 100.0).abs() < 0.5, "{inks:?}");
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
        let art = HudArt::load(&library, types.iter().copied(), marker_height).unwrap();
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
    }

    /// Every compass and player-set clip the install's art manifest holds.
    fn installed_art() -> HudArt {
        let install = std::env::var(crate::assets::INSTALL_DIR_VAR).expect("OPENFO4_INSTALL_DIR");
        let root = format!("{install}/{}", crate::assets::layout::ASSETS_DIR);
        let library = ArtLibrary::load(std::path::Path::new(&root)).unwrap();
        let types: Vec<u16> = (0..=u16::MAX)
            .filter(|&marker_type| library.clip(&hud_marker_clip_id(marker_type)).is_some())
            .collect();
        let marker_height = crate::rendering::hud::CompassMarkerSettings::original().height();
        HudArt::load(&library, types, marker_height).unwrap()
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installed art manifest"]
    fn every_installed_frame_rasterises_at_every_scale_and_its_raster_s_memory_is_printed() {
        let mut art = installed_art();
        let largest = crate::rendering::hud::CompassMarkerLaws::without_records().largest_sizes();
        let frames: Vec<ArtFrame> = art
            .by_id
            .values()
            .flat_map(|&clip| {
                (0..art.clips[clip].frames.len()).map(move |frame| ArtFrame { clip, frame })
            })
            .collect();
        for (fb, scale) in [
            ((1280, 720), 1.0),
            ((1600, 900), 1.25),
            ((1920, 1080), 1.5),
            ((2560, 1440), 2.0),
        ] {
            let layout = Layout::hud_stage(fb);
            art.prepare(RasterSpec {
                scale,
                shadow_offset: layout.s(shadow::QUAD_OFFSET_STAGE_PX),
                largest,
            })
            .unwrap();
            let mut verts = Vec::new();
            let mut builder = ArtBuilder::new(&mut art, &mut verts, &layout, fb);
            for &frame in &frames {
                builder
                    .frame(frame, (640.0, 360.0), 1.0, 1.0, 1.0, WHOLE)
                    .unwrap();
            }
            builder.finish();
            let atlas = art.atlas().unwrap();
            // Each frame's raster and its swept one, all at one reach.
            assert_eq!(atlas.slots().len(), 2 * frames.len());
            let texels: u32 = atlas.slots().iter().map(|slot| slot.w * slot.h).sum();
            let bytes_per_frame = f64::from(texels) / frames.len() as f64;
            println!(
                "{fb:?}: {} frames, {:.0} KiB of rasters a frame, atlas {:?} ({:.1} MiB)",
                frames.len(),
                bytes_per_frame / 1024.0,
                atlas.size(),
                f64::from(atlas.size().0 * atlas.size().1) / (1024.0 * 1024.0),
            );
        }
    }

    /// How far a screen pixel's swept coverage may differ from the union of the art's fine
    /// coverage shifted over the reach, at the reach of 1920 x 1080, 8 texels, where it needs no
    /// rounding: the coverage is kept in bytes, and the geometric coverage the art is swept from
    /// is rounded to one.
    const INSTALLED_SWEPT_ERROR: f32 = 0.01;

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installed art manifest"]
    fn every_installed_frame_s_swept_shadow_is_the_union_of_the_art_shifted_over_the_reach() {
        let mut art = installed_art();
        let fb = (1920, 1080);
        art.prepare(RasterSpec {
            scale: 1.5,
            shadow_offset: Layout::hud_stage(fb).s(shadow::QUAD_OFFSET_STAGE_PX),
            largest: crate::rendering::hud::CompassMarkerLaws::without_records().largest_sizes(),
        })
        .unwrap();
        let prepared = art.prepared.as_ref().unwrap();
        // The rasters are made for the largest size, at `OVERSAMPLE` texels a pixel.
        let sweep = prepared.spec.shadow_offset * OVERSAMPLE;
        let per_px = OVERSAMPLE as usize;
        let (mut worst, mut art_worst) = (0.0_f32, 0.0_f32);
        let (mut art_off, mut frames) = (0_usize, 0_usize);
        for (clip, &framing) in art.clips.iter().zip(&prepared.framings) {
            for tree in &clip.frames {
                let raster = fine_raster::rasterise(tree, clip.bounds, framing).unwrap();
                let size = (raster.width as usize, raster.height as usize);
                let lead = framing.lead as usize;
                let means =
                    |texels: &[f32]| swept_reference::pixel_means(texels, size, lead, per_px).2;
                let made: Vec<f32> =
                    fine_raster::swept(&fine_raster::geometric(&raster), sweep.round() as u32)
                        .coverage
                        .iter()
                        .map(|&byte| f32::from(byte) / 255.0)
                        .collect();
                let of_coverage = swept_reference::union_of_fine_coverage(&raster, sweep);
                let (error, _) =
                    swept_reference::differences(&means(&made), &means(&of_coverage), 0.0);
                worst = worst.max(error);
                let of_art =
                    swept_reference::union_of_art(tree, clip.bounds, framing, sweep).unwrap();
                let (error, off) =
                    swept_reference::differences(&means(&made), &means(&of_art), 0.2);
                art_worst = art_worst.max(error);
                art_off += off;
                frames += 1;
            }
        }
        println!(
            "{frames} frames, per screen pixel: worst {worst} from the union of the fine coverage; \
             {art_worst} from the union of the art drawn {} times as fine, {art_off} pixels off by more than 0.2",
            swept_reference::ART_SUBTEXELS
        );
        assert!(worst <= INSTALLED_SWEPT_ERROR, "worst pixel error {worst}");
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installed art manifest"]
    fn the_cost_of_a_first_draw_of_every_installed_frame_is_printed() {
        let mut art = installed_art();
        let fb = (1920, 1080);
        let layout = Layout::hud_stage(fb);
        art.prepare(RasterSpec {
            scale: 1.5,
            shadow_offset: layout.s(shadow::QUAD_OFFSET_STAGE_PX),
            largest: crate::rendering::hud::CompassMarkerLaws::without_records().largest_sizes(),
        })
        .unwrap();
        let reach = (layout.s(shadow::QUAD_OFFSET_STAGE_PX) * OVERSAMPLE).round() as u32;
        let prepared = art.prepared.as_mut().unwrap();
        let (mut raster_ms, mut sweep_ms) = (Vec::new(), Vec::new());
        for (clip_index, clip) in art.clips.iter().enumerate() {
            for frame in 0..clip.frames.len() {
                let start = std::time::Instant::now();
                let slot = prepared.slot(clip, clip_index, frame).unwrap();
                raster_ms.push(start.elapsed().as_secs_f64() * 1e3);
                let start = std::time::Instant::now();
                prepared
                    .swept_slot(clip.first_frame + frame, slot, reach)
                    .unwrap();
                sweep_ms.push(start.elapsed().as_secs_f64() * 1e3);
            }
        }
        let summary = |name: &str, times: &mut Vec<f64>| {
            times.sort_by(f64::total_cmp);
            let mean = times.iter().sum::<f64>() / times.len() as f64;
            println!(
                "{name}: {} frames, mean {mean:.2} ms, median {:.2} ms, max {:.2} ms",
                times.len(),
                times[times.len() / 2],
                times[times.len() - 1],
            );
        };
        summary("raster", &mut raster_ms);
        summary("sweep", &mut sweep_ms);
    }

    /// How many sizes between the smallest and the largest one a frame is drawn at: enough that
    /// every reach in whole texels of the range is made.
    const SIZE_STEPS: u32 = 2000;

    /// How many frames one draw shows, taking turns: far more than the compass has markers.
    const FRAMES_PER_DRAW: usize = 24;

    /// Asserts that the icon and the swept shadow raster of every quad of `verts` lie in `atlas`.
    fn assert_quads_in_atlas(atlas: &Atlas, verts: &[ArtVertex]) {
        for vert in verts {
            let [x0, y0, x1, y1] = vert.slot.map(|texel| texel as u32);
            let own = Slot {
                x: x0,
                y: y0,
                w: x1 - x0,
                h: y1 - y0,
            };
            assert!(atlas.slots().contains(&own), "{own:?} is not in the atlas");
            if vert.shadow > 0.0 {
                let swept = Slot {
                    x: (x0 as f32 + vert.swept_offset[0]) as u32,
                    y: (y0 as f32 + vert.swept_offset[1]) as u32,
                    ..own
                };
                assert!(
                    atlas.slots().contains(&swept),
                    "{swept:?} is not in the atlas"
                );
            }
        }
    }

    /// Draws every frame of `art`, prepared for `fb`, [`FRAMES_PER_DRAW`] frames at a time over
    /// [`SIZE_STEPS`] sizes from the smallest of its clip (`smallest` of whether the clip is the
    /// player-set marker's) to the largest it is prepared for, and returns the number of rasters
    /// the atlas holds at the end.
    fn draw_every_frame_at_every_size(
        art: &mut HudArt,
        fb: (u32, u32),
        smallest: impl Fn(bool) -> f32,
    ) -> Result<usize, HudArtError> {
        let layout = Layout::hud_stage(fb);
        let largest = art.prepared.as_ref().unwrap().spec.largest;
        let frames: Vec<(ArtFrame, f32, f32)> = art
            .clips
            .iter()
            .enumerate()
            .flat_map(|(clip, entry)| {
                let (low, high) = (smallest(entry.player_set), entry.largest(largest));
                (0..entry.frames.len()).map(move |frame| (ArtFrame { clip, frame }, low, high))
            })
            .collect();
        let mut verts = Vec::new();
        for step in 0..=SIZE_STEPS {
            let along = step as f32 / SIZE_STEPS as f32;
            let mut builder = ArtBuilder::new(art, &mut verts, &layout, fb);
            let first = step as usize * FRAMES_PER_DRAW % frames.len();
            for &(frame, low, high) in frames.iter().cycle().skip(first).take(FRAMES_PER_DRAW) {
                let size = low + (high - low) * along;
                builder.frame(frame, (640.0, 360.0), size, 1.0, 1.0, WHOLE)?;
            }
            builder.finish();
            assert_quads_in_atlas(art.atlas().unwrap(), &verts);
        }
        Ok(art.atlas().unwrap().slots().len())
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installed art manifest"]
    fn every_installed_frame_is_drawn_at_every_size_the_marker_laws_make_at_1080p_and_4k() {
        let laws = crate::rendering::hud::CompassMarkerLaws::without_records();
        let largest = laws.largest_sizes();
        let smallest = |player_set| {
            if player_set {
                laws.player_set.min_share
            } else {
                1.0
            }
        };
        for fb in [(1920, 1080), (3840, 2160)] {
            let mut art = installed_art();
            let layout = Layout::hud_stage(fb);
            art.prepare(RasterSpec {
                scale: layout.scale(),
                shadow_offset: layout.s(shadow::QUAD_OFFSET_STAGE_PX),
                largest,
            })
            .unwrap();
            let made = draw_every_frame_at_every_size(&mut art, fb, smallest);
            let atlas = art.atlas().unwrap();
            println!(
                "{fb:?}: {} frames, atlas {} of size {:?} holds {} rasters, result {:?}",
                art.prepared.as_ref().unwrap().slots.len(),
                atlas.id(),
                atlas.size(),
                atlas.slots().len(),
                made.as_ref().map_err(ToString::to_string),
            );
            made.unwrap();
        }
    }

    #[test]
    fn a_frame_drawn_at_every_size_down_to_the_size_ratio_limit_is_drawn_whole() {
        let fb = (3840, 2160);
        let layout = Layout::hud_stage(fb);
        let mut art = art();
        art.prepare(RasterSpec {
            scale: layout.scale(),
            shadow_offset: layout.s(shadow::QUAD_OFFSET_STAGE_PX),
            largest: LargestSizes {
                markers: MAX_SIZE_RATIO,
                player_set: MAX_SIZE_RATIO,
            },
        })
        .unwrap();
        let made = draw_every_frame_at_every_size(&mut art, fb, |_| 1.0);
        let atlas = art.atlas().unwrap();
        println!(
            "atlas {} of size {:?} holds {} rasters, result {:?}",
            atlas.id(),
            atlas.size(),
            atlas.slots().len(),
            made.as_ref().map_err(ToString::to_string),
        );
        made.unwrap();
        // More rasters were made over the sizes than the atlas holds at once.
        assert!(art.atlas().unwrap().id() > 1);
    }

    /// The atlas coverage at the centre of the icon `icon` drew.
    fn centre_coverage(art: &HudArt, icon: (PxRect, [f32; 4])) -> u8 {
        let atlas = art.atlas().unwrap();
        let (rect, _) = icon;
        let (x, y) = texel_at(icon, (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0));
        atlas.texels()[y as usize * atlas.size().0 as usize + x as usize]
    }

    #[test]
    fn a_draw_after_an_atlas_clear_draws_its_icons_from_the_new_atlas_with_the_coverage_they_had() {
        let fb = (3840, 2160);
        let layout = Layout::hud_stage(fb);
        let mut art = art();
        art.prepare(RasterSpec {
            scale: layout.scale(),
            shadow_offset: layout.s(shadow::QUAD_OFFSET_STAGE_PX),
            largest: LargestSizes {
                markers: MAX_SIZE_RATIO,
                player_set: MAX_SIZE_RATIO,
            },
        })
        .unwrap();
        let frame = player_set(&art);
        let at = (640.0, 360.0);
        let reference = Look { size: 2.0, ..PLAIN };

        let icon = draw(&mut art, fb, frame, at, reference)
            .icon
            .expect("an icon");
        let coverage_before = centre_coverage(&art, icon);
        assert!(coverage_before > 0, "the icon's centre is not painted");
        let id_before = art.atlas().unwrap().id();

        let every_frame: Vec<(ArtFrame, (f32, f32))> = (0..art.clips.len())
            .flat_map(|clip| {
                (0..art.clips[clip].frames.len())
                    .map(move |index| (ArtFrame { clip, frame: index }, at))
            })
            .collect();
        let cleared = (0..=SIZE_STEPS).any(|step| {
            let size = 1.0 + (MAX_SIZE_RATIO - 1.0) * step as f32 / SIZE_STEPS as f32;
            draw_all(&mut art, fb, &every_frame, Look { size, ..PLAIN });
            art.atlas().unwrap().id() != id_before
        });
        assert!(cleared, "the sizes never cleared the atlas");

        let icons = [
            (frame, at),
            (frame, (900.0, 500.0)),
            (frame, (300.0, 200.0)),
        ];
        let verts = draw_all(&mut art, fb, &icons, reference);
        assert_quads_in_atlas(art.atlas().unwrap(), &verts);
        let icon = draw(&mut art, fb, frame, at, reference)
            .icon
            .expect("an icon");
        assert_eq!(centre_coverage(&art, icon), coverage_before);
    }

    #[test]
    fn the_shader_filters_one_texel_more_than_the_most_texels_a_pixel_spans() {
        let shader = include_str!("../shaders/hud_art.wgsl");
        let declared: i32 = shader
            .lines()
            .find_map(|line| line.strip_prefix("const MAX_FOOTPRINT_TEXELS: i32 = "))
            .and_then(|rest| rest.strip_suffix(';'))
            .expect("hud_art.wgsl declares MAX_FOOTPRINT_TEXELS")
            .parse()
            .expect("MAX_FOOTPRINT_TEXELS is an integer literal");
        assert_eq!(declared as f32, MAX_TEXELS_PER_PX + 1.0);
    }

    #[test]
    fn a_size_is_drawable_up_to_exactly_the_size_ratio_limit_below_the_largest() {
        let largest = 2.0 * MAX_SIZE_RATIO;
        assert!(drawable_at(largest, 2.0));
        assert!(drawable_at(largest, 1.0 + 1.0));
        assert!(!drawable_at(f32::from_bits(largest.to_bits() + 1), 2.0));
    }

    #[test]
    fn a_shadow_reads_the_swept_raster_of_its_frame_made_once_for_each_reach_in_whole_texels() {
        let mut art = prepared(1.0, 1.6);
        let frame = player_set(&art);
        let drawn = draw(&mut art, (1280, 720), frame, (640.0, 360.0), PLAIN);
        // 6.4 texels at four a pixel.
        let reach = 6;
        let atlas = art.atlas().unwrap();
        let [own, swept] = atlas.slots() else {
            panic!("a raster and its swept one, got {:?}", atlas.slots());
        };
        assert_eq!(
            atlas.raster(*swept),
            fine_raster::swept(&fine_raster::geometric(&atlas.raster(*own)), reach)
        );
        let offset = [swept.x as f32 - own.x as f32, swept.y as f32 - own.y as f32];
        assert!(drawn.verts[..6].iter().all(|v| v.swept_offset == offset));
        assert!(drawn.verts[6..].iter().all(|v| v.swept_offset == [0.0; 2]));
        // The same reach again, from another place, makes nothing; another one makes a raster.
        draw(&mut art, (1280, 720), frame, (700.0, 360.0), PLAIN);
        assert_eq!(art.atlas().unwrap().slots().len(), 2);
        let layout = Layout::hud_stage((1280, 720));
        let mut verts = Vec::new();
        let mut builder = ArtBuilder::new(&mut art, &mut verts, &layout, (1280, 720));
        builder
            .frame(frame, (640.0, 360.0), 0.5, 1.0, 1.0, WHOLE)
            .unwrap();
        builder.finish();
        assert_eq!(art.atlas().unwrap().slots().len(), 3);
    }

    #[test]
    fn the_shadow_is_one_quad_beneath_every_icon_grown_right_and_down_by_the_offset_in_black() {
        let mut art = prepared(1.0, SHADOW_OFFSET);
        let frame = player_set(&art);
        let half = Look {
            alpha: 0.5,
            ..PLAIN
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
            let grown = SHADOW_OFFSET * OVERSAMPLE;
            assert_eq!(*shadow_texels, [left, top, right + grown, bottom + grown]);
        }
        assert!(shadow_verts.iter().all(|v| v.colour_weight == 0.0
            && v.alpha == 0.5
            && v.shadow == 0.5 * shadow::ALPHA
            && v.swept_offset != [0.0; 2]));
        assert!(icon_verts.iter().all(|v| v.colour_weight == 1.0
            && v.alpha == 0.5
            && v.shadow == 0.0
            && v.swept_offset == [0.0; 2]));
        for (shadow, icon) in shadow_verts.chunks(6).zip(icon_verts.chunks(6)) {
            assert_eq!(
                shadow[0].slot, icon[0].slot,
                "the shadow reads the icon's raster"
            );
        }
    }

    #[test]
    fn a_shadow_offset_between_pixels_grows_the_quad_to_the_pixel_it_ends_in() {
        let mut art = prepared(1.0, 1.6);
        let frame = player_set(&art);
        let drawn = draw(&mut art, (1280, 720), frame, (640.0, 360.0), PLAIN);
        let (icon, shadow) = (drawn.icon.unwrap().0, drawn.shadow.unwrap().0);
        assert_rect(shadow, [icon.x, icon.y, icon.w + 2.0, icon.h + 2.0]);
    }

    #[test]
    fn without_an_offset_there_is_no_shadow() {
        let mut art = prepared(1.0, 0.0);
        let frame = player_set(&art);
        let drawn = draw(&mut art, (1280, 720), frame, (640.0, 360.0), PLAIN);
        assert!(drawn.shadow.is_none());
        assert_eq!(drawn.verts.len(), 6);
    }

    fn clip_from(left: f32, right: f32) -> PxRect {
        PxRect {
            x: left,
            y: 0.0,
            w: right - left,
            h: 720.0,
        }
    }

    /// The player-set frame at the stage centre, with a shadow, cut at `clip`, and the atlas.
    fn drawn_clipped(clip: PxRect) -> (Drawn, HudArt) {
        let mut art = prepared(1.0, SHADOW_OFFSET);
        let frame = player_set(&art);
        let drawn = draw(
            &mut art,
            (1280, 720),
            frame,
            (640.0, 360.0),
            Look { clip, ..PLAIN },
        );
        (drawn, art)
    }

    /// The icon's quad uncut: 630 to 650 across.
    const ICON_LEFT: f32 = 630.0;
    const ICON_RIGHT: f32 = 650.0;

    #[test]
    fn the_builder_crops_a_frame_to_the_clip_rectangle_with_the_texels_of_what_is_left() {
        let (whole, _) = drawn_clipped(WHOLE);
        let whole = whole.icon.unwrap();
        let (cut, _) = drawn_clipped(clip_from(0.0, ICON_LEFT + 5.0));
        let (rect, texels) = cut.icon.unwrap();
        assert_rect(rect, [ICON_LEFT, whole.0.y, 5.0, whole.0.h]);
        let span = 5.0 * OVERSAMPLE;
        assert_eq!(
            texels,
            [whole.1[0], whole.1[1], whole.1[0] + span, whole.1[3]]
        );
    }

    #[test]
    fn a_frame_and_shadow_wholly_beyond_the_clip_edge_draw_nothing_and_rasterise_nothing() {
        let (left_of, art) = drawn_clipped(clip_from(0.0, ICON_LEFT));
        assert_eq!(left_of.verts, []);
        assert_eq!(art.atlas().unwrap().slots(), []);
        let beyond_the_shadow = ICON_RIGHT + SHADOW_OFFSET;
        let (right_of, art) = drawn_clipped(clip_from(beyond_the_shadow, 1280.0));
        assert_eq!(right_of.verts, []);
        assert_eq!(art.atlas().unwrap().slots(), []);
    }

    #[test]
    fn an_icon_just_left_of_the_clip_still_draws_the_part_of_its_shadow_inside_it() {
        let (drawn, art) = drawn_clipped(clip_from(ICON_RIGHT + 1.0, 1280.0));
        assert!(drawn.icon.is_none());
        let (shadow, texels) = drawn.shadow.expect("the shadow's last pixel");
        assert_rect(shadow, [ICON_RIGHT + 1.0, 354.0, 1.0, 12.0]);
        let (x, _) = raster_corner(&art);
        assert_eq!(texels[0], x + 21.0 * OVERSAMPLE);
    }

    #[test]
    fn the_shadow_is_cut_at_the_clip_edge_like_the_icon() {
        let (whole, _) = drawn_clipped(WHOLE);
        let (uncut, uncut_texels) = whole.shadow.unwrap();
        let edge = uncut.x + uncut.w - 1.0;
        let (cut, _) = drawn_clipped(clip_from(0.0, edge));
        let (cut, texels) = cut.shadow.unwrap();
        assert_rect(cut, [uncut.x, uncut.y, edge - uncut.x, uncut.h]);
        assert_eq!(texels[2], uncut_texels[2] - OVERSAMPLE);
    }

    #[test]
    fn the_brightness_is_a_colour_factor_on_the_icon_alone_and_the_shadow_stays_black_at_the_alpha_of_the_element()
     {
        for brightness in [0.4, 1.0, 1.1] {
            let mut art = prepared(1.0, SHADOW_OFFSET);
            let frame = player_set(&art);
            let look = Look {
                brightness,
                ..PLAIN
            };
            let verts = draw(&mut art, (1280, 720), frame, (640.0, 360.0), look).verts;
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
    fn the_shadow_of_a_scaled_icon_follows_the_scaled_bounds() {
        let mut art = prepared(1.0, SHADOW_OFFSET);
        let frame = player_set(&art);
        let look = Look { size: 1.4, ..PLAIN };
        let big = draw(&mut art, (1280, 720), frame, (640.0, 360.0), look);
        let (icon, shadow) = (big.icon.unwrap().0, big.shadow.unwrap().0);
        // The bounds from (626, 351.6) to (654, 365.6).
        assert_rect(icon, [626.0, 351.0, 28.0, 15.0]);
        assert_rect(shadow, [626.0, 351.0, 30.0, 17.0]);
    }
}
