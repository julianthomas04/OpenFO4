//! The button hint bar (`ButtonBarMenu`): drawn in screen space, centred at the bottom of the
//! screen's safe rectangle, over whatever menu is open. Each hint is its key as plain text
//! ("E)") followed by its upper-cased label; hints are spaced by a fixed gap, the row is centred
//! on the bar and bracketed. A flashing hint animates only its key, a disabled one is greyed out.
//!
//! Every menu that shows hints (the Pip-Boy shell, the perk chart) resolves one
//! [`HintBarLayout`]. A menu whose bar sits at the bottom of the screen paints it with
//! [`HintBarLayout::paint`] on a painter set up by [`ScreenFit`]; a menu that places the bar in its
//! own movie and shades it (the perk chart) paints it with [`HintBarLayout::paint_in_movie`].

use std::ops::Range;

use egui::emath::TSTransform;
use egui::{Color32, Painter, Pos2, Rect, Vec2};

use super::paint::{faded, fill};
use super::scaleform_text::{FieldSpec, FieldStyle, TextAutoSize, natural_width, paint_field};
use super::shapes::{Bracket, Shade, alpha_at_frame, rect_of};
use crate::rendering::game_settings::SafeZone;
use crate::ui_layout::button_hint::{ButtonHintKeys, ButtonHintRules};
use crate::ui_layout::scaleform_text::{AutoSize, FieldGeometry};
use crate::ui_layout::set_text::{SetTextKeys, SetTextRules};
use crate::ui_layout::values::{ColorTransform, TrackKey};
use crate::ui_layout::{
    LiteralKey, ModuleKeys, NumberKey, PlacementKey, ShapeKey, StageKey, SymbolTimelineKey,
    UiLayout, UiLayoutError, key_check_fields,
};

const MOVIE: &str = "ButtonBarMenu";

struct HintBarKeys {
    stage: StageKey,
    bar: PlacementKey,
    left_bracket: ShapeKey,
    right_bracket: ShapeKey,
    hint: ButtonHintKeys,
    flash: PlacementKey,
    holder_symbol: SymbolTimelineKey,
    flash_loop: LiteralKey,
    disabled_alpha: NumberKey,
    set_text: SetTextKeys,
}

static KEYS: HintBarKeys = HintBarKeys {
    stage: StageKey::of(MOVIE),
    bar: PlacementKey::new(
        MOVIE,
        "[ButtonBarMenu_fla.ButtonBarHolder_1]/ButtonHintBar_mc",
    ),
    left_bracket: ShapeKey::new(
        MOVIE,
        "[Shared.AS3.BSButtonHintBar]/ButtonBracket_Left_mc/@1",
    ),
    right_bracket: ShapeKey::new(
        MOVIE,
        "[Shared.AS3.BSButtonHintBar]/ButtonBracket_Right_mc/@1",
    ),
    hint: ButtonHintKeys::of(MOVIE),
    flash: PlacementKey::new(
        MOVIE,
        "[Shared.AS3.BSButtonHint]/IconHolderInstance:Flashing/IconAnimInstance",
    ),
    holder_symbol: SymbolTimelineKey::new(MOVIE, "ButtonBarMenu_fla.BSButtonHint_IconHolder_8"),
    flash_loop: LiteralKey::texts(
        MOVIE,
        "ButtonBarMenu_fla.BSButtonHint_IconHolder_8.frame60#gotoAndPlay(0)",
        1,
    ),
    disabled_alpha: NumberKey::new(MOVIE, "Shared.AS3.BSButtonHint.DISABLED_GREY_OUT_ALPHA"),
    set_text: SetTextKeys::new(MOVIE),
};

key_check_fields!(HintBarKeys {
    stage,
    bar,
    left_bracket,
    right_bracket,
    hint,
    flash,
    holder_symbol,
    flash_loop,
    disabled_alpha,
    set_text,
});

fn validate(layout: &UiLayout) -> Result<(), UiLayoutError> {
    HintBarLayout::resolve(layout).map(drop)
}

