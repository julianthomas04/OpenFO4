//! Painter helpers for the menus' look: tinted greys, filled boxes, sprites and one-line text
//! fields shrunk to fit. Everything is in stage pixels.

use egui::epaint::{Mesh, Vertex};
use egui::text::{LayoutJob, TextFormat};
use egui::{Align, Color32, Galley, Painter, Pos2, Rect, Shape, Vec2};
use std::sync::Arc;

use super::art::ArtSprite;
use super::fonts::{Weight, font_id};
use crate::rendering::ui_colour::multiply_encoded;
use crate::ui_layout::scaleform_text::fit_size;
use crate::ui_layout::values::Matrix;

/// The menu's tint scaled to a greyscale fraction of full white. The only place the grey model
/// lives: a grey `g` of the original art is `tint * g / 255`.
pub fn shade(tint: Color32, fraction: f32) -> Color32 {
    let scale = |channel: u8| (f32::from(channel) * fraction.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgb(scale(tint.r()), scale(tint.g()), scale(tint.b()))
}

/// `colour` multiplied channel by channel with `tint`, keeping its alpha: authored white and grey
/// art and text take the tint, black stays black.
pub fn tinted(colour: Color32, tint: Color32) -> Color32 {
    Color32::from_rgba_premultiplied(
        multiply_encoded(colour.r(), tint.r()),
        multiply_encoded(colour.g(), tint.g()),
        multiply_encoded(colour.b(), tint.b()),
        colour.a(),
    )
}

/// `colour` at `alpha` of its opacity.
pub fn faded(colour: Color32, alpha: f32) -> Color32 {
    colour.gamma_multiply(alpha.clamp(0.0, 1.0))
}

/// The alpha of the dim the original draws behind a menu's panels (the transfer screen's lists
/// and its button hint bar). (b) Measured in the original at 1600x900 inside both panels,
/// text and quick-loot pixels masked, by fitting the open frame against the frame before the
/// screen opened (a fill of colour `c` at alpha `a` over the world `W` gives `(1 - a) * W + a * c`,
/// so the slope is `1 - a`): the mean of the four scenes. Jobs `20261215-0736-cl_world_dim4`
/// (frames `wd4_cryo`, `wd4_inst` and `wd4_gym`, each closed `_0` and open `_1`) and
/// `20261215-0207-cl_open_rows_a` (`oa_closed`, `oa_open`): 0.561 (cryo, a dark scene), 0.606
/// (inst), 0.621 (gym), 0.629 (`rows_a`). The spread is 0.055 over the four on the mean of the
/// three channels (0.068 on green alone) and 0.023 on green without the dark cryo scene, which is
/// the outlier, as it was in the vignette's check; no scene shows what makes it differ.
pub const PANEL_ALPHA: f32 = 0.604;

/// The share of the menu's tint the dim's colour is: the fill's colour is the tint times this.
/// (b) Measured in the same frames: the open pixel's green at a world of zero, the fit's intercept
/// (31.4, 36.5, 33.0 and 32.3 in the four scenes), is `a * k * 255`, so `k` is that over the
/// scene's own alpha, 0.219, 0.236, 0.208 and 0.201, whose mean is this value and whose spread is
/// 0.035. Red and blue intercepts (3 to 5, noisy) agree within that. A fill of the full tint would
/// have shown an intercept of about 156.
pub const PANEL_TINT_SHARE: f32 = 0.216;

/// The dim drawn behind a panel in a menu painted in `tint`: the tint times
/// [`PANEL_TINT_SHARE`] at [`PANEL_ALPHA`], so over the world `W` it shows
/// `(1 - a) * W + a * k * tint`.
pub fn panel_fill(tint: Color32) -> Color32 {
    let [r, g, b, _] = tint.to_srgba_unmultiplied();
    let share = |channel: u8| (f32::from(channel) * PANEL_TINT_SHARE).round() as u8;
    Color32::from_rgba_unmultiplied(
        share(r),
        share(g),
        share(b),
        (PANEL_ALPHA * 255.0).round() as u8,
    )
}

pub const BLACK: Color32 = Color32::BLACK;

pub fn fill(painter: &Painter, rect: Rect, colour: Color32) {
    painter.rect_filled(rect, 0.0, colour);
}

/// A `thickness` outline drawn inside `rect`.
pub fn outline(painter: &Painter, rect: Rect, thickness: f32, colour: Color32) {
    let (w, h) = (rect.width(), rect.height());
    let bars = [
        Rect::from_min_size(rect.min, Vec2::new(w, thickness)),
        Rect::from_min_size(
            Pos2::new(rect.min.x, rect.max.y - thickness),
            Vec2::new(w, thickness),
        ),
        Rect::from_min_size(rect.min, Vec2::new(thickness, h)),
        Rect::from_min_size(
            Pos2::new(rect.max.x - thickness, rect.min.y),
            Vec2::new(thickness, h),
        ),
    ];
    for bar in bars {
        fill(painter, bar, colour);
    }
}

pub fn draw_sprite(painter: &Painter, sprite: ArtSprite, at: Pos2, colour: Color32) {
    const FULL_UV: Rect = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0));
    painter.image(
        sprite.texture,
        sprite.rect.translate(at.to_vec2()),
        FULL_UV,
        colour,
    );
}

