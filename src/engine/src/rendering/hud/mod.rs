//! The native HUD overlay: a custom screen-space wgpu pass that composites HP/AP
//! meters, the crosshair and the compass on top of the 3D scene. It is the custom-wgpu half
//! of the HUD design: a single vertex-colored
//! triangle pipeline whose output is multiplied by a global tint uniform (FO4's
//! white-art * Pip-Boy-green model), plus textured quads of white mask art from the art manifest
//! ([`art`]) under the same tint. The pass is color-only with no depth — it
//! slots in after `HiZ` generation and before the egui debug pass in
//! [`crate::rendering`]. It draws into the view of the surface without sRGB encoding, as the HUD
//! blends on display values ([`pipeline`]).
//!
//! Every geometry, font and string value comes from the converted `HUDMenu` movie
//! ([`LAYOUT_KEYS`]); the native engine supplies the meter fill fractions and the tint.

mod art;
mod art_pipeline;
mod atlas;
mod backdrop;
mod bracket;
mod clip;
mod compass;
mod compass_distance;
mod compass_icons;
mod compass_letters;
mod compass_marker_laws;
mod compass_marker_settings;
mod compass_panel;
mod compass_range;
mod compass_strip;
mod crosshair;
mod fade;
pub mod field_text;
mod fine_raster;
mod hint_row;
pub(crate) mod layout;
mod message_list;
mod messages;
mod meters;
pub(crate) mod pipeline;
pub(crate) mod quad;
mod quick_container;
mod rollover;
pub(crate) mod shadow;
pub(crate) mod shape;
#[cfg(test)]
mod swept_reference;
mod text_face;
pub(crate) mod warning;

use std::sync::Arc;

use crate::rendering::game_settings::SafeZone;
use crate::rendering::gpu_profiler::{GpuPass, GpuProfiler, SpanPart};
use crate::rendering::post::tonemap::ui_gamma_format;
use crate::rendering::rollover_prompt::RolloverPrompt;
use crate::rendering::ui_colour::UiTint;
use crate::rendering::ui_fonts::UiFonts;
use crate::sim::quick_loot::QuickLootSnapshot;
use crate::sim::{CrosshairState, HudSnapshot};
use crate::ui_layout::{ModuleKeys, UiLayout, UiLayoutError};
use art::{ArtBuilder, ArtVertex, RasterSpec};
pub use art::{HudArt, HudArtError};
use art_pipeline::{AtlasTexture, HudArtPipeline};
use compass::CompassSpec;
use compass_icons::IconPlace;
pub(in crate::rendering) use compass_marker_laws::{
    CompassMarkerConfig, CompassMarkerLaws, load_marker_laws,
};
pub use compass_marker_settings::CompassMarkerSettings;
pub(in crate::rendering) use compass_range::{
    MarkerDistances, load_icon_fade_start, load_location_range,
};
use crosshair::{CrosshairSpec, CrosshairWidget};
use field_text::{FieldText, TextExtent, TextItem};
use layout::{Anchor, Layout};
use messages::{MessagesSpec, MessagesWidget, OBSERVED};
use meters::{AP_KEYS, HP_KEYS, MeterSpec};
use pipeline::{HudColours, HudPipeline};
use quad::{HudVertex, QuadBuilder};
use quick_container::{QuickContainerSpec, QuickContainerWidget};
use rollover::{RolloverSpec, RolloverWidget};

/// How the HUD's text colours are handed to glyphon: the colours are display values already
/// (`UiTint::text_rgba`) and the pass draws into a view without sRGB encoding, so the web mode
/// writes them as they are.
const TEXT_COLOUR_MODE: glyphon::ColorMode = glyphon::ColorMode::Web;

const INITIAL_VBUF_VERTS: u64 = 1024;
/// Room for the art quads of a full compass before the buffer has to grow.
const INITIAL_ART_VBUF_VERTS: u64 = 256;
/// The compass panel is one quad.
const PANEL_VERTS: u64 = 6;

/// Every layout key the HUD reads, and that the movie's pieces fit together as the HUD needs.
fn validate(layout: &UiLayout) -> Result<(), UiLayoutError> {
    HudSpec::resolve(layout).map(drop)
}

pub static LAYOUT_KEYS: ModuleKeys = ModuleKeys {
    keys: &[
        &HP_KEYS,
        &AP_KEYS,
        &meters::SET_TEXT,
        &crosshair::KEYS,
        &compass::KEYS,
        &compass_letters::KEYS,
        &compass_distance::KEYS,
        &rollover::KEYS,
        &quick_container::KEYS,
        &messages::KEYS,
    ],
    resolve: validate,
};

/// The HUD's values from the layout, resolved once.
struct HudSpec {
    stage: (f32, f32),
    hp: MeterSpec,
    ap: MeterSpec,
    crosshair: CrosshairSpec,
    compass: CompassSpec,
    rollover: RolloverSpec,
    quick_container: QuickContainerSpec,
    messages: MessagesSpec,
}

impl HudSpec {
    fn resolve(layout: &UiLayout) -> Result<Self, UiLayoutError> {
        let stage = layout.movie(meters::MOVIE)?.stage().rect;
        let [xmin, ymin, xmax, ymax] = stage;
        if xmin != 0.0 || ymin != 0.0 {
            return Err(UiLayoutError::unresolved(
                meters::MOVIE,
                "stage",
                format!("the stage starts at ({xmin}, {ymin}), not at the origin"),
            ));
        }
        Ok(Self {
            stage: (xmax, ymax),
            hp: MeterSpec::resolve(layout, &HP_KEYS, Anchor::Bl, stage)?,
            ap: MeterSpec::resolve(layout, &AP_KEYS, Anchor::Br, stage)?,
            crosshair: CrosshairSpec::resolve(layout)?,
            compass: CompassSpec::resolve(layout)?,
            rollover: RolloverSpec::resolve(layout)?,
            quick_container: QuickContainerSpec::resolve(layout)?,
            messages: MessagesSpec::resolve(layout)?,
        })
    }
}

/// What the HUD shows of the target under the crosshair: the rollover prompt, or the quick-loot
/// list of a container in its place.
#[derive(Clone, Debug, Default)]
pub(in crate::rendering) struct AimedHud<'a> {
    pub prompt: Option<&'a RolloverPrompt>,
    pub quick_loot: Option<QuickLootSnapshot<'a>>,
}

/// What the HUD shows: all of it, or only the message list over the open Pip-Boy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HudScope {
    Full,
    OverPipboy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HudPart {
    Meters,
    Crosshair,
    Compass,
    Rollover,
    QuickContainer,
    Messages,
}

impl HudScope {
    fn shows(self, part: HudPart) -> bool {
        match self {
            Self::Full => true,
            Self::OverPipboy => part == HudPart::Messages,
        }
    }
}

/// The HUD without the GPU: what is shown, laid out and as vertices, and the clocks that move it.
struct HudScene {
    /// Retained, cleared+refilled each frame (capacity preserved).
    verts: Vec<HudVertex>,
    /// The textured quads, drawn beneath `verts`; retained like them.
    art_verts: Vec<ArtVertex>,
    /// The compass panel, drawn beneath everything else; retained like `verts`.
    panel_verts: Vec<HudVertex>,
    /// The art the widgets draw, once [`HudRenderer::install_art`] has loaded it.
    art: Option<InstalledArt>,
    stage: (f32, f32),
    hp: MeterSpec,
    ap: MeterSpec,
    tint: UiTint,
    crosshair: CrosshairWidget,
    compass: CompassSpec,
    /// The margins the compass's group is locked inside.
    safe_zone: SafeZone,
    /// The `bShowCompass` preference, fixed for the run.
    show_compass: bool,
    compass_markers: CompassMarkerSettings,
    /// The compass letters of the last frame, retained so unchanged text is not prepared again.
    compass_items: Vec<TextItem>,
    /// The compass icons of the frame; retained like `verts`.
    icon_places: Vec<IconPlace>,
    rollover: RolloverWidget,
    quick_container: QuickContainerWidget,
    messages: MessagesWidget,
    /// The labels for the framebuffer size they were built for.
    labels: Vec<TextItem>,
    labels_for: (u32, u32),
    /// What the text pass draws, as composed for `text_scope`: the items of the other widgets,
    /// then the compass's, which start at `compass_start`.
    text_items: Vec<TextItem>,
    compass_start: usize,
    text_scope: Option<HudScope>,
    fb: (u32, u32),
    /// Whether the HUD is shown this frame (false until the player has spawned,
    /// so meters and crosshair appear/disappear together — FO4 hides the HUD
    /// until the player is loaded).
    visible: bool,
}