/// Every layout key the hint bar reads, resolved at boot.
pub static LAYOUT_KEYS: ModuleKeys = ModuleKeys {
    keys: &[&KEYS],
    resolve: validate,
};

/// The keys the hint bar names (PC labels).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HintKey {
    Enter,
    R,
    T,
    Q,
    E,
    C,
    Z,
    X,
    Ctrl,
    Alt,
    Tab,
    Mouse1,
}

impl HintKey {
    pub const ALL: [HintKey; 12] = [
        HintKey::Enter,
        HintKey::R,
        HintKey::T,
        HintKey::Q,
        HintKey::E,
        HintKey::C,
        HintKey::Z,
        HintKey::X,
        HintKey::Ctrl,
        HintKey::Alt,
        HintKey::Tab,
        HintKey::Mouse1,
    ];

    /// The key a hint label names, as the movies spell it.
    pub fn from_label(label: &str) -> Option<HintKey> {
        Self::ALL.into_iter().find(|key| key.label() == label)
    }

    pub fn label(self) -> &'static str {
        match self {
            HintKey::Enter => "Enter",
            HintKey::R => "R",
            HintKey::T => "T",
            HintKey::Q => "Q",
            HintKey::E => "E",
            HintKey::C => "C",
            HintKey::Z => "Z",
            HintKey::X => "X",
            HintKey::Ctrl => "Ctrl",
            HintKey::Alt => "Alt",
            HintKey::Tab => "Tab",
            HintKey::Mouse1 => "Mouse1",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ButtonHint {
    pub key: HintKey,
    pub label: String,
    pub enabled: bool,
    pub flashing: bool,
}

impl ButtonHint {
    pub fn new(key: HintKey, label: impl Into<String>) -> Self {
        Self {
            key,
            label: label.into(),
            enabled: true,
            flashing: false,
        }
    }

    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    #[must_use]
    pub fn flashing(mut self, flashing: bool) -> Self {
        self.flashing = flashing;
        self
    }
}

/// How the hint bar's 1280 x 720 movie maps onto the screen: scaled uniformly to fit, centred,
/// with the visible rectangle being the whole screen in movie units. The painter's points are
/// movie units and the context rasterises at the final density, so glyphs are drawn sharp
/// instead of drawn small and magnified.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenFit {
    /// From movie units to the painter's points: a translation only.
    pub transform: TSTransform,
    /// The screen in movie units.
    pub visible: Rect,
    /// Screen pixels per movie unit; the context's `pixels_per_point`.
    pub pixels_per_point: f32,
}

impl ScreenFit {
    /// The fit of a movie with stage `stage` onto a screen `screen_px` large.
    pub fn new(stage: Rect, screen_px: Vec2) -> Self {
        let scale = (screen_px.x / stage.width()).min(screen_px.y / stage.height());
        let visible = Rect::from_center_size(stage.center(), screen_px / scale);
        Self {
            transform: TSTransform::from_translation(-visible.min.to_vec2()),
            visible,
            pixels_per_point: scale,
        }
    }
}

/// How a menu that places the bar inside its own movie and shades it wants it drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MoviePlacement {
    /// The bar clip's registration point in the movie.
    pub origin: Pos2,
    /// The shaded background behind the brackets and the hints.
    pub backdrop: Shade,
}

/// The hint bar resolved from the layout.
pub struct HintBarLayout {
    stage: Rect,
    bar_offset: Vec2,
    left_bracket: Bracket,
    right_bracket: Bracket,
    key_field: FieldSpec,
    hint: ButtonHintRules,
    label: FieldSpec,
    /// The top and bottom of a hint's fields relative to the bar's registration point.
    row_extent: [f32; 2],
    /// The key's opacity on each frame of the flashing loop, from the loop's first frame.
    flash_alphas: Vec<f32>,
    fps: f32,
    disabled_alpha: f32,
    rules: SetTextRules,
}