/// Draws `sprite`, rasterised at `raster_scale`, through `matrix` from its registration point:
/// rotated, skewed or mirrored art such as a clip nested in an animated parent.
pub fn draw_sprite_affine(
    painter: &Painter,
    sprite: ArtSprite,
    raster_scale: f32,
    matrix: &Matrix,
    colour: Color32,
) {
    let rect = sprite.rect;
    let corner = |at: Pos2| {
        let (x, y) = matrix.apply(at.x / raster_scale, at.y / raster_scale);
        Pos2::new(x, y)
    };
    let mut mesh = Mesh::with_texture(sprite.texture);
    for (at, uv) in [
        (rect.left_top(), Pos2::new(0.0, 0.0)),
        (rect.right_top(), Pos2::new(1.0, 0.0)),
        (rect.left_bottom(), Pos2::new(0.0, 1.0)),
        (rect.right_bottom(), Pos2::new(1.0, 1.0)),
    ] {
        mesh.vertices.push(Vertex {
            pos: corner(at),
            uv,
            color: colour,
        });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(2, 1, 3);
    painter.add(Shape::mesh(mesh));
}

/// Where a text field sits and how its text aligns inside the content width. `origin` is the
/// top-left of the first glyph line; `width` is the content width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextField {
    pub origin: Pos2,
    pub width: f32,
    pub align: Align,
}

impl TextField {
    pub fn left(origin: Pos2, width: f32) -> Self {
        Self {
            origin,
            width,
            align: Align::Min,
        }
    }

    pub fn centre(origin: Pos2, width: f32) -> Self {
        Self {
            origin,
            width,
            align: Align::Center,
        }
    }

    pub fn right(origin: Pos2, width: f32) -> Self {
        Self {
            origin,
            width,
            align: Align::Max,
        }
    }

    /// The x a galley laid out with this field's alignment is positioned at.
    fn anchor_x(&self) -> f32 {
        self.origin.x + self.width * self.align.to_factor()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub weight: Weight,
    pub size: f32,
    pub colour: Color32,
}

impl TextStyle {
    pub fn regular(size: f32, colour: Color32) -> Self {
        Self {
            weight: Weight::Regular,
            size,
            colour,
        }
    }

