//! The vignette of the `VignetteMenu` movie: a black elliptical radial gradient over the whole
//! window, drawn under a menu, whose layer alpha plays the movie's own fade in and fade out.
//!
//! The gradient and both fades are read from the movie's document. egui has no gradient fill, so
//! the gradient is sampled once over a grid of the stage and drawn as a mesh with a colour per
//! vertex.
//!
//! The original draws the document's gradient with the document's stops and layer alpha, blended on
//! the encoded values ([`EguiPass::in_display_space`]) and as large as
//! [`GRADIENT_SCALE_OF_WINDOW`] of the window's scale, which is measured, not read.
//!
//! [`EguiPass::in_display_space`]: crate::rendering::egui_pass::EguiPass::in_display_space

use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{Color32, Context, LayerId, Order, Painter, Pos2, RawInput, Rect, Vec2};

use crate::rendering::egui_pass::{EguiPass, EguiTarget};
use crate::rendering::gpu_profiler::{GpuPass, GpuProfiler};
use crate::rendering::hud::DisplayView;
use crate::ui_layout::values::{Fill, GradientStop, Matrix};
use crate::ui_layout::{
    LiteralKey, MainTimelineKey, ModuleKeys, PlacementKey, ShapeKey, StageKey, UiLayout,
    UiLayoutError, key_check_fields,
};

pub const MOVIE: &str = "VignetteMenu";

/// Half the side of Flash's gradient square, 16384 twips, in pixels: a gradient matrix maps the
/// circle of this radius onto the gradient's outermost ratio, 255. A format constant of SWF, not a
/// value of the document.
const GRADIENT_RADIUS_PX: f32 = 16384.0 / 20.0;
const LAST_RATIO: f32 = 255.0;

/// How large the original draws the document's gradient, as a fraction of the window's scale
/// about the stage centre. Neither the movie nor the menu documents hold it: the stage is the
/// 1280x720 the window is fitted to, the gradient instance's matrix is a translation of half a
/// unit and no mode scales the movie. (b) Measured in the original at 1600x900 in the 18 frame
/// pairs of the panel fill (`paint::PANEL_ALPHA`): the gradient is sampled at 1.2 pixels per
/// stage unit where the window is at 1.25, 1.2 / 1.25 = 0.96. The fit of the per-pixel ratio of
/// open to closed frames, on the encoded values, gives 1.194 to 1.199 pixels per unit (rms 0.0043
/// of the alpha, 0.0038 with the layer alpha free at 0.983), 0.9552 to 0.9592 of the window; 1.2
/// is the round figure within 0.2 % of the best fit, 1.1988. The centre is the stage's, within a pixel, and the
/// scale is the same in both axes. Not measured: whether the original keeps this fraction at other
/// window sizes or the 1.2 pixels.
const GRADIENT_SCALE_OF_WINDOW: f32 = 0.96;

/// Cells of the grid the gradient is sampled on. The alpha is piecewise linear along the radius,
/// so a grid this fine follows it closely. A choice of this engine, not measured.
const GRID_COLUMNS: usize = 64;
const GRID_ROWS: usize = 36;

const IN_LABEL: &str = "AnimateIn";
const OUT_LABEL: &str = "AnimateOut";

/// The keys of the vignette movie.
pub struct VignetteKeys {
    pub stage: StageKey,
    /// The movie's main timeline, whose labels name where the fades start.
    pub timeline: MainTimelineKey,
    /// The gradient shape inside the clip that fades.
    pub gradient: ShapeKey,
    /// The clip that fades: its track holds the layer alpha of every frame.
    pub clip: PlacementKey,
    /// The 0-based frames whose scripts stop the movie where each fade ends.
    pub in_stop: LiteralKey,
    pub out_stop: LiteralKey,
}

key_check_fields!(VignetteKeys {
    stage,
    timeline,
    gradient,
    clip,
    in_stop,
    out_stop
});

pub static KEYS: VignetteKeys = VignetteKeys {
    stage: StageKey::of(MOVIE),
    timeline: MainTimelineKey::of(MOVIE),
    gradient: ShapeKey::new(MOVIE, "VignetteClipInstance/@1"),
    clip: PlacementKey::new(MOVIE, "VignetteClipInstance"),
    in_stop: LiteralKey::new(
        MOVIE,
        "VignetteMenu_fla.MainTimeline.<init>#addFrameScript(0)",
        1,
    ),
    out_stop: LiteralKey::new(
        MOVIE,
        "VignetteMenu_fla.MainTimeline.<init>#addFrameScript(2)",
        1,
    ),
};