/// The frames of the holder's timeline the flashing animation loops over: from the frame the
/// loop's label names up to, but not including, the frame whose script jumps back to it (that
/// frame is left as soon as it is entered).
fn flash_loop_span(layout: &UiLayout) -> Result<Range<u32>, UiLayoutError> {
    let holder = layout.get(&KEYS.holder_symbol)?;
    let label = layout.lit_string(&KEYS.flash_loop, 0)?;
    let start = *holder.labels.get(&label).ok_or_else(|| {
        UiLayoutError::unresolved(
            MOVIE,
            KEYS.flash_loop.path,
            format!("no frame label '{label}'"),
        )
    })?;
    let script_frame = holder.frame_count;
    if !KEYS
        .flash_loop
        .path
        .contains(&format!(".frame{script_frame}#"))
    {
        return Err(UiLayoutError::unresolved(
            MOVIE,
            KEYS.flash_loop.path,
            format!("the jump back is not on the last frame, {script_frame}"),
        ));
    }
    if start >= script_frame {
        return Err(UiLayoutError::unresolved(
            MOVIE,
            KEYS.flash_loop.path,
            format!("the loop starts at frame {start}, after the jump back"),
        ));
    }
    Ok(start..script_frame)
}

/// The opacity of the animated clip on each frame of `span`.
fn loop_alphas(track: &[TrackKey], base: &ColorTransform, span: Range<u32>) -> Vec<f32> {
    span.map(|frame| alpha_at_frame(track, base, frame))
        .collect()
}

fn flash_alphas(layout: &UiLayout) -> Result<Vec<f32>, UiLayoutError> {
    let flash = layout.get(&KEYS.flash)?;
    if flash.track().is_empty() {
        return Err(UiLayoutError::unresolved(
            MOVIE,
            KEYS.flash.path,
            "the flashing key has no animation",
        ));
    }
    Ok(loop_alphas(
        flash.track(),
        &flash.local.color,
        flash_loop_span(layout)?,
    ))
}

/// The top and bottom, relative to the bar, of the band both fields of a hint lie in: what the
/// backdrop of the bar covers.
fn row_extent(key: &FieldGeometry, label: &FieldGeometry) -> [f32; 2] {
    [key.top.min(label.top), key.bottom.max(label.bottom)]
}

impl HintBarLayout {
    pub fn resolve(layout: &UiLayout) -> Result<Self, UiLayoutError> {
        let stage = layout.get(&KEYS.stage)?;
        let bar = layout.get(&KEYS.bar)?.local.matrix;
        let hint = KEYS.hint.resolve(layout)?;
        let key_field = FieldSpec::resolve_in_font(
            layout,
            &KEYS.hint.key_field,
            TextAutoSize::None,
            &hint.key_font,
        )?
        .translated(Vec2::new(0.0, hint.key_y_offset));
        let label = FieldSpec::resolve(layout, &KEYS.hint.label, TextAutoSize::None)?;
        Ok(Self {
            stage: rect_of(stage.rect),
            bar_offset: Vec2::new(bar.tx, bar.ty),
            left_bracket: Bracket::resolve(layout, &KEYS.left_bracket, false)?,
            right_bracket: Bracket::resolve(layout, &KEYS.right_bracket, false)?,
            key_field,
            hint,
            row_extent: row_extent(&key_field.geometry, &label.geometry),
            label,
            flash_alphas: flash_alphas(layout)?,
            fps: stage.fps,
            disabled_alpha: layout.get(&KEYS.disabled_alpha)? as f32,
            rules: KEYS.set_text.resolve(layout)?,
        })
    }

    /// The fit of the bar's movie onto a screen `screen_px` large.
    pub fn fit(&self, screen_px: Vec2) -> ScreenFit {
        ScreenFit::new(self.stage, screen_px)
    }

    /// The key's opacity `seconds` into its flashing loop.
    pub fn flash_alpha(&self, seconds: f64) -> f32 {
        let frames = self.flash_alphas.len();
        let frame = (seconds.max(0.0) * f64::from(self.fps)) as usize % frames;
        self.flash_alphas[frame]
    }

    fn style(field: &FieldSpec, colour: Color32) -> FieldStyle {
        field.style(colour).auto_sized(AutoSize::Left)
    }