impl HudScene {
    fn new(
        spec: HudSpec,
        layout: &Arc<UiLayout>,
        tint: UiTint,
        safe_zone: SafeZone,
        show_compass: bool,
        compass_markers: CompassMarkerSettings,
    ) -> Self {
        Self {
            verts: Vec::with_capacity(INITIAL_VBUF_VERTS as usize),
            art_verts: Vec::with_capacity(INITIAL_ART_VBUF_VERTS as usize),
            panel_verts: Vec::new(),
            art: None,
            stage: spec.stage,
            hp: spec.hp,
            ap: spec.ap,
            tint,
            crosshair: CrosshairWidget::new(spec.crosshair),
            compass: spec.compass,
            safe_zone,
            show_compass,
            compass_markers,
            compass_items: Vec::new(),
            icon_places: Vec::new(),
            rollover: RolloverWidget::new(spec.rollover, Arc::clone(layout)),
            quick_container: QuickContainerWidget::new(spec.quick_container, Arc::clone(layout)),
            messages: MessagesWidget::new(spec.messages, OBSERVED),
            labels: Vec::new(),
            labels_for: (0, 0),
            text_items: Vec::new(),
            compass_start: 0,
            text_scope: None,
            fb: (0, 0),
            visible: false,
        }
    }

    /// Advances and lays out what `scope` shows. `world_dt` moves the crosshair and stands still
    /// while the world is held; `frame_dt` is the wall-clock delta and moves the message list.
    /// Fails when the art cannot be rasterised at the framebuffer's scale.
    #[allow(
        clippy::too_many_arguments,
        reason = "one frame's inputs, named at the call"
    )]
    fn compose(
        &mut self,
        scope: HudScope,
        snapshot: &HudSnapshot,
        activate: bool,
        aimed: AimedHud<'_>,
        world_dt: f32,
        frame_dt: f32,
        fb: (u32, u32),
        mut measure: impl FnMut(&TextItem) -> TextExtent,
    ) -> Result<(), HudArtError> {
        let AimedHud { prompt, quick_loot } = aimed;
        // The HUD is shown only once the player has spawned; before that the
        // meters and crosshair stay hidden together (no half-built overlay).
        self.visible = snapshot.visible;
        if !self.visible {
            self.verts.clear();
            self.art_verts.clear();
            self.panel_verts.clear();
            self.text_scope = None;
            self.text_items.clear();
            self.compass_start = 0;
            self.quick_container.settle(quick_loot.is_some());
            return Ok(());
        }
        if scope.shows(HudPart::Crosshair) {
            self.crosshair
                .update(requested_crosshair(snapshot.crosshair, activate), world_dt);
        }

        let layout = Layout::for_stage(self.stage.0, self.stage.1, fb.0 as f32, fb.1 as f32);
        let hp_bar = meters::bar_rect(&layout, &self.hp);
        let ap_bar = meters::bar_rect(&layout, &self.ap);
        self.fb = fb;
        let mut changed = self.text_scope != Some(scope);
        if scope.shows(HudPart::Meters) && (self.labels_for != fb || self.labels.is_empty()) {
            self.labels = vec![
                meters::label_item(&layout, &self.hp, hp_bar, &self.tint),
                meters::label_item(&layout, &self.ap, ap_bar, &self.tint),
            ];
            self.labels_for = fb;
            changed = true;
        }
        if scope.shows(HudPart::Rollover) {
            changed |= self
                .rollover
                .update(prompt, fb, &layout, &self.tint, &mut measure);
        }
        if scope.shows(HudPart::QuickContainer) {
            changed |= self.quick_container.update(
                quick_loot,
                frame_dt,
                fb,
                &layout,
                &self.tint,
                &mut measure,
            );
        } else {
            changed |= self.quick_container.settle(quick_loot.is_some());
        }
        if scope.shows(HudPart::Messages) {
            changed |= self
                .messages
                .update(frame_dt, fb, &layout, &self.tint, &mut measure);
        }
        let shows_compass = self.shows_compass(scope);
        let shadow = layout.s(shadow::QUAD_OFFSET_STAGE_PX);
        let mut qb = QuadBuilder::new(
            &mut self.verts,
            fb.0 as f32,
            fb.1 as f32,
            shadow,
            shadow::QUAD_COLOUR,
        );
        let mut compass_items = Vec::new();
        self.panel_verts.clear();
        if shows_compass {
            self.compass.emit_panel(
                &mut self.panel_verts,
                &layout,
                self.safe_zone,
                compass_panel::MEASURED,
                &self.tint,
                fb,
            );
            self.compass.emit(
                &mut qb,
                &mut compass_items,
                &layout,
                self.safe_zone,
                snapshot.compass.heading_deg,
                &self.tint,
            );
            if let Some(installed) = &self.art {
                self.compass.emit_distances(
                    &mut compass_items,
                    &layout,
                    self.safe_zone,
                    &snapshot.compass,
                    installed.markers.distances.fade_start,
                    &self.tint,
                    fb,
                );
            }
        }
        let compass_changed = compass_items != self.compass_items;
        if compass_changed {
            self.compass_items = compass_items;
        }
        if changed {
            self.text_scope = Some(scope);
            self.text_items.clear();
            if scope.shows(HudPart::Meters) {
                self.text_items.extend_from_slice(&self.labels);
            }
            if scope.shows(HudPart::Rollover) {
                self.text_items.extend_from_slice(self.rollover.items());
            }
            if scope.shows(HudPart::QuickContainer) {
                self.text_items
                    .extend_from_slice(self.quick_container.items());
            }
            if scope.shows(HudPart::Messages) {
                self.text_items.extend_from_slice(self.messages.items());
            }
            self.compass_start = self.text_items.len();
            self.text_items.extend_from_slice(&self.compass_items);
        } else if compass_changed {
            self.text_items.truncate(self.compass_start);
            self.text_items.extend_from_slice(&self.compass_items);
        }

        if scope.shows(HudPart::Meters) {
            meters::emit(&mut qb, &layout, &self.hp, hp_bar, snapshot.hp);
            meters::emit(&mut qb, &layout, &self.ap, ap_bar, snapshot.ap);
        }
        if scope.shows(HudPart::Crosshair) {
            self.crosshair.emit(
                &mut qb,
                &layout,
                prompt.is_some_and(RolloverPrompt::is_warning),
            );
        }
        if scope.shows(HudPart::QuickContainer) {
            self.quick_container.emit(&mut qb, &layout, &self.tint);
        }
        if scope.shows(HudPart::Messages) {
            self.messages.emit(&mut qb, &layout, &self.tint);
        }
        qb.finish();
        self.compose_art(scope, &snapshot.compass, &layout, fb)
    }

    fn shows_compass(&self, scope: HudScope) -> bool {
        self.show_compass && scope.shows(HudPart::Compass)
    }

    /// Lays out the textured quads: the compass icons. The atlas is rasterised at the layout's
    /// scale only while something shown draws art, so a HUD without art costs no rasterising.
    fn compose_art(
        &mut self,
        scope: HudScope,
        compass: &crate::sim::CompassFeed,
        layout: &Layout,
        fb: (u32, u32),
    ) -> Result<(), HudArtError> {
        self.icon_places.clear();
        let shows_compass = self.shows_compass(scope);
        let Some(InstalledArt { art, markers }) = self.art.as_mut() else {
            self.art_verts.clear();
            return Ok(());
        };
        if shows_compass {
            self.compass.place_icons(
                art,
                compass,
                layout,
                self.safe_zone,
                self.compass_markers.y(),
                *markers,
                &mut self.icon_places,
            );
        }
        if self.icon_places.is_empty() {
            self.art_verts.clear();
            return Ok(());
        }
        art.prepare(RasterSpec {
            scale: layout.scale(),
            shadow_offset: layout.s(shadow::QUAD_OFFSET_STAGE_PX),
            largest: markers.laws.largest_sizes(),
        })?;
        let mut builder = ArtBuilder::new(art, &mut self.art_verts, layout, fb);
        let clip = self.compass.icon_clip(layout, self.safe_zone, fb);
        for icon in &self.icon_places {
            builder.frame(icon.frame, icon.at, icon.scale, 1.0, icon.brightness, clip)?;
        }
        builder.finish();
        Ok(())
    }

    fn install_art(&mut self, art: HudArt, markers: CompassMarkerConfig) {
        self.art = Some(InstalledArt { art, markers });
    }
}

/// The art the compass draws with the config of its markers; start reads both before it installs
/// them, so the compass never draws a marker by values it does not have.
struct InstalledArt {
    art: HudArt,
    markers: CompassMarkerConfig,
}

/// The swapchain texture viewed without sRGB encoding ([`ui_gamma_format`]), the view the HUD
/// blends in; a type of its own so the sRGB view of the swapchain cannot be passed for it.
#[derive(Clone, Copy)]
pub struct DisplayView<'a>(pub &'a wgpu::TextureView);

pub struct HudRenderer {
    pipeline: HudPipeline,
    art_pipeline: HudArtPipeline,
    tint_bind_group: wgpu::BindGroup,
    /// The uniform behind `tint_bind_group`, rewritten each frame with the frame's opacity.
    tint_buffer: wgpu::Buffer,
    vbuf: VertexBuffer,
    art_vbuf: VertexBuffer,
    panel_vbuf: VertexBuffer,
    /// The GPU copy of the art atlas, once there is one.
    atlas_texture: Option<AtlasTexture>,
    scene: HudScene,
    text: FieldText,
}

/// A vertex buffer that grows to a power of two of bytes when a frame needs more.
struct VertexBuffer {
    label: &'static str,
    buffer: wgpu::Buffer,
}

impl VertexBuffer {
    fn new(device: &wgpu::Device, label: &'static str, bytes: u64) -> Self {
        Self {
            label,
            buffer: Self::create(device, label, bytes),
        }
    }