fn validate(layout: &UiLayout) -> Result<(), UiLayoutError> {
    Vignette::resolve(layout).map(drop)
}

/// Every layout key the vignette reads, resolved at boot.
pub static LAYOUT_KEYS: ModuleKeys = ModuleKeys {
    keys: &[&KEYS],
    resolve: validate,
};

/// One sampled point of the gradient: a colour and its alpha, before the layer's.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Node {
    rgb: [u8; 3],
    alpha: f32,
}

/// The vignette resolved from the layout: the gradient sampled over the stage and the layer alpha
/// of each frame of both fades.
#[derive(Debug, Clone, PartialEq)]
pub struct Vignette {
    fps: f32,
    nodes: Vec<Node>,
    fade_in: Vec<f32>,
    fade_out: Vec<f32>,
}

impl Vignette {
    pub fn resolve(layout: &UiLayout) -> Result<Self, UiLayoutError> {
        let stage = layout.get(&KEYS.stage)?;
        let [xmin, ymin, xmax, ymax] = stage.rect;
        if xmax <= xmin || ymax <= ymin || stage.fps <= 0.0 {
            return Err(UiLayoutError::unresolved(
                MOVIE,
                KEYS.stage.path,
                "the stage has no area or no frame rate",
            ));
        }
        let gradient = Gradient::resolve(layout)?;
        let centre = Pos2::new(xmin.midpoint(xmax), ymin.midpoint(ymax));
        let nodes = (0..=GRID_ROWS)
            .flat_map(|row| (0..=GRID_COLUMNS).map(move |column| (column, row)))
            .map(|(column, row)| {
                let drawn_at = Pos2::new(
                    xmin + (xmax - xmin) * column as f32 / GRID_COLUMNS as f32,
                    ymin + (ymax - ymin) * row as f32 / GRID_ROWS as f32,
                );
                gradient.sample(document_point(drawn_at, centre))
            })
            .collect();
        let alphas = FrameAlphas::resolve(layout)?;
        Ok(Self {
            fps: stage.fps,
            nodes,
            fade_in: alphas.run(layout, IN_LABEL, &KEYS.in_stop)?,
            fade_out: alphas.run(layout, OUT_LABEL, &KEYS.out_stop)?,
        })
    }

    /// The layer alpha `seconds` into the fade in; it holds on the last frame.
    pub fn fade_in_alpha(&self, seconds: f64) -> f32 {
        self.fade_in[self.frame_index(seconds, self.fade_in.len())]
    }

    /// The layer alpha `seconds` into the fade out, or `None` once the fade has reached nothing.
    pub fn fade_out_alpha(&self, seconds: f64) -> Option<f32> {
        let alpha = self.fade_out[self.frame_index(seconds, self.fade_out.len())];
        (alpha > 0.0).then_some(alpha)
    }

    /// The time into the fade in at which its layer alpha first reaches `alpha`, in the middle of
    /// that frame; the fade's end when it never does.
    fn fade_in_seconds_reaching(&self, alpha: f32) -> f64 {
        let frame = self
            .fade_in
            .iter()
            .position(|frame_alpha| *frame_alpha >= alpha)
            .unwrap_or(self.fade_in.len() - 1);
        (frame as f64 + 0.5) / f64::from(self.fps)
    }

    fn frame_index(&self, seconds: f64, frames: usize) -> usize {
        ((seconds.max(0.0) * f64::from(self.fps)) as usize).min(frames - 1)
    }

    /// The gradient over `rect`, every vertex's alpha scaled by the layer's `alpha`.
    pub fn mesh(&self, rect: Rect, alpha: f32) -> Mesh {
        let columns = GRID_COLUMNS + 1;
        let layer = alpha.clamp(0.0, 1.0);
        let vertices = self
            .nodes
            .iter()
            .enumerate()
            .map(|(at, node)| {
                let (column, row) = (at % columns, at / columns);
                let [r, g, b] = node.rgb;
                Vertex {
                    pos: rect.min
                        + Vec2::new(
                            rect.width() * column as f32 / GRID_COLUMNS as f32,
                            rect.height() * row as f32 / GRID_ROWS as f32,
                        ),
                    uv: WHITE_UV,
                    color: Color32::from_rgba_unmultiplied(
                        r,
                        g,
                        b,
                        (node.alpha * layer * 255.0).round() as u8,
                    ),
                }
            })
            .collect();
        let mut mesh = Mesh {
            vertices,
            ..Mesh::default()
        };
        for row in 0..GRID_ROWS {
            for column in 0..GRID_COLUMNS {
                let corner = (row * columns + column) as u32;
                let below = corner + columns as u32;
                mesh.add_triangle(corner, corner + 1, below);
                mesh.add_triangle(corner + 1, below + 1, below);
            }
        }
        mesh
    }

