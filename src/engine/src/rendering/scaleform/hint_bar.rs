//! The button hint bar (`ButtonBarMenu`): drawn in screen space, centred at the bottom of the
//! screen's safe rectangle, over whatever menu is open. Each hint is its key as plain text
//! ("E)") followed by its upper-cased label; hints are spaced by a fixed gap, the row is centred
//! on the bar and bracketed. A flashing hint animates only its key, a disabled one is greyed out.
//!
//! Every menu that shows hints (the Pip-Boy shell, the perk chart) resolves one
//! [`HintBarLayout`]. A menu whose bar sits at the bottom of the screen paints it with
//! [`HintBarLayout::paint`] on a painter set up by [`ScreenFit`], over the shaded background the
//! document gives the bar (the panels' dim, [`panel_fill`]) and with the text's drop shadow; a menu
//! that places the bar in its own movie and shades it (the perk chart) paints it with
//! [`HintBarLayout::paint_in_movie`], which draws the backdrop and the text shadow its
//! [`MoviePlacement`] gives, as the document does not say per menu.

use std::ops::Range;

use egui::emath::TSTransform;
use egui::{Color32, Painter, Pos2, Rect, Vec2};

use super::paint::{faded, fill, panel_fill};
use super::scaleform_text::{FieldSpec, FieldStyle, TextAutoSize, natural_width, paint_field};
use super::shaded_background::{BackdropKeys, BackdropSpec, backdrop_keys};
use super::shadow::{PixelShadow, paint_pixel_shadowed};
use super::shapes::{Bracket, Shade, alpha_at_frame, rect_of};
use crate::rendering::game_settings::SafeZone;
use crate::ui_layout::button_hint::{
    ButtonHintKeys, ButtonHintRules, HintBounds, HintRowPlacement,
};
use crate::ui_layout::scaleform_text::{AutoSize, FieldGeometry};
use crate::ui_layout::set_text::{SetTextKeys, SetTextRules};
use crate::ui_layout::values::{ColorTransform, TrackKey};
use crate::ui_layout::{
    LiteralKey, ModuleKeys, PlacementKey, ShapeKey, StageKey, SymbolTimelineKey, UiLayout,
    UiLayoutError, key_check_fields,
};

const MOVIE: &str = "ButtonBarMenu";

/// The hint text's drop shadow of the `ButtonBarMenu` bar (the container screen and the Pip-Boy);
/// the perk chart's bar has none (see `MoviePlacement::text_shadow`). The document stores none; (b) measured in the original at 1600x900
/// on the container screen's bar (frames `cl_open_2` of job `20261214-2057-cl_xfer_click2`, and
/// `xv_B1_post` and `xv_P40_post` of `20261217-1218-cl_xfer_camera_v2`) and the Pip-Boy's
/// (`pq_list` of job `20261215-0045-quests_pipboy_quests`), on straight glyph edges with held-out
/// stems (notes `containers-looting_hint-shadow-model.md`): the shadow is the glyph coverage
/// shifted by exactly one screen pixel right and down, black, at alpha `clamp(K * coverage)` with
/// K 4.8 (5 to 8 per half), no blur, so any partly covered pixel is fully black, and over it
/// the neighbouring glyph pixel bleeds in at 0.075 (fits 0.076 to 0.10). Fractional offsets,
/// blurs and Flash drop shadow fit 2 to 4 times worse. The black is six stacked copies, each at an
/// alpha that adds up to the text's, standing in for the clamp, which egui cannot draw. The count
/// is not derived from egui's text coverage curve (its default alpha is not linear in coverage); it
/// is what the engine's capture wp33 matched on screen: fit 0.039 against the vanilla held-out
/// 0.061 and 0.088 and a noise floor of 0.03 to 0.04 (note, section "On screen").
pub(crate) const HINT_SHADOW: PixelShadow = PixelShadow {
    shift_px: 1.0,
    black_copies: 6,
    bleed_share: 0.075,
};

struct HintBarKeys {
    stage: StageKey,
    bar: PlacementKey,
    left_bracket: ShapeKey,
    right_bracket: ShapeKey,
    hint: ButtonHintKeys,
    shaded_background: BackdropKeys,
    flash: PlacementKey,
    holder_symbol: SymbolTimelineKey,
    flash_loop: LiteralKey,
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
    shaded_background: backdrop_keys!(
        MOVIE,
        "ButtonBarMenu_fla.ButtonBarHolder_1.__setProp_ButtonHintBar_mc_ButtonBarHolder_Layer1_0#ButtonHintBar_mc"
    ),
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
    set_text: SetTextKeys::new(MOVIE),
};