    fn create(device: &wgpu::Device, label: &'static str, bytes: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: bytes,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Writes `bytes` from the start, growing the buffer first when they do not fit.
    fn write(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, bytes: &[u8]) {
        let needed = bytes.len() as u64;
        if needed > self.buffer.size() {
            self.buffer = Self::create(device, self.label, needed.next_power_of_two());
        }
        queue.write_buffer(&self.buffer, 0, bytes);
    }

    fn slice(&self) -> wgpu::BufferSlice<'_> {
        self.buffer.slice(..)
    }
}

impl HudRenderer {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        fonts: &UiFonts,
        layout: &Arc<UiLayout>,
        tint: UiTint,
        safe_zone: SafeZone,
        show_compass: bool,
        compass_markers: CompassMarkerSettings,
    ) -> anyhow::Result<Self> {
        let spec = HudSpec::resolve(layout)?;
        for family in spec.compass.families() {
            fonts.require_family(family)?;
        }
        for meter in [&spec.hp, &spec.ap] {
            fonts.require_family(&meter.label.face.family)?;
        }
        for family in spec.rollover.families() {
            fonts.require_family(family)?;
        }
        for family in spec.quick_container.families() {
            fonts.require_family(family)?;
        }
        fonts.require_family(spec.messages.family())?;
        let pipeline = HudPipeline::new(device, format, HudColours::Linear);
        let art_pipeline = HudArtPipeline::new(device, format, &pipeline.tint_layout);
        let text = FieldText::new(
            device,
            queue,
            ui_gamma_format(format),
            fonts,
            TEXT_COLOUR_MODE,
        );
        let (tint_bind_group, tint_buffer) = pipeline.create_tint_uniform(device, &tint);
        let vertex_bytes = |verts: u64, stride: usize| verts * stride as u64;
        Ok(Self {
            pipeline,
            art_pipeline,
            tint_bind_group,
            tint_buffer,
            vbuf: VertexBuffer::new(
                device,
                "hud_vbuf",
                vertex_bytes(INITIAL_VBUF_VERTS, std::mem::size_of::<HudVertex>()),
            ),
            art_vbuf: VertexBuffer::new(
                device,
                "hud_art_vbuf",
                vertex_bytes(INITIAL_ART_VBUF_VERTS, std::mem::size_of::<ArtVertex>()),
            ),
            panel_vbuf: VertexBuffer::new(
                device,
                "hud_panel_vbuf",
                vertex_bytes(PANEL_VERTS, std::mem::size_of::<HudVertex>()),
            ),
            atlas_texture: None,
            scene: HudScene::new(spec, layout, tint, safe_zone, show_compass, compass_markers),
            text,
        })
    }

    pub fn stage(&self) -> (f32, f32) {
        self.scene.stage
    }

    /// Queues one line; shown from the next update.
    pub(in crate::rendering) fn show_message(&mut self, text: Arc<str>) {
        self.scene.messages.push(text);
    }

    /// Hands the HUD the art its widgets draw and the config the compass draws its markers by: the
    /// distances in game units from which it dims location icons and hides the player-set marker's
    /// number, and the laws that brighten and size them; run once at start, after both are loaded.
    /// The compass draws no marker and no number before it.
    pub(in crate::rendering) fn install_art(&mut self, art: HudArt, markers: CompassMarkerConfig) {
        self.scene.install_art(art, markers);
    }

    /// A load happened: see [`QuickContainerWidget::forget_placement`].
    pub(in crate::rendering) fn forget_quick_loot_placement(&mut self) {
        self.scene.quick_container.forget_placement();
    }

    /// Advance animation and rebuild the retained vertex list from the
    /// snapshot. `activate` overrides the crosshair to the Activate state
    /// (door-aim, selected render-side); `aimed` is what to show of the aimed target, if any;
    /// `world_dt` is the world's frame delta (nothing while the world is held) and `frame_dt`
    /// the wall-clock one, which moves the message list. Fails when the art cannot be rasterised
    /// at the framebuffer's scale.
    #[allow(
        clippy::too_many_arguments,
        reason = "one frame's inputs, named at the call"
    )]
    pub(in crate::rendering) fn update(
        &mut self,
        snapshot: &HudSnapshot,
        activate: bool,
        aimed: AimedHud<'_>,
        world_dt: f32,
        frame_dt: f32,
        fb_w: u32,
        fb_h: u32,
    ) -> Result<(), HudArtError> {
        let text = &mut self.text;
        self.scene.compose(
            HudScope::Full,
            snapshot,
            activate,
            aimed,
            world_dt,
            frame_dt,
            (fb_w, fb_h),
            |item| text.measure(item),
        )
    }

    /// The update while the Pip-Boy is open: only the message list, on the wall-clock delta.
    pub(in crate::rendering) fn update_over_pipboy(
        &mut self,
        snapshot: &HudSnapshot,
        frame_dt: f32,
        fb_w: u32,
        fb_h: u32,
    ) -> Result<(), HudArtError> {
        let text = &mut self.text;
        self.scene.compose(
            HudScope::OverPipboy,
            snapshot,
            false,
            AimedHud::default(),
            0.0,
            frame_dt,
            (fb_w, fb_h),
            |item| text.measure(item),
        )
    }

    /// Encode the HUD: one color-only pass over `view`, the swapchain viewed without sRGB encoding
    /// (`LoadOp::Load`, no depth). Caller slots this between `HiZ` generation and the egui pass.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: DisplayView<'_>,
        profiler: &GpuProfiler,
        opacity: f32,
    ) {
        // Hidden until the player spawns: no pass at all (saves the full-screen
        // load/store while the world streams in).
        if !self.scene.visible {
            return;
        }
        let opacity = opacity.clamp(0.0, 1.0);
        if opacity <= 0.0 {
            return;
        }
        let tint = UiTint {
            opacity: self.scene.tint.opacity * opacity,
            ..self.scene.tint
        };
        queue.write_buffer(&self.tint_buffer, 0, bytemuck::bytes_of(&tint));
        // Upload text glyphs/positions (no encoder needed) and the vertices before the pass.
        let faded_text;
        let text_items = if opacity < 1.0 {
            faded_text = faded_items(&self.scene.text_items, opacity);
            &faded_text
        } else {
            &self.scene.text_items
        };
        self.text.prepare(device, queue, self.scene.fb, text_items);
        let panel_verts = &self.scene.panel_verts;
        if !panel_verts.is_empty() {
            self.panel_vbuf
                .write(device, queue, bytemuck::cast_slice(panel_verts));
        }
        let verts = &self.scene.verts;
        if !verts.is_empty() {
            self.vbuf.write(device, queue, bytemuck::cast_slice(verts));
        }
        let art_verts = &self.scene.art_verts;
        if let Some(atlas) = self
            .scene
            .art
            .as_ref()
            .and_then(|installed| installed.art.atlas())
        {
            AtlasTexture::sync(
                &mut self.atlas_texture,
                device,
                queue,
                &self.art_pipeline,
                atlas,
            );
        }
        if !art_verts.is_empty() {
            self.art_vbuf
                .write(device, queue, bytemuck::cast_slice(art_verts));
        }

        // One color-only pass for all of the HUD (panel, art, quads, then text): each extra
        // full-screen LoadOp::Load/Store pass costs swapchain bandwidth, which is the dominant
        // per-frame HUD cost.
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("HUD Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: view.0,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: profiler.render_writes(GpuPass::Hud, SpanPart::Whole),
            multiview_mask: None,
        });
        // The compass panel lies beneath everything else of the HUD.
        if !panel_verts.is_empty() {
            self.draw_quads(&mut pass, &self.panel_vbuf, panel_verts.len());
        }
        // The art next: everything it draws lies beneath the rectangles, as the compass's
        // marker holders lie beneath its bar in the movie (depth 7 under depth 19).
        if let Some(atlas) = &self.atlas_texture
            && !art_verts.is_empty()
        {
            self.art_pipeline.draw(
                &mut pass,
                &self.tint_bind_group,
                atlas,
                self.art_vbuf.slice(),
                art_verts.len() as u32,
            );
        }
        if !verts.is_empty() {
            self.draw_quads(&mut pass, &self.vbuf, verts.len());
        }
        // Text (numbers/labels) composited over the bars, in the same pass.
        self.text.render_into(&mut pass);
    }

    /// Draws the first `count` rectangle vertices of `vertices` with the HUD pipeline.
    fn draw_quads(&self, pass: &mut wgpu::RenderPass<'_>, vertices: &VertexBuffer, count: usize) {
        pass.set_pipeline(&self.pipeline.pipeline);
        pass.set_bind_group(0, &self.tint_bind_group, &[]);
        pass.set_vertex_buffer(0, vertices.slice());
        pass.draw(0..count as u32, 0..1);
    }
}

/// `items` with the opacity of their text and shadows scaled by `opacity`.
fn faded_items(items: &[TextItem], opacity: f32) -> Vec<TextItem> {
    items
        .iter()
        .map(|item| TextItem {
            colour: faded_colour(item.colour, opacity),
            shadow: item.shadow.map(|shadow| field_text::Shadow {
                colour: faded_colour(shadow.colour, opacity),
                ..shadow
            }),
            ..item.clone()
        })
        .collect()
}