    pub fn paint(&self, painter: &Painter, rect: Rect, alpha: f32) {
        painter.add(egui::Shape::mesh(self.mesh(rect, alpha)));
    }
}

/// The point of the document's gradient that shows where the gradient is drawn at `drawn_at`:
/// the gradient is drawn [`GRADIENT_SCALE_OF_WINDOW`] as large as the stage, about `centre`.
fn document_point(drawn_at: Pos2, centre: Pos2) -> Pos2 {
    centre + (drawn_at - centre) / GRADIENT_SCALE_OF_WINDOW
}

/// A radial gradient fill placed on the stage.
struct Gradient {
    to_gradient: Matrix,
    stops: Vec<GradientStop>,
}

impl Gradient {
    fn resolve(layout: &UiLayout) -> Result<Self, UiLayoutError> {
        let key = &KEYS.gradient;
        let unresolved = |reason: &str| UiLayoutError::unresolved(key.movie, key.path, reason);
        let shape = layout.get(key)?;
        let fill: &Fill = shape
            .fills
            .iter()
            .find(|fill| fill.kind == "radial")
            .ok_or_else(|| unresolved("the shape has no radial fill"))?;
        if fill.spread.unwrap_or(0) != 0 || fill.interpolation.unwrap_or(0) != 0 {
            return Err(unresolved(
                "the gradient does not pad or does not interpolate in RGB",
            ));
        }
        if fill.stops.len() < 2
            || fill
                .stops
                .windows(2)
                .any(|pair| pair[0].ratio > pair[1].ratio)
        {
            return Err(unresolved(
                "the gradient has under two stops or they are out of order",
            ));
        }
        let matrix = fill
            .matrix
            .ok_or_else(|| unresolved("the radial fill has no matrix"))?;
        let to_gradient = shape
            .placement
            .world
            .matrix
            .then(&matrix)
            .inverse()
            .ok_or_else(|| unresolved("the gradient's matrix flattens the plane"))?;
        Ok(Self {
            to_gradient,
            stops: fill.stops.clone(),
        })
    }

    fn sample(&self, point: Pos2) -> Node {
        let (x, y) = self.to_gradient.apply(point.x, point.y);
        let ratio = (x.hypot(y) / GRADIENT_RADIUS_PX * LAST_RATIO).min(LAST_RATIO);
        let colour = self.colour_at(ratio);
        let channel = |value: f32| value.round() as u8;
        Node {
            rgb: [channel(colour[0]), channel(colour[1]), channel(colour[2])],
            alpha: colour[3] / LAST_RATIO,
        }
    }

    /// The straight RGBA, 0 to 255, at `ratio`: the end stops pad, between stops it is linear.
    fn colour_at(&self, ratio: f32) -> [f32; 4] {
        let channels = |stop: &GradientStop| stop.color.map(f32::from);
        let first = self.stops[0];
        if ratio <= f32::from(first.ratio) {
            return channels(&first);
        }
        for pair in self.stops.windows(2) {
            let (from, to) = (pair[0], pair[1]);
            if ratio <= f32::from(to.ratio) {
                let span = f32::from(to.ratio) - f32::from(from.ratio);
                let along = (ratio - f32::from(from.ratio)) / span;
                let (a, b) = (channels(&from), channels(&to));
                return std::array::from_fn(|channel| {
                    a[channel] + (b[channel] - a[channel]) * along
                });
            }
        }
        channels(&self.stops[self.stops.len() - 1])
    }
}

/// The layer alpha the clip's track holds on each frame.
struct FrameAlphas {
    by_frame: Vec<(u32, f32)>,
}

impl FrameAlphas {
    fn resolve(layout: &UiLayout) -> Result<Self, UiLayoutError> {
        let clip = layout.get(&KEYS.clip)?;
        Ok(Self {
            by_frame: clip
                .track()
                .iter()
                .map(|key| (key.frame, key.placement.color.mult[3]))
                .collect(),
        })
    }