    /// The width of `field` after it sizes itself to `text`.
    fn sized_width(painter: &Painter, field: &FieldSpec, text: &str) -> f32 {
        let natural = natural_width(
            painter,
            text,
            &field.geometry,
            Self::style(field, Color32::WHITE),
        );
        let sized = field.geometry.auto_sized(AutoSize::Left, natural);
        sized.right - sized.left
    }

    fn measure(&self, painter: &Painter, layout: &UiLayout, hint: &ButtonHint) -> HintRow {
        let key = self.hint.key_caption(hint.key.label());
        let label = self.hint.label_text(&self.rules, layout, &hint.label);
        let key_box = Self::sized_width(painter, &self.key_field, &key);
        let label_box = Self::sized_width(painter, &self.label, &label);
        let label_shift = self.hint.label_shift(key_box);
        let bounds = self.hint.row_bounds(
            self.key_field.geometry.left,
            key_box,
            self.label.geometry.left,
            label_box,
        );
        HintRow {
            key,
            label,
            label_shift,
            left: bounds.left,
            right: bounds.right,
        }
    }

    /// Paints `hints` as the button bar menu shows them, centred at the bottom of the screen's
    /// safe rectangle, in a painter whose coordinates are the fit's movie units. `seconds`
    /// drives the flashing.
    #[allow(
        clippy::too_many_arguments,
        reason = "one call per frame from each menu"
    )]
    pub fn paint(
        &self,
        painter: &Painter,
        layout: &UiLayout,
        fit: &ScreenFit,
        safe_zone: SafeZone,
        tint: Color32,
        hints: &[ButtonHint],
        seconds: f64,
    ) {
        let holder = Pos2::new(fit.visible.center().x, fit.visible.max.y - safe_zone.y);
        self.paint_at(
            painter,
            layout,
            holder + self.bar_offset,
            None,
            tint,
            hints,
            seconds,
        );
    }

    /// Paints `hints` in the menu's own movie, on a painter whose coordinates are the movie's:
    /// the bar sits at `placement.origin` over a shaded background.
    pub fn paint_in_movie(
        &self,
        painter: &Painter,
        layout: &UiLayout,
        placement: &MoviePlacement,
        tint: Color32,
        hints: &[ButtonHint],
        seconds: f64,
    ) {
        self.paint_at(
            painter,
            layout,
            placement.origin,
            Some(placement.backdrop),
            tint,
            hints,
            seconds,
        );
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "the shared body of the two ways to place the bar"
    )]
    fn paint_at(
        &self,
        painter: &Painter,
        layout: &UiLayout,
        bar: Pos2,
        backdrop: Option<Shade>,
        tint: Color32,
        hints: &[ButtonHint],
        seconds: f64,
    ) {
        let rows: Vec<HintRow> = hints
            .iter()
            .map(|hint| self.measure(painter, layout, hint))
            .collect();
        let positions = row_positions(&rows, self.hint.gap);
        let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
            return;
        };
        let last_x = positions[positions.len() - 1];
        let width = last_x + last.right - first.left;
        let internal_x = self.hint.centred_origin(bar.x, width);
        let left = internal_x + first.left;
        let right = internal_x + last_x + last.right;
        let left_origin = Pos2::new(left - self.left_bracket.bounds().width(), bar.y);
        let right_origin = Pos2::new(right, bar.y);
        if let Some(backdrop) = backdrop {
            let hints_box = Rect::from_min_max(
                Pos2::new(left, bar.y + self.row_extent[0]),
                Pos2::new(right, bar.y + self.row_extent[1]),
            );
            let shaded = hints_box
                .union(self.left_bracket.bounds().translate(left_origin.to_vec2()))
                .union(
                    self.right_bracket
                        .bounds()
                        .translate(right_origin.to_vec2()),
                );
            fill(painter, shaded, backdrop.colour(tint));
        }
        self.left_bracket.paint(painter, tint, left_origin);
        self.right_bracket.paint(painter, tint, right_origin);
        for ((hint, row), x) in hints.iter().zip(&rows).zip(positions) {
            self.paint_hint(
                painter,
                tint,
                hint,
                row,
                Vec2::new(internal_x + x, bar.y),
                seconds,
            );
        }
    }

    fn paint_hint(
        &self,
        painter: &Painter,
        tint: Color32,
        hint: &ButtonHint,
        row: &HintRow,
        origin: Vec2,
        seconds: f64,
    ) {
        let enabled_alpha = if hint.enabled {
            1.0
        } else {
            self.disabled_alpha
        };
        let key_alpha = if hint.flashing {
            enabled_alpha * self.flash_alpha(seconds)
        } else {
            enabled_alpha
        };
        let key_colour = faded(self.key_field.shade.colour(tint), key_alpha);
        paint_field(
            painter,
            &self.key_field.translated(origin).geometry,
            &row.key,
            Self::style(&self.key_field, key_colour),
        );
        let label_colour = faded(self.label.shade.colour(tint), enabled_alpha);
        let label_origin = origin + Vec2::new(row.label_shift, 0.0);
        paint_field(
            painter,
            &self.label.translated(label_origin).geometry,
            &row.label,
            Self::style(&self.label, label_colour),
        );
    }
}