fn faded_colour([r, g, b, a]: [u8; 4], opacity: f32) -> [u8; 4] {
    [r, g, b, (f32::from(a) * opacity).round() as u8]
}

/// The crosshair to draw: the activate shape over any visible one when something can be activated.
fn requested_crosshair(current: CrosshairState, activate: bool) -> CrosshairState {
    if activate && current != CrosshairState::Hidden {
        CrosshairState::Activate
    } else {
        current
    }
}

#[cfg(test)]
mod fade_tests {
    use super::*;

    #[test]
    fn the_alpha_scales_with_the_opacity_and_the_colour_stays() {
        assert_eq!(faded_colour([10, 20, 30, 200], 0.5), [10, 20, 30, 100]);
        assert_eq!(faded_colour([5, 6, 7, 255], 0.5), [5, 6, 7, 128]);
        assert_eq!(faded_colour([5, 6, 7, 255], 1.0), [5, 6, 7, 255]);
    }
}

#[cfg(test)]
mod crosshair_tests {
    use super::*;

    #[test]
    fn something_to_activate_switches_a_visible_crosshair_to_the_activate_shape() {
        assert_eq!(
            requested_crosshair(CrosshairState::Dot, true),
            CrosshairState::Activate
        );
        assert_eq!(
            requested_crosshair(CrosshairState::Dot, false),
            CrosshairState::Dot
        );
        assert_eq!(
            requested_crosshair(CrosshairState::Hidden, true),
            CrosshairState::Hidden
        );
    }
}

#[cfg(test)]
mod scene_tests {
    use super::*;
    use crate::rendering::rollover_prompt::Verb;

    const FB: (u32, u32) = (1280, 720);
    /// The distance from which the scene's icons are dimmed.
    const ICON_FADE_START: f32 = 10_000.0;
    /// The compass's location range.
    const LOCATION_RANGE: f32 = 20_000.0;
    /// The distances above and the laws by the settings' defaults.
    fn markers() -> CompassMarkerConfig {
        CompassMarkerConfig {
            distances: MarkerDistances {
                fade_start: ICON_FADE_START,
                location_range: LOCATION_RANGE,
            },
            laws: CompassMarkerLaws::without_records(),
        }
    }
    const LINE: &str = "Keys stay in the bag.";
    const SCENE_TINT: [f32; 3] = [0.0, 1.0, 0.0];
    /// Keeps the synthetic compass's group where it is authored on the 640 x 360 stage.
    const SCENE_SAFE_ZONE: SafeZone = SafeZone { x: 25.0, y: 20.0 };

    /// A scene on synthetic movie values: the meter tests' meters, a one-rect crosshair, a one-rect
    /// compass bar, the rollover tests' rollover, and the message list of the message tests'
    /// fixture.
    fn scene() -> HudScene {
        scene_with_compass(true)
    }

    fn scene_with_compass(show_compass: bool) -> HudScene {
        let (rollover, layout) = rollover::tests::synthetic();
        let (hp, ap) = meters::tests::synthetic_meters();
        let spec = HudSpec {
            stage: (640.0, 360.0),
            hp,
            ap,
            crosshair: CrosshairSpec::synthetic(),
            compass: CompassSpec::synthetic(),
            rollover,
            quick_container: quick_container::tests::synthetic(),
            messages: messages::tests::synthetic_spec(),
        };
        let tint = UiTint {
            color: SCENE_TINT,
            opacity: 1.0,
        };
        HudScene::new(
            spec,
            &layout,
            tint,
            SCENE_SAFE_ZONE,
            show_compass,
            CompassMarkerSettings::original(),
        )
    }

    fn snapshot() -> HudSnapshot {
        HudSnapshot {
            visible: true,
            hp: crate::sim::MeterFill { fraction: 0.8 },
            ap: crate::sim::MeterFill { fraction: 0.6 },
            crosshair: CrosshairState::Dot,
            compass: crate::sim::CompassFeed {
                heading_deg: 0.0,
                markers: Vec::new(),
            },
        }
    }

    /// Whether the last frame drew the synthetic compass bar: 200 x 2 stage pixels at (220, 330),
    /// twice that on the framebuffer.
    fn draws_compass_bar(scene: &HudScene) -> bool {
        drawn_rects(scene)
            .iter()
            .any(|(rect, _)| is_compass_bar(rect))
    }

    fn is_compass_bar(rect: &quad::PxRect) -> bool {
        let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
        close(rect.x, 440.0) && close(rect.y, 660.0) && close(rect.w, 400.0) && close(rect.h, 4.0)
    }

    fn drawn_rects(scene: &HudScene) -> Vec<(quad::PxRect, [f32; 4])> {
        quad::recorded_rects(&scene.verts, (FB.0 as f32, FB.1 as f32))
    }

    fn measure(_: &TextItem) -> TextExtent {
        TextExtent {
            left: 0.0,
            top: 0.0,
            width: 100.0,
            height: 20.0,
        }
    }

    fn compose(scene: &mut HudScene, scope: HudScope, world_dt: f32, frame_dt: f32) {
        scene
            .compose(
                scope,
                &snapshot(),
                false,
                AimedHud::default(),
                world_dt,
                frame_dt,
                FB,
                measure,
            )
            .unwrap();
    }

    fn push(scene: &mut HudScene) {
        scene.messages.push(Arc::from(LINE));
    }

    /// What the shader outputs for every vertex of a frame with the crosshair shown.
    fn output_colours(prompt: Option<&RolloverPrompt>) -> Vec<[f32; 3]> {
        let mut scene = scene();
        scene
            .compose(
                HudScope::Full,
                &snapshot(),
                false,
                AimedHud {
                    prompt,
                    quick_loot: None,
                },
                0.5,
                0.0,
                FB,
                measure,
            )
            .unwrap();
        scene
            .verts
            .iter()
            .map(|vertex| quad::shader_rgb(vertex, SCENE_TINT))
            .collect()
    }

    fn prompt_with(verb: Verb) -> RolloverPrompt {
        RolloverPrompt {
            name: Arc::from("Scale"),
            verb: Some(verb),
        }
    }

    #[test]
    fn the_crosshair_of_a_warning_prompt_reaches_the_screen_in_the_warning_colour() {
        let prompt = prompt_with(Verb::warning(Arc::from("Steal")));
        let warning = warning::warning_linear();
        assert!(output_colours(Some(&prompt)).contains(&warning));
    }

    #[test]
    fn the_crosshair_of_a_normal_prompt_or_none_never_shows_the_warning_colour() {
        let normal = prompt_with(Verb::normal(Arc::from("Take")));
        let warning = warning::warning_linear();
        assert!(!output_colours(Some(&normal)).contains(&warning));
        assert!(!output_colours(None).contains(&warning));
    }

    #[test]
    fn the_compass_bar_is_drawn_with_the_hud_and_hidden_over_the_pip_boy() {
        let mut scene = scene();
        compose(&mut scene, HudScope::Full, 0.0, 0.0);
        assert!(draws_compass_bar(&scene));
        compose(&mut scene, HudScope::OverPipboy, 0.0, 0.0);
        assert!(!draws_compass_bar(&scene));
        compose(&mut scene, HudScope::Full, 0.0, 0.0);
        assert!(draws_compass_bar(&scene));
    }

    /// The synthetic panel, 200 x 22 stage pixels at (220, 310), as `[left, top, right, bottom]`
    /// on the framebuffer when it is drawn.
    fn drawn_panel(scene: &HudScene) -> Option<[f32; 4]> {
        let rects = quad::recorded_rects(&scene.panel_verts, (FB.0 as f32, FB.1 as f32));
        match rects.as_slice() {
            [] => None,
            [(r, _)] => Some([r.x, r.y, r.x + r.w, r.y + r.h]),
            more => panic!("one panel, not {more:?}"),
        }
    }

    #[test]
    fn the_compass_panel_is_drawn_with_the_hud_and_hidden_over_the_pip_boy() {
        let mut scene = scene();
        compose(&mut scene, HudScope::Full, 0.0, 0.0);
        assert_eq!(drawn_panel(&scene), Some([440.0, 620.0, 840.0, 664.0]));
        compose(&mut scene, HudScope::OverPipboy, 0.0, 0.0);
        assert_eq!(drawn_panel(&scene), None);
        compose(&mut scene, HudScope::Full, 0.0, 0.0);
        assert!(drawn_panel(&scene).is_some());
    }

    #[test]
    fn with_the_compass_switched_off_or_before_the_player_spawns_no_panel_is_drawn() {
        let mut switched_off = scene_with_compass(false);
        compose(&mut switched_off, HudScope::Full, 0.0, 0.0);
        assert_eq!(drawn_panel(&switched_off), None);
        let mut unspawned = scene();
        compose(&mut unspawned, HudScope::Full, 0.0, 0.0);
        let hidden = HudSnapshot {
            visible: false,
            ..snapshot()
        };
        unspawned
            .compose(
                HudScope::Full,
                &hidden,
                false,
                AimedHud::default(),
                0.0,
                0.0,
                FB,
                measure,
            )
            .unwrap();
        assert_eq!(drawn_panel(&unspawned), None);
    }