key_check_fields!(HintBarKeys {
    stage,
    bar,
    left_bracket,
    right_bracket,
    hint,
    shaded_background,
    flash,
    holder_symbol,
    flash_loop,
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
    /// The controller's left and right triggers, which some menus name as a hint's PC key.
    LeftTrigger,
    RightTrigger,
}

impl HintKey {
    pub const ALL: [HintKey; 14] = [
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
        HintKey::LeftTrigger,
        HintKey::RightTrigger,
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
            HintKey::LeftTrigger => "LT",
            HintKey::RightTrigger => "RT",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ButtonHint {
    pub key: HintKey,
    /// The key as the menu spells it, where that differs from [`HintKey::label`] ("TAB").
    pub key_text: Option<String>,
    pub label: String,
    pub enabled: bool,
    pub flashing: bool,
}

impl ButtonHint {
    pub fn new(key: HintKey, label: impl Into<String>) -> Self {
        Self {
            key,
            key_text: None,
            label: label.into(),
            enabled: true,
            flashing: false,
        }
    }

    /// The hint with its key spelled `text`.
    #[must_use]
    pub fn spelled(mut self, text: impl Into<String>) -> Self {
        self.key_text = Some(text.into());
        self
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
    /// The menu's own backdrop behind the brackets and the hints, drawn whatever the bar's
    /// document declares.
    pub backdrop: Shade,
    /// The menu's own text shadow, or none where the original draws none.
    pub text_shadow: Option<PixelShadow>,
}

/// The hint bar resolved from the layout.
pub struct HintBarLayout {
    stage: Rect,
    bar_offset: Vec2,
    left_bracket: Bracket,
    right_bracket: Bracket,
    key_field: FieldSpec,
    hint: ButtonHintRules,
    /// The bar's own shaded background, which the document turns on or off for the bar that
    /// [`HintBarLayout::paint`] draws.
    shaded_background: Option<BackdropSpec>,
    label: FieldSpec,
    /// The top and bottom of a hint's fields relative to the bar's registration point.
    row_extent: [f32; 2],
    /// The key's opacity on each frame of the flashing loop, from the loop's first frame.
    flash_alphas: Vec<f32>,
    fps: f32,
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
            shaded_background: BackdropSpec::resolve_when_declared(
                layout,
                &KEYS.shaded_background,
            )?,
            row_extent: row_extent(&key_field.geometry, &label.geometry),
            label,
            flash_alphas: flash_alphas(layout)?,
            fps: stage.fps,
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
        let key = self
            .hint
            .key_caption(hint.key_text.as_deref().unwrap_or(hint.key.label()));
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
            bounds,
        }
    }

    /// Paints `hints` as the button bar menu shows them, centred at the bottom of the screen's
    /// safe rectangle, in a painter whose coordinates are the fit's movie units, over the shaded
    /// background the bar's document declares (none when it declares none). `seconds` drives the
    /// flashing.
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
            self.shaded_background.map(|_| panel_fill(tint)),
            Some(HINT_SHADOW),
            tint,
            hints,
            seconds,
        );
    }

    /// Paints `hints` in the menu's own movie, on a painter whose coordinates are the movie's:
    /// the bar sits at `placement.origin` over the menu's own `placement.backdrop`, not over the
    /// shaded background of the bar's document.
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
            Some(placement.backdrop.colour(tint)),
            placement.text_shadow,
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
        shade: Option<Color32>,
        text_shadow: Option<PixelShadow>,
        tint: Color32,
        hints: &[ButtonHint],
        seconds: f64,
    ) {
        let rows: Vec<HintRow> = hints
            .iter()
            .map(|hint| self.measure(painter, layout, hint))
            .collect();
        let bounds: Vec<HintBounds> = rows.iter().map(|row| row.bounds).collect();
        let Some(HintRowPlacement {
            origins,
            left,
            right,
        }) = self.hint.place_row(bar.x, &bounds)
        else {
            return;
        };
        let left_origin = Pos2::new(left - self.left_bracket.bounds().width(), bar.y);
        let right_origin = Pos2::new(right, bar.y);
        if let Some(shade) = shade {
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
            fill(painter, shaded, shade);
        }
        self.left_bracket.paint(painter, tint, left_origin);
        self.right_bracket.paint(painter, tint, right_origin);
        for ((hint, row), x) in hints.iter().zip(&rows).zip(origins) {
            self.paint_hint(
                painter,
                tint,
                text_shadow,
                hint,
                row,
                Vec2::new(x, bar.y),
                seconds,
            );
        }
    }

    fn paint_hint(
        &self,
        painter: &Painter,
        tint: Color32,
        text_shadow: Option<PixelShadow>,
        hint: &ButtonHint,
        row: &HintRow,
        origin: Vec2,
        seconds: f64,
    ) {
        let enabled_alpha = self.hint.alpha(hint.enabled);
        let key_alpha = if hint.flashing {
            enabled_alpha * self.flash_alpha(seconds)
        } else {
            enabled_alpha
        };
        let key_colour = faded(self.key_field.shade.colour(tint), key_alpha);
        paint_text(
            painter,
            &self.key_field.translated(origin).geometry,
            &row.key,
            Self::style(&self.key_field, key_colour),
            text_shadow,
        );
        let label_colour = faded(self.label.shade.colour(tint), enabled_alpha);
        let label_origin = origin + Vec2::new(row.label_shift, 0.0);
        paint_text(
            painter,
            &self.label.translated(label_origin).geometry,
            &row.label,
            Self::style(&self.label, label_colour),
            text_shadow,
        );
    }
}