    pub fn bold(size: f32, colour: Color32) -> Self {
        Self {
            weight: Weight::Bold,
            size,
            colour,
        }
    }
}

fn job(text: &str, style: TextStyle, size: f32, align: Align, wrap_width: f32) -> LayoutJob {
    let mut job = LayoutJob::single_section(
        text.to_owned(),
        TextFormat::simple(font_id(style.weight, size), style.colour),
    );
    job.halign = align;
    job.wrap.max_width = wrap_width;
    job
}

fn layout(painter: &Painter, job: LayoutJob) -> Arc<Galley> {
    painter.layout_job(job)
}

/// The width of `text` on one line.
pub fn text_width(painter: &Painter, text: &str, weight: Weight, size: f32) -> f32 {
    let style = TextStyle {
        weight,
        size,
        colour: Color32::WHITE,
    };
    layout(painter, job(text, style, size, Align::Min, f32::INFINITY))
        .rect
        .width()
}

/// One line of text in a field, shrunk in the game's half-pixel steps until it fits the field
/// width. Returns the drawn rect.
pub fn text_field(painter: &Painter, field: TextField, text: &str, style: TextStyle) -> Rect {
    let size = fit_size(style.size, |size| {
        text_width(painter, text, style.weight, size) <= field.width
    });
    let galley = layout(painter, job(text, style, size, field.align, f32::INFINITY));
    let pos = Pos2::new(field.anchor_x(), field.origin.y);
    let rect = galley.rect.translate(pos.to_vec2());
    painter.galley(pos, galley, style.colour);
    rect
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown_over(world: [u8; 3], fill: Color32) -> [f32; 3] {
        let alpha = f32::from(fill.a()) / 255.0;
        let [r, g, b, _] = fill.to_srgba_unmultiplied();
        let mix = |world: u8, fill: u8| (1.0 - alpha) * f32::from(world) + alpha * f32::from(fill);
        [mix(world[0], r), mix(world[1], g), mix(world[2], b)]
    }

    #[test]
    fn the_panel_fill_is_the_measured_share_of_the_tint_at_the_measured_alpha() {
        let fill = panel_fill(Color32::from_rgb(20, 250, 100));
        assert_eq!(fill, Color32::from_rgba_unmultiplied(4, 54, 22, 154));
        assert_eq!(panel_fill(Color32::BLACK).a(), 154);
        assert_eq!(
            panel_fill(Color32::WHITE).to_srgba_unmultiplied()[..3],
            [55; 3]
        );
    }

    #[test]
    fn over_a_world_the_panel_shows_the_measured_blend_of_both() {
        let tint = Color32::from_rgb(20, 250, 100);
        let [r, g, b] = shown_over([100, 200, 0], panel_fill(tint));
        let expected = |world: f32, tint: f32| {
            (1.0 - PANEL_ALPHA) * world + PANEL_ALPHA * PANEL_TINT_SHARE * tint
        };
        assert!((r - expected(100.0, 20.0)).abs() < 1.0, "{r}");
        assert!((g - expected(200.0, 250.0)).abs() < 1.0, "{g}");
        assert!((b - expected(0.0, 100.0)).abs() < 1.0, "{b}");
    }

    const TINT: Color32 = Color32::from_rgb(100, 200, 40);

    #[test]
    fn shade_scales_every_channel_and_clamps_the_fraction() {
        assert_eq!(shade(TINT, 0.5), Color32::from_rgb(50, 100, 20));
        assert_eq!(shade(TINT, 0.0), Color32::BLACK);
        assert_eq!(shade(TINT, 2.0), TINT);
        assert_eq!(shade(TINT, -1.0), Color32::BLACK);
    }

    #[test]
    fn tinting_multiplies_the_channels_and_keeps_the_alpha() {
        let colour = Color32::from_rgba_premultiplied(255, 128, 0, 90);
        assert_eq!(
            tinted(colour, TINT),
            Color32::from_rgba_premultiplied(100, 100, 0, 90)
        );
        assert_eq!(tinted(Color32::WHITE, TINT), TINT);
        assert_eq!(tinted(Color32::BLACK, TINT), Color32::BLACK);
    }

    #[test]
    fn fields_anchor_their_galley_by_alignment() {
        let origin = Pos2::new(10.0, 5.0);
        assert!((TextField::left(origin, 100.0).anchor_x() - 10.0).abs() < 1e-6);
        assert!((TextField::centre(origin, 100.0).anchor_x() - 60.0).abs() < 1e-6);
        assert!((TextField::right(origin, 100.0).anchor_x() - 110.0).abs() < 1e-6);
    }

    #[test]
    fn fading_scales_alpha_and_colour_together() {
        let faded = faded(Color32::from_rgb(200, 100, 0), 0.5);
        assert_eq!(faded, Color32::from_rgb(200, 100, 0).gamma_multiply(0.5));
        assert!(faded.a() < 200);
    }
}