    #[test]
    fn with_the_compass_switched_off_only_the_compass_is_missing_from_the_hud() {
        let mut shown = scene();
        let mut hidden = scene_with_compass(false);
        compose(&mut shown, HudScope::Full, 0.0, 0.0);
        compose(&mut hidden, HudScope::Full, 0.0, 0.0);
        let (shown, hidden) = (drawn_rects(&shown), drawn_rects(&hidden));
        let removed: Vec<_> = shown.iter().filter(|rect| !hidden.contains(rect)).collect();
        assert!(hidden.len() > 1, "meters and crosshair remain");
        assert_eq!(hidden.len() + removed.len(), shown.len());
        assert!(removed.iter().any(|(rect, _)| is_compass_bar(rect)));
        assert_eq!(
            removed.len(),
            4,
            "the bar, the north tick and their shadows: {removed:?}"
        );
    }

    /// The scene with the test art installed.
    fn scene_with_art() -> HudScene {
        scene_with_art_and_compass(true)
    }

    fn scene_with_art_and_compass(show_compass: bool) -> HudScene {
        let dir = tempfile::tempdir().unwrap();
        let library = art::test_support::library(dir.path(), vec![], &[]);
        let art = HudArt::load(
            &library,
            [art::test_support::TWO_FRAME_TYPE],
            art::test_support::MARKER_HEIGHT,
        )
        .unwrap();
        let mut scene = scene_with_compass(show_compass);
        scene.install_art(art, markers());
        scene
    }

    /// A frame facing north with a discovered location marker 10 degrees to the right.
    fn snapshot_with_a_marker() -> HudSnapshot {
        HudSnapshot {
            compass: crate::sim::CompassFeed {
                heading_deg: 0.0,
                markers: vec![crate::sim::CompassMarker {
                    bearing_deg: 10.0,
                    distance_units: 1000.0,
                    kind: crate::sim::CompassMarkerKind::Location {
                        marker_type: art::test_support::TWO_FRAME_TYPE,
                        discovered: true,
                    },
                }],
            },
            ..snapshot()
        }
    }

    fn compose_with_a_marker(scene: &mut HudScene, scope: HudScope, visible: bool) {
        let snapshot = HudSnapshot {
            visible,
            ..snapshot_with_a_marker()
        };
        scene
            .compose(
                scope,
                &snapshot,
                false,
                AimedHud::default(),
                0.0,
                0.0,
                FB,
                measure,
            )
            .unwrap();
    }

    /// The vertices of one icon and of the quad its shadow is swept in.
    fn icon_with_shadow_verts() -> usize {
        2 * 6
    }

    /// A drawn art quad in framebuffer pixels with its atlas coordinates.
    type ArtQuad = (quad::PxRect, [f32; 4]);

    /// The icon the last frame drew, and its shadow's quad, with their atlas coordinates.
    fn icon_and_shadows(scene: &HudScene) -> (ArtQuad, Vec<ArtQuad>) {
        let quads = art::recorded_quads(&scene.art_verts, FB);
        let (icon, shadows) = quads.split_last().expect("an icon");
        assert!(!shadows.is_empty(), "the icon has a shadow");
        (*icon, shadows.to_vec())
    }

    fn shows_north(scene: &HudScene) -> bool {
        scene.text_items.iter().any(|item| item.text == "N")
    }

    #[test]
    fn the_compass_letters_and_icons_are_drawn_with_the_hud_and_hidden_over_the_pip_boy() {
        let mut scene = scene_with_art();
        compose_with_a_marker(&mut scene, HudScope::Full, true);
        assert!(shows_north(&scene));
        let ((icon, _), shadows) = icon_and_shadows(&scene);
        let centre = icon.x + icon.w / 2.0;
        assert!(
            (centre - (320.0 + 10.0 * 2.0) * 2.0).abs() < 1e-3,
            "{centre}"
        );
        // The shadow's quad reaches the whole pixel its offset ends in.
        let grown = (2.0 * shadow::QUAD_OFFSET_STAGE_PX).ceil();
        let [(swept, _)] = shadows[..] else {
            panic!("one shadow quad: {shadows:?}");
        };
        assert!((swept.x - icon.x).abs() < 1e-3, "{swept:?}");
        assert!((swept.y - icon.y).abs() < 1e-3, "{swept:?}");
        assert!((swept.w - icon.w - grown).abs() < 1e-3, "{swept:?}");
        assert!((swept.h - icon.h - grown).abs() < 1e-3, "{swept:?}");
        compose_with_a_marker(&mut scene, HudScope::OverPipboy, true);
        assert!(!shows_north(&scene));
        assert_eq!(scene.art_verts.len(), 0);
        compose_with_a_marker(&mut scene, HudScope::Full, true);
        assert!(shows_north(&scene));
        assert_eq!(scene.art_verts.len(), icon_with_shadow_verts());
    }

    /// A frame facing north with one location marker `bearing_deg` off the view, `distance_units`
    /// away.
    fn snapshot_with_a_marker_at(bearing_deg: f32, distance_units: f32) -> HudSnapshot {
        let mut snapshot = snapshot_with_a_marker();
        snapshot.compass.markers[0].bearing_deg = bearing_deg;
        snapshot.compass.markers[0].distance_units = distance_units;
        snapshot
    }

    fn compose_snapshot(scene: &mut HudScene, snapshot: &HudSnapshot) {
        scene
            .compose(
                HudScope::Full,
                snapshot,
                false,
                AimedHud::default(),
                0.0,
                0.0,
                FB,
                measure,
            )
            .unwrap();
    }

    /// The two ends of the synthetic bar in framebuffer pixels, where the icons are cut.
    fn bar_ends(scene: &HudScene) -> (f32, f32) {
        let (bar, _) = drawn_rects(scene)
            .into_iter()
            .find(|(rect, _)| is_compass_bar(rect))
            .unwrap();
        (bar.x, bar.x + bar.w)
    }

    fn bar_right(scene: &HudScene) -> f32 {
        bar_ends(scene).1
    }

    /// The bearing off the view of the synthetic strip's right edge, 2 stage pixels per degree.
    const EDGE_BEARING: f32 = 50.0;

    #[test]
    fn an_icon_across_the_strip_edge_is_cut_there_and_one_beyond_it_is_not_drawn() {
        let mut scene = scene_with_art();
        compose_snapshot(&mut scene, &snapshot_with_a_marker_at(0.0, 1000.0));
        let edge = bar_right(&scene);
        let ((whole, whole_uv), _) = icon_and_shadows(&scene);
        assert!(whole.x + whole.w < edge, "inside the strip: {whole:?}");

        compose_snapshot(&mut scene, &snapshot_with_a_marker_at(EDGE_BEARING, 1000.0));
        let ((cut, cut_uv), shadows) = icon_and_shadows(&scene);
        assert!((cut.x + cut.w - edge).abs() < 1e-3, "{cut:?}");
        for (shadow, _) in shadows {
            assert!((shadow.x + shadow.w - edge).abs() < 1e-3, "{shadow:?}");
        }
        let kept = cut.w / whole.w;
        assert!(
            (kept - 0.5).abs() < 0.25,
            "about half of it is left: {kept}"
        );
        let expected_u = whole_uv[0] + (whole_uv[2] - whole_uv[0]) * kept;
        assert!((cut_uv[2] - expected_u).abs() < 1e-5, "{cut_uv:?}");

        compose_snapshot(
            &mut scene,
            &snapshot_with_a_marker_at(EDGE_BEARING + 10.0, 1000.0),
        );
        assert_eq!(scene.art_verts.len(), 0);
    }

    #[test]
    fn an_icon_across_the_left_strip_edge_is_cut_there_and_one_beyond_it_is_not_drawn() {
        let mut scene = scene_with_art();
        compose_snapshot(&mut scene, &snapshot_with_a_marker_at(0.0, 1000.0));
        let (edge, _) = bar_ends(&scene);
        let ((whole, whole_uv), _) = icon_and_shadows(&scene);
        assert!(whole.x > edge, "inside the strip: {whole:?}");

        compose_snapshot(
            &mut scene,
            &snapshot_with_a_marker_at(-EDGE_BEARING, 1000.0),
        );
        let ((cut, cut_uv), shadows) = icon_and_shadows(&scene);
        assert!((cut.x - edge).abs() < 1e-3, "{cut:?}");
        for (shadow, _) in shadows {
            assert!((shadow.x - edge).abs() < 1e-3, "{shadow:?}");
        }
        let kept = cut.w / whole.w;
        assert!(
            (kept - 0.5).abs() < 0.25,
            "about half of it is left: {kept}"
        );
        let expected_u = whole_uv[2] - (whole_uv[2] - whole_uv[0]) * kept;
        assert!((cut_uv[0] - expected_u).abs() < 1e-5, "{cut_uv:?}");

        compose_snapshot(
            &mut scene,
            &snapshot_with_a_marker_at(-EDGE_BEARING - 10.0, 1000.0),
        );
        assert_eq!(scene.art_verts.len(), 0);
    }