    /// The alphas from the frame `label` names to the frame after the 0-based frame `stop` names.
    fn run(
        &self,
        layout: &UiLayout,
        label: &str,
        stop: &LiteralKey,
    ) -> Result<Vec<f32>, UiLayoutError> {
        let unresolved = |reason: String| UiLayoutError::unresolved(MOVIE, KEYS.clip.path, reason);
        let first = *layout
            .get(&KEYS.timeline)?
            .labels
            .get(label)
            .ok_or_else(|| unresolved(format!("the movie has no frame label {label}")))?;
        let last = layout.lit_whole(stop, 0)? + 1;
        if last < first {
            return Err(unresolved(format!(
                "the {label} fade stops before it starts"
            )));
        }
        (first..=last)
            .map(|frame| {
                self.by_frame
                    .iter()
                    .find_map(|(at, alpha)| (*at == frame).then_some(*alpha))
                    .ok_or_else(|| {
                        unresolved(format!("the clip's track has no key on frame {frame}"))
                    })
            })
            .collect()
    }
}

/// Where a vignette is in its play.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    Hidden,
    In(f64),
    Out(f64),
}

/// A vignette's fade clock. Time is the frame time the caller advances by, so a replay that steps
/// frames sees the same fade as a live run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VignetteFade {
    phase: Phase,
}

impl VignetteFade {
    pub const fn hidden() -> Self {
        Self {
            phase: Phase::Hidden,
        }
    }

    /// Starts the fade in from its first frame, or from the frame that matches what still shows
    /// of a fade out in play, so a reopening does not flash to nothing first.
    pub fn open(&mut self, vignette: &Vignette) {
        let played = self
            .alpha(vignette)
            .map_or(0.0, |alpha| vignette.fade_in_seconds_reaching(alpha));
        self.phase = Phase::In(played);
    }

    /// Starts the fade out from its first frame; a vignette that is not fading in stays as it is.
    pub fn close(&mut self) {
        if matches!(self.phase, Phase::In(_)) {
            self.phase = Phase::Out(0.0);
        }
    }

    pub fn advance(&mut self, seconds: f64) {
        let seconds = seconds.max(0.0);
        match &mut self.phase {
            Phase::Hidden => {}
            Phase::In(played) | Phase::Out(played) => *played += seconds,
        }
    }

    /// The layer alpha now, or `None` while nothing of the vignette shows.
    pub fn alpha(&self, vignette: &Vignette) -> Option<f32> {
        match self.phase {
            Phase::Hidden => None,
            Phase::In(seconds) => Some(vignette.fade_in_alpha(seconds)),
            Phase::Out(seconds) => vignette.fade_out_alpha(seconds),
        }
    }

    fn is_fading_in(&self) -> bool {
        matches!(self.phase, Phase::In(_))
    }
}

/// A vignette and the fade that plays it: everything that decides whether it shows and how
/// strongly, with no GPU in it.
#[derive(Debug, Clone, PartialEq)]
pub struct VignetteTimeline {
    vignette: Vignette,
    fade: VignetteFade,
}

impl VignetteTimeline {
    pub fn new(vignette: Vignette) -> Self {
        Self {
            vignette,
            fade: VignetteFade::hidden(),
        }
    }

    /// Follows whether the menu is open: opening fades the vignette in, closing fades it out.
    pub fn sync_open(&mut self, open: bool) {
        match (open, self.fade.is_fading_in()) {
            (true, false) => self.fade.open(&self.vignette),
            (false, true) => self.fade.close(),
            _ => {}
        }
    }

    pub fn advance(&mut self, frame_dt: f32) {
        self.fade.advance(f64::from(frame_dt));
    }

    /// The layer alpha to draw the vignette with now, or `None` while nothing of it shows.
    pub fn alpha_now(&self) -> Option<f32> {
        self.fade.alpha(&self.vignette)
    }
}

/// A vignette with its own egui renderer, drawn full window under a menu's pass.
pub struct VignetteLayer {
    timeline: VignetteTimeline,
    ctx: Context,
    pass: EguiPass,
}