/// Draws a hint's text over its shadow, if the menu has one.
fn paint_text(
    painter: &Painter,
    geometry: &FieldGeometry,
    text: &str,
    style: FieldStyle,
    shadow: Option<PixelShadow>,
) {
    match shadow {
        Some(shadow) => {
            paint_pixel_shadowed(painter, geometry, text, style, shadow);
        }
        None => {
            paint_field(painter, geometry, text, style);
        }
    }
}

/// One hint measured: its texts, how far the code moves its label, and its bounds relative to
/// its registration point.
struct HintRow {
    key: String,
    label: String,
    label_shift: f32,
    bounds: HintBounds,
}

/// The `ButtonBarMenu` literals of a test layout that give the bar a shaded background or not.
#[cfg(test)]
pub(crate) fn shaded_background_literals(shaded: bool) -> serde_json::Value {
    use crate::ui_layout::test_support::literal;
    use serde_json::json;

    json!({"literals": {
        KEYS.shaded_background.shows.path: literal(&json!(shaded)),
        KEYS.shaded_background.method.path: literal(&json!("Shader")),
        KEYS.shaded_background.kind.path: literal(&json!("normal")),
    }})
}

/// Takes the shaded background's flag out of the `ButtonBarMenu` document of a test layout.
#[cfg(test)]
pub(crate) fn remove_shaded_background_flag(
    documents: &mut crate::ui_layout::test_support::LayoutDocuments,
) {
    let movie = documents
        .movies
        .get_mut(MOVIE)
        .expect("the test layout holds the bar's movie");
    let mut document: serde_json::Value = serde_json::from_str(movie).unwrap();
    let removed = document["literals"]
        .as_object_mut()
        .unwrap()
        .remove(KEYS.shaded_background.shows.path);
    assert!(removed.is_some(), "the flag was declared");
    *movie = document.to_string();
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::rendering::pipboy::test_layout::pipboy_layout_with_shaded_hint_bar;
    use crate::rendering::scaleform::fonts::PipBoyFonts;
    use crate::ui_layout::test_support::assert_close;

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

    const TINT: Color32 = Color32::from_rgb(20, 250, 100);

    fn bar(shaded: Option<bool>) -> (HintBarLayout, UiLayout) {
        let layout = Arc::try_unwrap(pipboy_layout_with_shaded_hint_bar(shaded))
            .unwrap_or_else(|_| unreachable!("a fresh layout has one owner"));
        (HintBarLayout::resolve(&layout).unwrap(), layout)
    }

    fn shapes_painted_for(
        shaded: Option<bool>,
        hints: &[ButtonHint],
    ) -> (HintBarLayout, Vec<egui::Shape>) {
        let (bar, layout) = bar(shaded);
        let ctx = egui::Context::default();
        let defaults = egui::FontDefinitions::default();
        let bytes = defaults.font_data["Ubuntu-Light"].font.to_vec();
        ctx.set_fonts(PipBoyFonts::new(bytes.clone(), bytes).definitions());
        let fit = bar.fit(Vec2::new(1280.0, 720.0));
        let paint = |ctx: &egui::Context| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |_| {
                let painter = ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Foreground,
                    egui::Id::new("hint bar"),
                ));
                bar.paint(
                    &painter,
                    &layout,
                    &fit,
                    SafeZone { x: 0.0, y: 0.0 },
                    TINT,
                    hints,
                    0.0,
                );
            });
            output.textures_delta.clear();
            output
        };
        paint(&ctx);
        let output = paint(&ctx);
        let shapes = output
            .shapes
            .into_iter()
            .map(|clipped| clipped.shape)
            .collect();
        (bar, shapes)
    }

    fn is_shade(shape: &egui::Shape) -> bool {
        matches!(shape, egui::Shape::Rect(rect) if rect.fill == panel_fill(TINT))
    }

    fn the_rects_painted_for(
        shaded: Option<bool>,
        hints: &[ButtonHint],
    ) -> (HintBarLayout, Vec<Rect>) {
        let (bar, shapes) = shapes_painted_for(shaded, hints);
        let rects = shapes
            .iter()
            .filter(|shape| is_shade(shape))
            .map(egui::Shape::visual_bounding_rect)
            .collect();
        (bar, rects)
    }

    /// The text shapes in painted order, as the position and the colour of each.
    fn texts(shapes: &[egui::Shape]) -> Vec<(egui::Pos2, Color32)> {
        shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) => {
                    Some((text.pos, text.galley.job.sections[0].format.color))
                }
                _ => None,
            })
            .collect()
    }

    fn black_texts(shapes: &[egui::Shape]) -> usize {
        texts(shapes)
            .iter()
            .filter(|(_, colour)| *colour == Color32::BLACK)
            .count()
    }

    #[test]
    fn a_bar_without_a_text_shadow_draws_no_black_text_and_the_ordinary_bar_does() {
        let (bar, layout) = bar(Some(true));
        let placement = |text_shadow| MoviePlacement {
            origin: Pos2::new(640.0, 600.0),
            backdrop: Shade::WHITE,
            text_shadow,
        };
        let drawn = |text_shadow| {
            let ctx = egui::Context::default();
            let defaults = egui::FontDefinitions::default();
            let bytes = defaults.font_data["Ubuntu-Light"].font.to_vec();
            ctx.set_fonts(PipBoyFonts::new(bytes.clone(), bytes).definitions());
            let run = || {
                let mut output = ctx.run_ui(egui::RawInput::default(), |_| {
                    let painter = ctx.layer_painter(egui::LayerId::new(
                        egui::Order::Foreground,
                        egui::Id::new("movie bar"),
                    ));
                    bar.paint_in_movie(
                        &painter,
                        &layout,
                        &placement(text_shadow),
                        TINT,
                        &hints(),
                        0.0,
                    );
                });
                output.textures_delta.clear();
                output
            };
            run();
            let shapes: Vec<egui::Shape> = run()
                .shapes
                .into_iter()
                .map(|clipped| clipped.shape)
                .collect();
            shapes
        };
        assert_eq!(black_texts(&drawn(None)), 0);
        assert_eq!(texts(&drawn(None)).len(), hints().len() * 2);
        assert!(black_texts(&drawn(Some(HINT_SHADOW))) > 0);
        let (_, shapes) = shapes_painted_for(Some(true), &hints());
        assert_eq!(
            black_texts(&shapes),
            hints().len() * 2 * HINT_SHADOW.black_copies
        );
    }

    #[test]
    fn the_hint_shadow_is_the_measured_one() {
        assert_eq!(
            HINT_SHADOW,
            PixelShadow {
                shift_px: 1.0,
                black_copies: 6,
                bleed_share: 0.075,
            }
        );
    }

    #[test]
    fn every_hint_text_is_drawn_over_its_black_stack_and_its_bleed_one_pixel_right_and_down() {
        let (_, shapes) = shapes_painted_for(Some(true), &hints());
        let texts = texts(&shapes);
        let per_text = HINT_SHADOW.black_copies + 2;
        assert_eq!(
            texts.len(),
            hints().len() * 2 * per_text,
            "key and label of each hint"
        );
        for chunk in texts.chunks(per_text) {
            let (&(text_at, text_colour), shadow) = chunk.split_last().unwrap();
            let (black, bleed) = shadow.split_at(HINT_SHADOW.black_copies);
            assert!(
                black.iter().all(|(_, colour)| *colour == Color32::BLACK),
                "{chunk:?}"
            );
            let [r, g, b, a] = text_colour.to_srgba_unmultiplied();
            let share = |channel: u8| (f32::from(channel) * HINT_SHADOW.bleed_share).round() as u8;
            assert_eq!(
                bleed[0].1,
                Color32::from_rgba_unmultiplied(share(r), share(g), share(b), a)
            );
            for (at, _) in shadow {
                assert_close(at.x - text_at.x, 1.0);
                assert_close(at.y - text_at.y, 1.0);
            }
        }
    }
    #[test]
    fn the_shade_is_drawn_before_the_brackets_and_the_hint_text() {
        let (_, shapes) = shapes_painted_for(Some(true), &hints());
        let shade = shapes.iter().position(is_shade).expect("a shade");
        assert_eq!(shapes.iter().filter(|shape| is_shade(shape)).count(), 1);
        assert_eq!(shade, 0, "something is drawn under the shade: {shapes:?}");
        assert!(
            shapes.len() > 1
                && shapes
                    .iter()
                    .any(|shape| matches!(shape, egui::Shape::Text(_))),
            "the brackets and the text follow the shade"
        );
    }

    fn hints() -> [ButtonHint; 2] {
        [
            ButtonHint::new(HintKey::E, "Take"),
            ButtonHint::new(HintKey::R, "Close"),
        ]
    }

    #[test]
    fn the_bar_is_shaded_exactly_when_the_document_turns_the_background_on() {
        assert!(bar(Some(true)).0.shaded_background.is_some());
        assert!(bar(Some(false)).0.shaded_background.is_none());
    }

    #[test]
    fn a_document_that_does_not_declare_the_flag_gives_a_bar_without_a_shade() {
        let (bar, layout) = bar(None);
        assert!(bar.shaded_background.is_none());
        let (_, shapes) = shapes_painted_for(None, &hints());
        assert!(!shapes.iter().any(is_shade), "{shapes:?}");
        assert!(HintBarLayout::resolve(&layout).is_ok());
    }

    #[test]
    fn a_shaded_bar_is_filled_with_the_panels_dim_and_an_unshaded_one_is_not() {
        let (_, shaded) = the_rects_painted_for(Some(true), &hints());
        let (_, plain) = the_rects_painted_for(Some(false), &hints());
        assert_eq!(shaded.len(), 1);
        assert!(plain.is_empty(), "{plain:?}");
    }

    #[test]
    fn the_shade_spans_the_bracket_and_the_row_band_of_the_bar_as_laid_out() {
        let (bar, shaded) = the_rects_painted_for(Some(true), &hints());
        let [shade] = shaded[..] else {
            panic!("one shade expected, got {shaded:?}");
        };
        let origin_y = bar.fit(Vec2::new(1280.0, 720.0)).visible.max.y + bar.bar_offset.y;
        let brackets = [bar.left_bracket.bounds(), bar.right_bracket.bounds()];
        let top = brackets
            .iter()
            .map(|bracket| bracket.min.y)
            .fold(bar.row_extent[0], f32::min);
        let bottom = brackets
            .iter()
            .map(|bracket| bracket.max.y)
            .fold(bar.row_extent[1], f32::max);
        assert_close(shade.min.y, origin_y + top);
        assert_close(shade.max.y, origin_y + bottom);
        let (_, shapes) = shapes_painted_for(Some(true), &hints());
        let painted_brackets = shapes
            .iter()
            .filter(|shape| !is_shade(shape) && !matches!(shape, egui::Shape::Text(_)))
            .map(egui::Shape::visual_bounding_rect)
            .reduce(Rect::union)
            .expect("the brackets are painted");
        assert_close(shade.min.x, painted_brackets.min.x);
        assert_close(shade.max.x, painted_brackets.max.x);
    }

    #[test]
    fn more_hints_widen_the_shade_and_keep_its_height() {
        let (_, one) = the_rects_painted_for(Some(true), &hints()[..1]);
        let (_, two) = the_rects_painted_for(Some(true), &hints());
        assert!(two[0].width() > one[0].width());
        assert_close(two[0].height(), one[0].height());
    }

    #[test]
    fn a_bar_without_hints_draws_no_shade() {
        let (_, none) = the_rects_painted_for(Some(true), &[]);
        assert!(none.is_empty(), "{none:?}");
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