    #[test]
    fn a_far_icon_is_dimmed_in_colour_and_a_near_one_brightened_and_their_shadows_stay_black() {
        let mut scene = scene_with_art();
        let law = markers().laws.location;
        for (distance, weight) in [
            (ICON_FADE_START, law.brightness(0.0)),
            (0.0, law.brightness(1.0)),
        ] {
            compose_snapshot(&mut scene, &snapshot_with_a_marker_at(10.0, distance));
            let (shadow, icon) = scene.art_verts.split_at(scene.art_verts.len() - 6);
            assert!(
                icon.iter().all(
                    |v| (v.colour_weight - weight).abs() < 1e-6 && (v.alpha - 1.0).abs() < 1e-6
                ),
                "{distance}"
            );
            assert!(
                shadow
                    .iter()
                    .all(|v| v.colour_weight == 0.0 && v.shadow == shadow::ALPHA),
                "{distance}"
            );
        }
    }

    /// A frame facing north with the player-set marker `bearing_deg` off the view, `distance_units`
    /// away.
    fn snapshot_with_the_player_set_marker_at(
        bearing_deg: f32,
        distance_units: f32,
    ) -> HudSnapshot {
        let mut snapshot = snapshot_with_a_marker();
        snapshot.compass.markers = vec![crate::sim::CompassMarker {
            bearing_deg,
            distance_units,
            kind: crate::sim::CompassMarkerKind::PlayerSet,
        }];
        snapshot
    }

    fn numbers(scene: &HudScene) -> Vec<&TextItem> {
        scene
            .text_items
            .iter()
            .filter(|item| item.text.chars().all(|c| c.is_ascii_digit()))
            .collect()
    }

    #[test]
    fn the_player_set_marker_keeps_its_foot_on_the_bar_bottom_while_it_shrinks() {
        let foot = 2.0 * 332.0;
        let smallest = markers().laws.player_set.min_share;
        // The defaults shrink the marker from 10000 to 15000 units.
        for (distance, size) in [
            (2_950.0, 1.0),
            (12_000.0, 1.0 - (1.0 - smallest) * 0.4),
            (20_950.0, smallest),
        ] {
            let mut scene = scene_with_art();
            compose_snapshot(
                &mut scene,
                &snapshot_with_the_player_set_marker_at(0.0, distance),
            );
            let ((icon, _), _) = icon_and_shadows(&scene);
            // The test clip spans 6 stage pixels above and 4 below its registration point; the
            // icon's quad starts in the pixel row of its top and ends in that of its bottom.
            let (top, bottom) = (foot - 2.0 * 6.0 * size, foot + 2.0 * 4.0 * size);
            assert!((icon.y - top.floor()).abs() < 1e-3, "{distance}: {icon:?}");
            assert!(
                (icon.y + icon.h - bottom.ceil()).abs() < 1e-3,
                "{distance}: {icon:?}"
            );
        }
    }

    #[test]
    fn the_player_set_marker_is_not_dimmed_beyond_the_location_range() {
        let mut scene = scene_with_art();
        compose_snapshot(
            &mut scene,
            &snapshot_with_the_player_set_marker_at(10.0, LOCATION_RANGE + 950.0),
        );
        let (_, icon) = scene.art_verts.split_at(scene.art_verts.len() - 6);
        assert!(icon.iter().all(|v| (v.alpha - 1.0).abs() < 1e-6));
    }

    #[test]
    fn the_player_set_marker_shows_its_distance_in_hundreds_while_it_is_not_shrunk() {
        let mut scene = scene_with_art();
        for (distance, expected) in [
            (2_950.0, Some("29")),
            (9_999.0, Some("99")),
            (ICON_FADE_START, None),
        ] {
            compose_snapshot(
                &mut scene,
                &snapshot_with_the_player_set_marker_at(0.0, distance),
            );
            let shown: Vec<_> = numbers(&scene)
                .iter()
                .map(|item| item.text.as_str())
                .collect();
            assert_eq!(
                shown,
                expected.into_iter().collect::<Vec<_>>(),
                "{distance}"
            );
        }
    }

    #[test]
    fn the_distance_number_and_the_marker_are_cut_at_the_same_strip_edge() {
        let mut scene = scene_with_art();
        compose_snapshot(
            &mut scene,
            &snapshot_with_the_player_set_marker_at(EDGE_BEARING - 1.0, 2_950.0),
        );
        let edge = bar_right(&scene);
        let ((icon, _), _) = icon_and_shadows(&scene);
        assert!((icon.x + icon.w - edge).abs() < 1e-3, "{icon:?}");
        let items = numbers(&scene);
        assert_eq!(items.len(), 1);
        let clip = items[0].clip.expect("the number is cut at the strip edge");
        assert!((clip.x + clip.w - edge).abs() < 1e-3, "{clip:?}");
        let map = items[0].map;
        let (field_left, _) = map.point(items[0].geometry.left, 0.0);
        let (field_right, _) = map.point(items[0].geometry.right, 0.0);
        assert!(
            field_left < edge && edge < field_right,
            "{field_left} {field_right} {edge}"
        );
    }

    #[test]
    fn beyond_the_strip_the_marker_has_no_art_and_its_number_lies_wholly_outside_the_cut() {
        let mut scene = scene_with_art();
        compose_snapshot(
            &mut scene,
            &snapshot_with_the_player_set_marker_at(EDGE_BEARING + 20.0, 2_950.0),
        );
        assert_eq!(scene.art_verts.len(), 0);
        let items = numbers(&scene);
        assert_eq!(items.len(), 1);
        let clip = items[0].clip.unwrap();
        let (field_left, _) = items[0].map.point(items[0].geometry.left, 0.0);
        assert!(field_left >= clip.x + clip.w, "{field_left} {clip:?}");
    }

    #[test]
    fn with_the_compass_switched_off_no_number_is_drawn() {
        let mut scene = scene_with_art_and_compass(false);
        compose_snapshot(
            &mut scene,
            &snapshot_with_the_player_set_marker_at(0.0, 2_950.0),
        );
        assert_eq!(numbers(&scene), Vec::<&TextItem>::new());
    }

    #[test]
    fn with_the_compass_switched_off_no_letter_and_no_icon_is_drawn() {
        let mut scene = scene_with_art_and_compass(false);
        compose_with_a_marker(&mut scene, HudScope::Full, true);
        assert!(!shows_north(&scene));
        assert_eq!(scene.art_verts.len(), 0);
        assert!(
            scene
                .art
                .as_ref()
                .and_then(|installed| installed.art.atlas())
                .is_none()
        );
    }

    #[test]
    fn before_the_player_spawns_no_letter_and_no_icon_is_drawn() {
        let mut scene = scene_with_art();
        compose_with_a_marker(&mut scene, HudScope::Full, false);
        assert!(!shows_north(&scene));
        assert_eq!(scene.art_verts.len(), 0);
    }

    #[test]
    fn turning_moves_the_letters_without_a_change_elsewhere_in_the_text() {
        let mut scene = scene();
        compose(&mut scene, HudScope::Full, 0.0, 0.0);
        let north = |scene: &HudScene| {
            scene
                .text_items
                .iter()
                .find(|item| item.text == "N")
                .map(|item| item.geometry.left)
        };
        let before = north(&scene).unwrap();
        let turned = HudSnapshot {
            compass: crate::sim::CompassFeed {
                heading_deg: 10.0,
                markers: Vec::new(),
            },
            ..snapshot()
        };
        scene
            .compose(
                HudScope::Full,
                &turned,
                false,
                AimedHud::default(),
                0.0,
                0.0,
                FB,
                measure,
            )
            .unwrap();
        let after = north(&scene).unwrap();
        assert!(
            (before - after - 10.0 * 2.0).abs() < 1e-3,
            "{before} -> {after}"
        );
        let expected: Vec<TextItem> = scene
            .labels
            .iter()
            .chain(&scene.compass_items)
            .cloned()
            .collect();
        assert_eq!(scene.text_items, expected);
    }