impl VignetteLayer {
    pub fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        layout: &UiLayout,
    ) -> Result<Self, UiLayoutError> {
        Ok(Self {
            timeline: VignetteTimeline::new(Vignette::resolve(layout)?),
            ctx: Context::default(),
            pass: EguiPass::in_display_space(device, surface_format),
        })
    }

    pub fn sync_open(&mut self, open: bool) {
        self.timeline.sync_open(open);
    }

    pub fn advance(&mut self, frame_dt: f32) {
        self.timeline.advance(frame_dt);
    }

    /// Draws the vignette over `view`'s whole area when anything of it shows.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: DisplayView<'_>,
        size_in_pixels: [u32; 2],
        profiler: &GpuProfiler,
    ) {
        let Some(alpha) = self.timeline.alpha_now() else {
            return;
        };
        let window = Rect::from_min_size(
            Pos2::ZERO,
            Vec2::new(size_in_pixels[0] as f32, size_in_pixels[1] as f32),
        );
        self.ctx.set_pixels_per_point(1.0);
        let raw_input = RawInput {
            screen_rect: Some(window),
            ..RawInput::default()
        };
        let ctx = self.ctx.clone();
        let output = ctx.run_ui(raw_input, |_ui| {
            let painter = ctx.layer_painter(LayerId::new(Order::Background, "vignette".into()));
            self.timeline.vignette.paint(&painter, window, alpha);
        });
        let target = EguiTarget {
            label: "Vignette Pass",
            view: view.0,
            size_in_pixels,
            pixels_per_point: 1.0,
            profiled_as: GpuPass::Hud,
            clear: None,
        };
        self.pass
            .draw(device, queue, encoder, profiler, &target, &self.ctx, output);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::ui_layout::KeyCheck;
    use crate::ui_layout::test_support::{assert_close, instance, layout_with_movie, movie_json};

    const LITERAL_IN: &str = "VignetteMenu_fla.MainTimeline.<init>#addFrameScript(0)";
    const LITERAL_OUT: &str = "VignetteMenu_fla.MainTimeline.<init>#addFrameScript(2)";
    const STAGE: Vec2 = Vec2::new(1280.0, 720.0);

    fn track(alphas: &[f64]) -> Value {
        Value::Array(
            alphas
                .iter()
                .enumerate()
                .map(|(at, alpha)| {
                    json!({"frame": at + 1, "matrix": [1, 0, 0, 1, 0, 0], "visible": true,
                           "color": {"mult": [1, 1, 1, alpha], "add": [0, 0, 0, 0]}})
                })
                .collect(),
        )
    }

    /// Invented numbers: a gradient of the gradient square's radius around the stage centre, and
    /// a five frame clip that fades in over frames 1 to 3 and out over frames 4 and 5.
    fn parts(fill: &Value, alphas: &[f64]) -> Value {
        let mut clip = instance(2, "sprite", 0.0, 0.0);
        clip["name"] = json!("VignetteClipInstance");
        clip["frames"] = json!([1, 5]);
        clip["track"] = track(alphas);
        json!({
            "stage": [0, 0, 1280, 720],
            "frameCount": 5,
            "labels": {"AnimateIn": 1, "AnimateOut": 4},
            "characters": {
                "1": {"kind": "shape", "bounds": [0, 0, 1280, 720], "fills": [fill],
                      "lines": [], "paths": []},
                "2": {"kind": "sprite", "class": "VignetteMenu", "frameCount": 1, "labels": {}},
            },
            "instances": {
                "VignetteClipInstance": clip,
                "VignetteClipInstance/@1": instance(1, "shape", 0.0, 0.0),
            },
            "literals": {LITERAL_IN: {"values": [2]}, LITERAL_OUT: {"values": [4]}},
        })
    }

    fn radial(stops: &Value) -> Value {
        json!({"type": "radial", "matrix": [1, 0, 0, 1, 640, 360], "spread": 0,
               "interpolation": 0, "stops": stops})
    }

    fn black_ramp() -> Value {
        json!([{"ratio": 0, "color": [0, 0, 0, 0]}, {"ratio": 255, "color": [0, 0, 0, 255]}])
    }

    fn layout(parts: &Value) -> UiLayout {
        layout_with_movie(MOVIE, &movie_json(MOVIE, parts))
    }

    fn resolved() -> Vignette {
        let alphas = [0.0, 0.5, 1.0, 0.5, 0.0];
        Vignette::resolve(&layout(&parts(&radial(&black_ramp()), &alphas))).unwrap()
    }

    fn reason(parts: &Value) -> String {
        Vignette::resolve(&layout(parts)).unwrap_err().to_string()
    }

    fn stage_rect() -> Rect {
        Rect::from_min_size(Pos2::ZERO, STAGE)
    }

    #[test]
    fn the_gradient_is_clear_at_the_centre_and_grows_along_the_radius() {
        let mesh = resolved().mesh(stage_rect(), 1.0);
        let centre = mesh.vertices[GRID_ROWS / 2 * (GRID_COLUMNS + 1) + GRID_COLUMNS / 2];
        assert_eq!(centre.color.a(), 0);
        assert_eq!(mesh.vertices[0].color.a(), EXPECTED_CORNER_ALPHA);
    }

    /// The corner of the 1280x720 stage lies sqrt(640^2 + 360^2) = 734.30 px from the centre the
    /// fixture's matrix puts the gradient at, and the gradient is drawn 0.96 as large, so it shows
    /// the document's point 734.30 / 0.96 = 764.90 px out. Flash's gradient square (SWF file
    /// format specification: 16384 twips, 20 twips to the pixel) has the radius 819.2 px, so that
    /// point sits at 764.90 / 819.2 = 0.9337 of the way to the last ratio, 255 * 0.9337 = 238.10
    /// on the fixture's black ramp of alpha 0 to 255, which rounds to 238.
    const EXPECTED_CORNER_ALPHA: u8 = 238;

    /// The installed movie's gradient: black from alpha 0 at ratio 133 to alpha 255 at 255, on the
    /// ellipse of the installed fill's matrix about the stage centre.
    fn installed_gradient() -> Value {
        json!({"type": "radial", "matrix": [0, -0.826_354_980_468_75, 1.288_482_666_015_625, 0, 640, 360],
               "spread": 0, "interpolation": 0,
               "stops": [{"ratio": 133, "color": [0, 0, 0, 0]},
                         {"ratio": 255, "color": [0, 0, 0, 255]}]})
    }

    /// How much of the world the installed gradient lets through at the pixel (`x`, `y`) of a
    /// 1600x900 window, as the mesh interpolates it between its vertices.
    fn shown_at(x: f32, y: f32) -> f32 {
        let window = Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 900.0));
        let document = parts(&installed_gradient(), &[1.0; 5]);
        let mesh = Vignette::resolve(&layout(&document))
            .unwrap()
            .mesh(window, 1.0);
        let at = Vec2::new(x, y);
        let weights = |a: Vec2, b: Vec2, c: Vec2| {
            let area = (b - a).x * (c - a).y - (b - a).y * (c - a).x;
            let wb = ((at - a).x * (c - a).y - (at - a).y * (c - a).x) / area;
            let wc = ((b - a).x * (at - a).y - (b - a).y * (at - a).x) / area;
            [1.0 - wb - wc, wb, wc]
        };
        mesh.indices
            .chunks(3)
            .find_map(|triangle| {
                let corners = [0, 1, 2].map(|at| mesh.vertices[triangle[at] as usize]);
                let weights = weights(
                    corners[0].pos.to_vec2(),
                    corners[1].pos.to_vec2(),
                    corners[2].pos.to_vec2(),
                );
                weights.iter().all(|weight| *weight >= -1e-4).then(|| {
                    let alpha: f32 = weights
                        .iter()
                        .zip(corners)
                        .map(|(weight, corner)| weight * f32::from(corner.color.a()) / 255.0)
                        .sum();
                    1.0 - alpha
                })
            })
            .expect("the mesh covers the window")
    }

    /// At mid-height the gradient is horizontal, one stage unit of 1.2885 gradient units, so a
    /// pixel `x` draws the document's point `640 - (640 - x / 1.25) / 0.96` and shows
    /// `1 - (ratio - 133) / 122` at ratio `255 * |offset| / 1.2885 / 819.2`: x = 20 is 650.0 out,
    /// ratio 157.0, 0.80; x = 100 is 583.3 out, ratio 140.9, 0.935; the
    /// gradient starts at ratio 133, 550.8 out, pixel 139.
    #[test]
    fn the_original_vignette_shows_what_was_measured_along_the_left_edge() {
        let mid_height = 450.0;

        assert!((shown_at(20.0, mid_height) - 0.80).abs() < 0.01);
        assert!((shown_at(100.0, mid_height) - 0.935).abs() < 0.01);
        assert_eq!(shown_at(150.0, mid_height), 1.0);
        assert_eq!(shown_at(800.0, mid_height), 1.0);
    }

    /// The same by hand for the corners, where the gradient axes are the matrix's: the pixel
    /// (10, 10) is the stage point (8, 8), 632 and 352 from the centre, which draws the document's
    /// point 658.3 and 366.7 out; that is 510.9 gradient units along one axis (658.3 / 1.2885)
    /// and 443.7 along the other (366.7 / 0.8264), 676.7 out, ratio 210.6, shown 0.364. The pixel
    /// (50, 40) is the stage point (40, 32), 625.0 and 341.7 out, 485.1 and 413.5 units, 637.4
    /// out, ratio 198.4, shown 0.464.
    #[test]
    fn the_original_vignette_shows_what_was_measured_in_the_corner() {
        assert!((shown_at(10.0, 10.0) - 0.36).abs() < 0.01);
        assert!((shown_at(50.0, 40.0) - 0.46).abs() < 0.01);
    }

    #[test]
    fn a_colour_channel_between_two_values_is_rounded_not_cut() {
        let ramp = layout(&parts(
            &radial(&json!([
                {"ratio": 0, "color": [0, 0, 0, 255]},
                {"ratio": 255, "color": [248, 248, 248, 255]}
            ])),
            &[0.0; 5],
        ));

        let corner = Vignette::resolve(&ramp).unwrap().nodes[0];

        assert_eq!(
            corner.rgb, [232; 3],
            "248 * 238.10 / 255 = 231.56 on each channel"
        );
    }

    #[test]
    fn the_layer_alpha_scales_every_vertex() {
        let vignette = resolved();
        let corner = |alpha| vignette.mesh(stage_rect(), alpha).vertices[0].color.a();
        assert!(corner(1.0) > 100);
        assert!(corner(0.5).abs_diff(corner(1.0) / 2) <= 1);
        assert_eq!(corner(0.0), 0);
    }

    #[test]
    fn the_mesh_fills_the_rect_it_is_given() {
        let rect = Rect::from_min_max(Pos2::new(10.0, 20.0), Pos2::new(210.0, 120.0));
        let mesh = resolved().mesh(rect, 1.0);
        assert_eq!(mesh.vertices.first().unwrap().pos, rect.min);
        assert_eq!(mesh.vertices.last().unwrap().pos, rect.max);
        assert_eq!(mesh.indices.len(), GRID_COLUMNS * GRID_ROWS * 6);
    }

    #[test]
    fn the_fade_in_steps_a_frame_at_a_time_and_holds_on_its_last() {
        let vignette = resolved();
        assert_close(vignette.fade_in_alpha(0.0), 0.0);
        assert_close(vignette.fade_in_alpha(1.0 / 30.0 + 1e-6), 0.5);
        assert_close(vignette.fade_in_alpha(2.0 / 30.0 + 1e-6), 1.0);
        assert_close(vignette.fade_in_alpha(60.0), 1.0);
    }

    #[test]
    fn the_fade_out_starts_at_its_label_and_ends_at_nothing() {
        let vignette = resolved();
        assert_eq!(vignette.fade_out_alpha(0.0), Some(0.5));
        assert_eq!(vignette.fade_out_alpha(1.0 / 30.0 + 1e-6), None);
        assert_eq!(vignette.fade_out_alpha(60.0), None);
    }

    #[test]
    fn a_fade_plays_in_then_out_then_is_gone() {
        let vignette = resolved();
        let mut fade = VignetteFade::hidden();
        assert_eq!(fade.alpha(&vignette), None);
        fade.open(&vignette);
        fade.advance(1.0);
        assert_eq!(fade.alpha(&vignette), Some(1.0));
        fade.close();
        assert_eq!(fade.alpha(&vignette), Some(0.5));
        fade.advance(1.0);
        assert_eq!(fade.alpha(&vignette), None);
    }

    #[test]
    fn closing_a_hidden_or_fading_out_vignette_changes_nothing() {
        let vignette = resolved();
        let mut hidden = VignetteFade::hidden();
        hidden.close();
        assert_eq!(hidden, VignetteFade::hidden());
        let mut fading = VignetteFade::hidden();
        fading.open(&vignette);
        fading.close();
        fading.advance(0.001);
        let before = fading;
        fading.close();
        assert_eq!(fading, before);
    }

    #[test]
    fn reopening_during_the_fade_out_continues_from_the_alpha_that_still_shows() {
        let vignette = resolved();
        let mut fade = VignetteFade::hidden();
        fade.open(&vignette);
        fade.advance(1.0);
        fade.close();
        assert_eq!(fade.alpha(&vignette), Some(0.5));

        fade.open(&vignette);

        assert_eq!(fade.alpha(&vignette), Some(0.5), "no flash to nothing");
        fade.advance(1.0 / 30.0);
        assert_eq!(fade.alpha(&vignette), Some(1.0), "the fade in goes on");
    }

    #[test]
    fn reopening_after_the_fade_out_has_ended_fades_in_from_nothing() {
        let vignette = resolved();
        let mut fade = VignetteFade::hidden();
        fade.open(&vignette);
        fade.close();
        fade.advance(1.0);
        assert_eq!(fade.alpha(&vignette), None);

        fade.open(&vignette);

        assert_eq!(fade.alpha(&vignette), Some(0.0));
    }

    fn timeline() -> VignetteTimeline {
        VignetteTimeline::new(resolved())
    }

    #[test]
    fn a_timeline_shows_nothing_until_its_menu_opens() {
        let mut timeline = timeline();
        assert_eq!(timeline.alpha_now(), None);
        timeline.advance(1.0);
        assert_eq!(timeline.alpha_now(), None);

        timeline.sync_open(true);

        assert_eq!(timeline.alpha_now(), Some(0.0));
    }

    #[test]
    fn an_open_menus_timeline_fades_in_with_the_frame_time_and_holds() {
        let mut timeline = timeline();
        timeline.sync_open(true);
        timeline.advance(1.0 / 30.0 + 1e-6);
        assert_eq!(timeline.alpha_now(), Some(0.5));

        timeline.advance(60.0);
        timeline.sync_open(true);

        assert_eq!(timeline.alpha_now(), Some(1.0));
    }

    #[test]
    fn a_closed_menus_timeline_fades_out_and_is_then_gone() {
        let mut timeline = timeline();
        timeline.sync_open(true);
        timeline.advance(1.0);
        timeline.sync_open(false);
        assert_eq!(timeline.alpha_now(), Some(0.5));

        timeline.advance(1.0);

        assert_eq!(timeline.alpha_now(), None);
        timeline.sync_open(false);
        assert_eq!(timeline.alpha_now(), None);
    }

    #[test]
    fn a_menu_reopened_during_the_fade_out_shows_without_a_gap() {
        let mut timeline = timeline();
        timeline.sync_open(true);
        timeline.advance(1.0);
        timeline.sync_open(false);

        timeline.sync_open(true);

        assert_eq!(timeline.alpha_now(), Some(0.5));
    }

    #[test]
    fn a_missing_gradient_shape_fails_the_boot_check_naming_its_path() {
        let mut document = parts(&radial(&black_ramp()), &[0.0; 5]);
        document["instances"] = json!({
            "VignetteClipInstance": document["instances"]["VignetteClipInstance"].clone(),
        });

        let failures = LAYOUT_KEYS.failures(&layout(&document));

        assert!(
            failures
                .iter()
                .any(|failure| failure.to_string().contains(KEYS.gradient.path)),
            "{failures:#?}"
        );
    }

    #[test]
    fn a_document_without_a_radial_fill_is_refused() {
        let solid = json!({"type": "solid", "color": [0, 0, 0, 255]});
        assert!(reason(&parts(&solid, &[0.0; 5])).contains("no radial fill"));
    }

    #[test]
    fn a_gradient_that_does_not_pad_is_refused() {
        let mut fill = radial(&black_ramp());
        fill["spread"] = json!(1);
        assert!(reason(&parts(&fill, &[0.0; 5])).contains("does not pad"));
    }

    #[test]
    fn a_track_that_misses_a_frame_of_a_fade_is_refused() {
        let message = reason(&parts(&radial(&black_ramp()), &[0.0, 0.5, 1.0, 0.5]));
        assert!(message.contains("no key on frame 5"), "{message}");
    }

    #[test]
    fn a_movie_without_the_fade_out_label_is_refused() {
        let mut document = parts(&radial(&black_ramp()), &[0.0; 5]);
        document["labels"] = json!({"AnimateIn": 1});
        assert!(reason(&document).contains("no frame label AnimateOut"));
    }

    #[test]
    fn a_missing_document_fails_the_boot_check() {
        let layout = layout_with_movie("Other", &movie_json("Other", &json!({})));
        assert!(!LAYOUT_KEYS.failures(&layout).is_empty());
    }

    /// The installed document's numbers: a fade in of 15 frames at 30 fps, a fade out from the
    /// frame the movie labels `AnimateOut`, and a stage corner at about 0.67 of the layer alpha.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_installed_movie_fades_in_over_fifteen_frames_and_out_over_four() {
        let layout = crate::ui_layout::test_support::installed_layout();
        let failures = LAYOUT_KEYS.failures(&layout);
        assert!(failures.is_empty(), "{failures:#?}");
        let vignette = Vignette::resolve(&layout).unwrap();
        assert_eq!(vignette.fade_in.len(), 15);
        assert_eq!(vignette.fade_in_alpha(0.0), 0.0);
        assert_eq!(vignette.fade_in_alpha(30.0), 1.0);
        assert_eq!(vignette.fade_out_alpha(0.0), Some(0.800_781_25));
        assert_eq!(vignette.fade_out_alpha(4.0 / 30.0 + 1e-6), None);
        let corner = vignette.mesh(stage_rect(), 1.0).vertices[0].color.a();
        assert!(corner.abs_diff(170) <= 2, "{corner}");
    }
}