/// One hint measured: its texts, how far the code moves its label, and its bounds relative to
/// its registration point.
struct HintRow {
    key: String,
    label: String,
    label_shift: f32,
    left: f32,
    right: f32,
}

/// Each hint's x: the next starts its predecessor's width plus `gap` further.
fn row_positions(rows: &[HintRow], gap: f32) -> Vec<f32> {
    let mut x = 0.0;
    rows.iter()
        .map(|row| {
            let at = x;
            x += row.right - row.left + gap;
            at
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_layout::test_support::assert_close;

    fn row(left: f32, right: f32) -> HintRow {
        HintRow {
            key: String::new(),
            label: String::new(),
            label_shift: 0.0,
            left,
            right,
        }
    }

    #[test]
    fn a_wider_screen_shows_more_of_the_stage_around_its_centre() {
        let stage = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 50.0));
        let fit = ScreenFit::new(stage, Vec2::new(400.0, 100.0));
        assert_eq!(
            fit.visible,
            Rect::from_min_max(Pos2::new(-50.0, 0.0), Pos2::new(150.0, 50.0))
        );
        assert_eq!(fit.transform * fit.visible.min, Pos2::ZERO);
        assert_eq!(fit.transform * fit.visible.max, Pos2::new(200.0, 50.0));
    }

    #[test]
    fn the_bar_is_rasterised_at_the_density_it_is_shown_at_and_never_magnified() {
        let stage = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0));
        for (width, height, density) in [
            (1280.0, 720.0, 1.0),
            (1920.0, 1080.0, 1.5),
            (2560.0, 1440.0, 2.0),
            (2560.0, 1080.0, 1.5),
        ] {
            let fit = ScreenFit::new(stage, Vec2::new(width, height));
            assert_close(fit.pixels_per_point, density);
            assert_eq!(fit.transform.scaling, 1.0);
            assert_close(fit.visible.height(), 720.0);
        }
    }

    /// The movie-to-points transform of the bar when its context ran at the shell's density and
    /// the layer scaled the bar up to the screen.
    fn magnifying_transform(stage: Rect, screen_points: Vec2) -> TSTransform {
        let scale = (screen_points.x / stage.width()).min(screen_points.y / stage.height());
        let visible = Rect::from_center_size(stage.center(), screen_points / scale);
        TSTransform::new(-visible.min.to_vec2() * scale, scale)
    }

    #[test]
    fn a_movie_point_lands_on_the_same_window_pixel_as_when_the_layer_was_magnified() {
        let stage = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0));
        let shell_density = 0.617;
        for window in [
            Vec2::new(1280.0, 720.0),
            Vec2::new(1920.0, 1080.0),
            Vec2::new(2560.0, 1440.0),
        ] {
            let fit = ScreenFit::new(stage, window);
            let magnifying = magnifying_transform(stage, window / shell_density);
            for point in [
                Pos2::new(0.0, 0.0),
                Pos2::new(640.0, 700.0),
                Pos2::new(1280.0, 720.0),
            ] {
                let native = fit.transform * point * fit.pixels_per_point;
                let before = magnifying * point * shell_density;
                assert!(
                    (native - before).length() < 0.01,
                    "{window:?} {point:?}: {native:?} vs {before:?}"
                );
            }
        }
    }

    #[test]
    fn each_hint_starts_its_predecessors_width_plus_the_gap_further() {
        let rows = [row(-1.0, 9.0), row(0.0, 5.0), row(2.0, 4.0)];
        assert_eq!(row_positions(&rows, 3.0), [0.0, 13.0, 21.0]);
    }

    fn key_at(frame: u32, mult: f32, add: f32) -> TrackKey {
        let mut placement = crate::ui_layout::test_support::placement(0.0, 0.0).local;
        placement.color = ColorTransform {
            mult: [1.0, 1.0, 1.0, mult],
            add: [0.0, 0.0, 0.0, add],
        };
        TrackKey { frame, placement }
    }

    const OPAQUE: ColorTransform = ColorTransform::IDENTITY;

    #[test]
    fn the_flash_loop_covers_its_first_frame_up_to_the_jump_back_and_holds_keys_between_frames() {
        let track = [
            key_at(1, 1.0, 0.0),
            key_at(3, 0.5, 0.0),
            key_at(5, 0.25, 0.0),
        ];
        let alphas = loop_alphas(&track, &OPAQUE, 2..6);
        assert_eq!(alphas, [1.0, 0.5, 0.5, 0.25]);
    }

    #[test]
    fn the_flash_opacity_counts_the_added_alpha_and_starts_from_the_base() {
        let track = [key_at(4, 0.5, 51.0)];
        let base = ColorTransform {
            mult: [1.0, 1.0, 1.0, 0.75],
            add: [0.0; 4],
        };
        let alphas = loop_alphas(&track, &base, 3..5);
        assert_close(alphas[0], 0.75);
        assert_close(alphas[1], 0.7);
    }

    fn field_at(y: f32, height: f32) -> FieldGeometry {
        let metrics = crate::ui_layout::scaleform_text::FontMetrics {
            ascent: 0.9,
            descent: 0.2,
        };
        FieldGeometry::content_box(
            (0.0, y),
            10.0,
            height,
            16.0,
            crate::ui_layout::values::Align::Left,
            metrics,
        )
    }

    #[test]
    fn the_row_extent_spans_both_fields_whichever_reaches_further() {
        let label = field_at(2.0, 20.0);
        let lower_key = field_at(10.0, 20.0);
        let higher_key = field_at(-6.0, 20.0);
        assert_eq!(
            row_extent(&lower_key, &label),
            [label.top, lower_key.bottom]
        );
        assert_eq!(
            row_extent(&higher_key, &label),
            [higher_key.top, label.bottom]
        );
        assert_eq!(row_extent(&label, &label), [label.top, label.bottom]);
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the converted interface"]
    fn the_installed_backdrop_band_is_pinned_to_the_authored_fields() {
        let bar = HintBarLayout::resolve(&crate::ui_layout::test_support::installed_layout())
            .expect("the installed hint bar resolves");
        let (key, label) = (&bar.key_field.geometry, &bar.label.geometry);
        println!(
            "key {}..{} label {}..{} extent {:?}",
            key.top, key.bottom, label.top, label.bottom, bar.row_extent
        );
        assert_close(bar.row_extent[0], 2.0);
        assert_close(bar.row_extent[1], 28.85);
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the converted interface"]
    fn the_installed_flash_loops_between_its_label_and_the_jump_back() {
        let bar = HintBarLayout::resolve(&crate::ui_layout::test_support::installed_layout())
            .expect("the installed hint bar resolves");
        let alphas = &bar.flash_alphas;
        assert!(alphas.len() > 2);
        assert_close(alphas[0], 1.0);
        assert!(alphas.iter().all(|alpha| (0.0..=1.0).contains(alpha)));
        assert!(alphas.iter().any(|alpha| *alpha < 0.5));
    }
}