    #[test]
    fn a_heading_that_is_not_a_number_draws_no_letter_and_no_icon_and_no_broken_vertex() {
        for heading_deg in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut scene = scene_with_art();
            let snapshot = HudSnapshot {
                compass: crate::sim::CompassFeed {
                    heading_deg,
                    ..snapshot_with_a_marker().compass
                },
                ..snapshot()
            };
            scene
                .compose(
                    HudScope::Full,
                    &snapshot,
                    false,
                    AimedHud::default(),
                    0.0,
                    0.0,
                    FB,
                    measure,
                )
                .unwrap();
            assert!(scene.compass_items.is_empty(), "{heading_deg}");
            assert_eq!(scene.art_verts.len(), 0, "{heading_deg}");
            assert!(draws_compass_bar(&scene), "{heading_deg}");
            let finite = |vertex: &quad::HudVertex| vertex.pos.iter().all(|c| c.is_finite());
            assert!(scene.verts.iter().all(finite), "{heading_deg}");
            assert!(scene.panel_verts.iter().all(finite), "{heading_deg}");
        }
    }

    #[test]
    fn art_that_cannot_be_rasterised_at_the_scale_ends_the_frame_with_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let library = art::test_support::library(dir.path(), vec![], &[]);
        let too_tall = f32::from(u16::MAX);
        let art = HudArt::load(&library, [art::test_support::TWO_FRAME_TYPE], too_tall).unwrap();
        let mut scene = scene();
        scene.install_art(art, markers());
        let result = scene.compose(
            HudScope::Full,
            &snapshot_with_a_marker(),
            false,
            AimedHud::default(),
            0.0,
            0.0,
            FB,
            measure,
        );
        assert!(
            matches!(result, Err(HudArtError::Rasterise { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn without_anything_drawing_art_the_atlas_is_never_rasterised() {
        let mut scene = scene_with_art();
        compose(&mut scene, HudScope::Full, 0.0, 0.0);
        assert_eq!(scene.art_verts.len(), 0);
        assert!(
            scene
                .art
                .as_ref()
                .and_then(|installed| installed.art.atlas())
                .is_none()
        );
    }

    #[test]
    fn before_the_player_spawns_nothing_of_the_hud_is_drawn_not_even_the_compass() {
        let mut scene = scene();
        let hidden = HudSnapshot {
            visible: false,
            ..snapshot()
        };
        scene
            .compose(
                HudScope::Full,
                &hidden,
                false,
                AimedHud::default(),
                0.0,
                0.0,
                FB,
                measure,
            )
            .unwrap();
        assert!(!scene.visible);
        assert_eq!(scene.verts.len(), 0);
        let mut with_icons = scene_with_art();
        compose_with_a_marker(&mut with_icons, HudScope::Full, true);
        assert_eq!(with_icons.art_verts.len(), icon_with_shadow_verts());
        with_icons
            .compose(
                HudScope::Full,
                &hidden,
                false,
                AimedHud::default(),
                0.0,
                0.0,
                FB,
                measure,
            )
            .unwrap();
        assert_eq!(with_icons.art_verts.len(), 0);
    }

    #[test]
    fn the_message_list_advances_with_frame_time_while_the_world_is_held() {
        let mut scene = scene();
        push(&mut scene);
        compose(&mut scene, HudScope::Full, 0.0, 0.0);
        assert_eq!(scene.messages.items().len(), 1);
        for _ in 0..40 {
            compose(&mut scene, HudScope::Full, 0.0, 0.25);
        }
        assert_eq!(scene.messages.items(), []);
    }

    #[test]
    fn over_the_pip_boy_the_list_ages_on_frame_time_with_the_same_clamp() {
        let long_hitch = [0.25_f32, 10.0];
        let ages = long_hitch.map(|frame_dt| {
            let mut scene = scene();
            push(&mut scene);
            compose(&mut scene, HudScope::OverPipboy, 0.0, 0.0);
            compose(&mut scene, HudScope::OverPipboy, 0.0, frame_dt);
            scene.messages.items().len()
        });
        assert_eq!(ages[0], ages[1]);
    }

    #[test]
    fn a_refusal_over_the_open_pip_boy_reaches_the_list_and_nothing_else_of_the_hud_is_drawn() {
        let mut scene = scene();
        push(&mut scene);
        compose(&mut scene, HudScope::OverPipboy, 0.0, 0.05);
        compose(&mut scene, HudScope::OverPipboy, 0.0, 0.05);
        assert_eq!(scene.text_items.len(), 1);
        assert_eq!(scene.text_items, scene.messages.items());
        let layout = Layout::for_stage(scene.stage.0, scene.stage.1, FB.0 as f32, FB.1 as f32);
        let mut only_messages = Vec::new();
        let mut qb = QuadBuilder::new(
            &mut only_messages,
            FB.0 as f32,
            FB.1 as f32,
            layout.s(shadow::QUAD_OFFSET_STAGE_PX),
            shadow::QUAD_COLOUR,
        );
        scene.messages.emit(&mut qb, &layout, &scene.tint);
        qb.finish();
        assert!(!scene.verts.is_empty());
        assert_eq!(scene.verts.len(), only_messages.len());
    }

    #[test]
    fn closing_the_pip_boy_brings_the_whole_hud_back() {
        let mut scene = scene();
        compose(&mut scene, HudScope::Full, 0.0, 0.0);
        let before = scene.text_items.clone();
        assert_ne!(before, Vec::new());
        compose(&mut scene, HudScope::OverPipboy, 0.0, 0.0);
        assert_eq!(scene.text_items, Vec::new());
        compose(&mut scene, HudScope::Full, 0.0, 0.0);
        assert_eq!(scene.text_items, before);
    }

    #[test]
    fn a_line_shown_across_an_open_and_a_close_is_shown_once_and_ages_through_both() {
        let mut scene = scene();
        push(&mut scene);
        compose(&mut scene, HudScope::Full, 0.0, 0.0);
        let hud_items = scene.text_items.len();
        compose(&mut scene, HudScope::OverPipboy, 0.0, 0.05);
        assert_eq!(scene.text_items, scene.messages.items());
        compose(&mut scene, HudScope::Full, 0.0, 0.05);
        assert_eq!(scene.text_items.len(), hud_items);
        let lines_in_hud = scene
            .text_items
            .iter()
            .filter(|item| scene.messages.items().contains(item))
            .count();
        assert_eq!(lines_in_hud, scene.messages.items().len());
        assert_eq!(scene.messages.items().len(), 1);
        for _ in 0..4 {
            compose(&mut scene, HudScope::OverPipboy, 0.0, 0.25);
        }
        assert_eq!(scene.messages.items(), []);
        compose(&mut scene, HudScope::Full, 0.0, 0.0);
        assert_eq!(scene.messages.items(), []);
    }

    fn compose_quick(
        scene: &mut HudScene,
        scope: HudScope,
        visible: bool,
        quick_loot: Option<QuickLootSnapshot<'_>>,
        frame_dt: f32,
    ) {
        scene
            .compose(
                scope,
                &HudSnapshot {
                    visible,
                    ..snapshot()
                },
                false,
                AimedHud {
                    quick_loot,
                    ..AimedHud::default()
                },
                0.0,
                frame_dt,
                FB,
                measure,
            )
            .unwrap();
    }

    fn quick_header_alpha(scene: &HudScene) -> u8 {
        scene.quick_container.items()[0].colour[3]
    }

    /// (c) Assumption, unmeasured: a menu or a hidden HUD settles the quick-loot fade at the sim's
    /// state with no ramp, so the list comes back at full opacity, not from the ramp it left.
    #[test]
    fn a_menu_or_a_hidden_hud_settles_the_quick_loot_fade_with_no_ramp() {
        let list = quick_container::tests::stacks(&[("Flux Gizmo", 3)]);
        let mut reference = scene();
        compose_quick(
            &mut reference,
            HudScope::Full,
            true,
            Some(quick_container::tests::view(&list)),
            10.0,
        );
        for _ in 0..quick_container::SHOW_FADE.hold_frames {
            compose_quick(
                &mut reference,
                HudScope::Full,
                true,
                Some(quick_container::tests::view(&list)),
                10.0,
            );
        }
        let full_alpha = quick_header_alpha(&reference);
        for (scope, visible) in [(HudScope::OverPipboy, true), (HudScope::Full, false)] {
            let mut scene = scene();
            compose_quick(
                &mut scene,
                HudScope::Full,
                true,
                Some(quick_container::tests::view(&list)),
                10.0,
            );
            for _ in 0..quick_container::SHOW_FADE.hold_frames {
                compose_quick(
                    &mut scene,
                    HudScope::Full,
                    true,
                    Some(quick_container::tests::view(&list)),
                    10.0,
                );
            }
            let hold = quick_container::HIDE_FADE.hold_frames;
            for dt in std::iter::repeat_n(0.0, hold as usize)
                .chain([quick_container::HIDE_FADE.ramp * 0.5])
            {
                compose_quick(&mut scene, HudScope::Full, true, None, dt);
            }
            assert!(quick_header_alpha(&scene) < full_alpha);
            compose_quick(
                &mut scene,
                scope,
                visible,
                Some(quick_container::tests::view(&list)),
                0.0,
            );
            compose_quick(
                &mut scene,
                HudScope::Full,
                true,
                Some(quick_container::tests::view(&list)),
                0.0,
            );
            assert_eq!(
                quick_header_alpha(&scene),
                full_alpha,
                "{scope:?} with the HUD visible: {visible}"
            );
        }
    }
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    #[test]
    fn over_the_pip_boy_only_the_message_list_is_shown() {
        for part in [
            HudPart::Meters,
            HudPart::Crosshair,
            HudPart::Compass,
            HudPart::Rollover,
        ] {
            assert!(HudScope::Full.shows(part), "{part:?}");
            assert!(!HudScope::OverPipboy.shows(part), "{part:?}");
        }
        assert!(HudScope::Full.shows(HudPart::Messages));
        assert!(HudScope::OverPipboy.shows(HudPart::Messages));
    }
}

#[cfg(test)]
mod text_colour_tests {
    use glam::UVec2;

    use super::pipeline::test_support::{SURFACE, drawn_on_display_view};
    use super::*;
    use crate::rendering::gpu_test::test_device;
    use crate::rendering::ui_fonts::test_support as fonts;
    use crate::ui_layout::scaleform_text::{FieldGeometry, FontMetrics};
    use crate::ui_layout::values::Align;

    const SIZE: u32 = 128;
    const WORLD: u8 = 100;
    const TEXT: [u8; 4] = [200, 200, 200, 128];

    /// The brightest red byte of a big stem of text in [`TEXT`] drawn over a [`WORLD`] grey
    /// target the way the HUD draws its text.
    fn brightest_stem_byte(device: &wgpu::Device, queue: &wgpu::Queue) -> u8 {
        let metrics = FontMetrics {
            ascent: 0.9,
            descent: 0.2,
        };
        let item = TextItem {
            text: "I".to_owned(),
            family: fonts::family(),
            geometry: FieldGeometry::content_box(
                (0.0, 0.0),
                SIZE as f32,
                SIZE as f32,
                100.0,
                Align::Left,
                metrics,
            ),
            map: field_text::ScreenMap {
                origin: (0.0, 0.0),
                scale: 1.0,
            },
            shrink: false,
            colour: TEXT,
            shadow: None,
            wrap_width: None,
            max_height: None,
            clip: None,
        };
        let mut text = FieldText::new(
            device,
            queue,
            ui_gamma_format(SURFACE),
            &fonts::ui_fonts(),
            TEXT_COLOUR_MODE,
        );
        text.prepare(device, queue, (SIZE, SIZE), &[item]);
        let level = f64::from(WORLD) / 255.0;
        let background = wgpu::Color {
            r: level,
            g: level,
            b: level,
            a: 1.0,
        };
        let bytes =
            drawn_on_display_view(device, queue, UVec2::new(SIZE, SIZE), background, |pass| {
                text.render_into(pass);
            });
        bytes.chunks(4).map(|texel| texel[0]).max().unwrap()
    }

    #[test]
    fn translucent_text_blends_over_the_world_with_its_colour_as_display_values() {
        let Some((device, queue)) = test_device("hud_text_colour") else {
            return;
        };
        let alpha = f32::from(TEXT[3]) / 255.0;
        let expected = (1.0 - alpha) * f32::from(WORLD) + alpha * f32::from(TEXT[0]);
        let actual = f32::from(brightest_stem_byte(&device, &queue));
        assert!(
            (actual - expected).abs() <= 2.0,
            "{actual} against the display blend {expected}"
        );
    }
}

/// Developer checks against a real install (`OPENFO4_INSTALL_DIR`), run with `--ignored`.
#[cfg(test)]
pub(crate) mod real_install {
    use super::*;

    pub fn installed_layout() -> UiLayout {
        let install = std::env::var(crate::assets::INSTALL_DIR_VAR).expect("OPENFO4_INSTALL_DIR");
        let dir = crate::assets::layout::ui_layout_dir(&format!(
            "{install}/{}",
            crate::assets::layout::ASSETS_DIR
        ));
        UiLayout::open(std::path::Path::new(&dir)).unwrap()
    }

    /// The width of `text` in stage pixels at the version overlay's size, as glyphon shapes it.
    fn shaped_width(fonts: &crate::rendering::ui_fonts::UiFonts, text: &str) -> f32 {
        use crate::rendering::version_overlay::TEXT_SIZE;
        use crate::ui_layout::faces::BOLD_FACE;
        use glyphon::{Attrs, Buffer, Family, Metrics, Shaping};
        let mut font_system = fonts.font_system();
        let mut buffer = Buffer::new(&mut font_system, Metrics::new(TEXT_SIZE, TEXT_SIZE));
        buffer.set_size(None, None);
        buffer.set_text(
            text,
            &Attrs::new().family(Family::Name(BOLD_FACE)),
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(&mut font_system, false);
        buffer.layout_runs().next().map_or(0.0, |run| run.line_w)
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_version_text_stays_clear_of_the_hp_meter() {
        use crate::assets::layout::{ASSETS_DIR, fonts_dir};
        use crate::rendering::ui_fonts::UiFonts;
        use crate::rendering::version_overlay::{TEXT_SIZE, corner_rect};
        use crate::ui_layout::faces::BOLD_FACE;
        let layout = installed_layout();
        let spec = HudSpec::resolve(&layout).unwrap();
        let metrics = layout.family_metrics(BOLD_FACE).unwrap();
        let install = std::env::var(crate::assets::INSTALL_DIR_VAR).expect("OPENFO4_INSTALL_DIR");
        let fonts = UiFonts::load(&fonts_dir(&format!("{install}/{ASSETS_DIR}"))).unwrap();
        let text_width_stage = crate::version::overlay_lines()
            .iter()
            .map(|line| shaped_width(&fonts, line))
            .fold(0.0, f32::max);
        for fb in [
            (1920_u32, 1080_u32),
            (1280, 720),
            (2560, 1440),
            (3440, 1440),
        ] {
            let hud_layout =
                Layout::for_stage(spec.stage.0, spec.stage.1, fb.0 as f32, fb.1 as f32);
            let bar = meters::bar_rect(&hud_layout, &spec.hp);
            let overhang = hud_layout.s(spec.hp.overhang);
            let rail = hud_layout.s(spec.hp.thickness);
            let meter = (
                bar.x - overhang,
                bar.y,
                bar.w + 2.0 * overhang,
                bar.h + rail,
            );
            let text = corner_rect(
                spec.stage,
                fb,
                metrics,
                text_width_stage * hud_layout.scale(),
            );
            println!(
                "fb {fb:?} size {TEXT_SIZE} text {text:?} hp bracket+bar (x,y,w,h) {meter:?} label {:?}",
                spec.hp.label.face.geometry
            );
            let apart = text.x + text.w <= meter.0
                || meter.0 + meter.2 <= text.x
                || text.y + text.h <= meter.1
                || meter.1 + meter.3 <= text.y;
            assert!(apart, "the version text overlaps the HP meter at {fb:?}");
        }
    }

    fn scene() -> HudScene {
        let layout = Arc::new(installed_layout());
        let spec = HudSpec::resolve(&layout).unwrap();
        let tint = UiTint {
            color: [0.0, 1.0, 0.0],
            opacity: 1.0,
        };
        HudScene::new(
            spec,
            &layout,
            tint,
            SafeZone { x: 50.0, y: 36.0 },
            true,
            CompassMarkerSettings::original(),
        )
    }

    fn snapshot() -> HudSnapshot {
        HudSnapshot {
            visible: true,
            hp: crate::sim::MeterFill { fraction: 0.8 },
            ap: crate::sim::MeterFill { fraction: 0.6 },
            crosshair: CrosshairState::Dot,
            compass: crate::sim::CompassFeed {
                heading_deg: 0.0,
                markers: Vec::new(),
            },
        }
    }

    fn measure(_: &TextItem) -> TextExtent {
        TextExtent {
            left: 0.0,
            top: 0.0,
            width: 100.0,
            height: 20.0,
        }
    }

    const FB: (u32, u32) = (1280, 720);

    fn compose(scene: &mut HudScene, scope: HudScope, world_dt: f32, frame_dt: f32) {
        scene
            .compose(
                scope,
                &snapshot(),
                false,
                AimedHud::default(),
                world_dt,
                frame_dt,
                FB,
                measure,
            )
            .unwrap();
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_message_list_advances_with_frame_time_while_the_world_is_held() {
        let mut scene = scene();
        scene
            .messages
            .push(Arc::from("Too heavy for the test to lift."));
        compose(&mut scene, HudScope::Full, 0.0, 0.25);
        assert_eq!(scene.messages.items().len(), 1);
        for _ in 0..40 {
            compose(&mut scene, HudScope::Full, 0.0, 0.25);
        }
        assert_eq!(scene.messages.items(), []);
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn a_refusal_over_the_open_pip_boy_reaches_the_list_and_nothing_else_of_the_hud_is_drawn() {
        let mut scene = scene();
        compose(&mut scene, HudScope::Full, 0.0, 0.0);
        scene.messages.push(Arc::from("Keys stay in the bag."));
        compose(&mut scene, HudScope::OverPipboy, 0.0, 0.25);
        compose(&mut scene, HudScope::OverPipboy, 0.0, 0.25);
        assert_eq!(scene.text_items, scene.messages.items());
        assert_eq!(scene.text_items.len(), 1);
        let layout = Layout::for_stage(scene.stage.0, scene.stage.1, FB.0 as f32, FB.1 as f32);
        let mut only_messages = Vec::new();
        let mut qb = QuadBuilder::new(
            &mut only_messages,
            FB.0 as f32,
            FB.1 as f32,
            layout.s(shadow::QUAD_OFFSET_STAGE_PX),
            shadow::QUAD_COLOUR,
        );
        scene.messages.emit(&mut qb, &layout, &scene.tint);
        qb.finish();
        assert!(!scene.verts.is_empty());
        assert_eq!(scene.verts.len(), only_messages.len());
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn closing_the_pip_boy_brings_the_whole_hud_back() {
        let mut scene = scene();
        compose(&mut scene, HudScope::Full, 0.0, 0.0);
        let before = scene.text_items.clone();
        compose(&mut scene, HudScope::OverPipboy, 0.0, 0.0);
        assert_eq!(scene.text_items, Vec::new());
        compose(&mut scene, HudScope::Full, 0.0, 0.0);
        assert_eq!(scene.text_items, before);
        assert_ne!(before, Vec::new());
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_installed_movie_satisfies_the_hud_keys() {
        let layout = installed_layout();
        layout.validate(&[&LAYOUT_KEYS]).unwrap();
        let spec = HudSpec::resolve(&layout).unwrap();
        println!("stage {:?} hp {:?} ap {:?}", spec.stage, spec.hp, spec.ap);
    }
}
