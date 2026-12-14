//! The container screen's quantity menu (`QuantityMenu_mc`, class `Shared.AS3.QuantityMenu`):
//! its label, the count, its brackets and its scroll bar, drawn from the class symbol's own
//! children placed where the menu clip places the instance. The instance rests invisible (its
//! alpha is 0) until `OpenMenu` sets the alpha the movie gives it; the symbol's children carry
//! none of that, so they are read in the symbol's space.

use egui::{Color32, Painter, Pos2, Rect, Vec2};

use crate::assets::pipboy_art::FixedArt;
use crate::rendering::scaleform::art::ArtCanvas;
use crate::rendering::scaleform::scaleform_text::{FieldSpec, TextAutoSize};
use crate::rendering::scaleform::shapes::{OutlinedShape, rect_of};
use crate::sim::quantity::Quantity;
use crate::ui_layout::set_text::SetTextRules;
use crate::ui_layout::values::Matrix;
use crate::ui_layout::{
    LiteralKey, PlacementKey, ShapeKey, TextKey, UiLayout, UiLayoutError, key_check_fields,
};

macro_rules! symbol_path {
    ($tail:literal) => {
        concat!("[Shared.AS3.QuantityMenu]/", $tail)
    };
}

macro_rules! bracket_path {
    ($tail:literal) => {
        concat!("[Shared.AS3.QuantityMenu]/QuantityBracketHolder_mc/", $tail)
    };
}

macro_rules! scrollbar_path {
    ($tail:literal) => {
        concat!("[Shared.AS3.QuantityMenu]/QuantityScrollbar_mc/", $tail)
    };
}

pub struct QuantityKeys {
    /// The instance in the menu clip.
    instance: PlacementKey,
    /// The alpha `OpenMenu` gives the instance.
    open_alpha: LiteralKey,
    /// The steps `onMouseWheel` gives the count, one for each way the wheel turns.
    wheel_steps: LiteralKey,
    label: TextKey,
    value: TextKey,
    left_bracket: PlacementKey,
    right_bracket: PlacementKey,
    bottom_bracket: ShapeKey,
    track: ShapeKey,
    thumb: ShapeKey,
    left_arrow: PlacementKey,
    right_arrow: PlacementKey,
    left_arrow_glyph: ShapeKey,
    right_arrow_glyph: ShapeKey,
}

key_check_fields!(QuantityKeys {
    instance,
    open_alpha,
    wheel_steps,
    label,
    value,
    left_bracket,
    right_bracket,
    bottom_bracket,
    track,
    thumb,
    left_arrow,
    right_arrow,
    left_arrow_glyph,
    right_arrow_glyph,
});

impl QuantityKeys {
    pub const fn of(movie: &'static str) -> Self {
        Self {
            instance: PlacementKey::new(movie, "[ContainerMenu]/QuantityMenu_mc"),
            open_alpha: LiteralKey::new(movie, "Shared.AS3.QuantityMenu.OpenMenu#alpha=", 1),
            wheel_steps: LiteralKey::new(
                movie,
                "Shared.AS3.QuantityMenu.onMouseWheel#modifyQuantity(0)",
                2,
            ),
            label: TextKey::new(movie, symbol_path!("Label_tf")),
            value: TextKey::new(movie, symbol_path!("Value_tf")),
            left_bracket: PlacementKey::new(movie, bracket_path!("QuantityMenuLeftBracket_mc")),
            right_bracket: PlacementKey::new(movie, bracket_path!("QuantityMenuRightBracket_mc")),
            bottom_bracket: ShapeKey::new(movie, bracket_path!("QuantityMenuBottomBracket_mc/@1")),
            track: ShapeKey::new(movie, scrollbar_path!("Track_mc/@1")),
            thumb: ShapeKey::new(movie, scrollbar_path!("Thumb_mc/@1")),
            left_arrow: PlacementKey::new(movie, scrollbar_path!("LeftArrow_mc")),
            right_arrow: PlacementKey::new(movie, scrollbar_path!("RightArrow_mc")),
            left_arrow_glyph: ShapeKey::new(movie, scrollbar_path!("LeftArrow_mc/@1")),
            right_arrow_glyph: ShapeKey::new(movie, scrollbar_path!("RightArrow_mc/@1")),
        }
    }
}

/// An art clip and where a click on it lands, in the menu clip's space.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Arrow {
    matrix: Matrix,
    hit: Rect,
    /// What a click does to the count: the movie's `onArrowMouseDown` steps it by one.
    step: i64,
}

/// The quantity menu resolved, in the menu clip's space.
#[derive(Debug, Clone)]
pub struct QuantityLayout {
    alpha: f32,
    /// What one wheel line turned away from the user adds to the count.
    wheel_step: i64,
    label: FieldSpec,
    label_text: String,
    value: FieldSpec,
    brackets: [Matrix; 2],
    bottom_bracket: OutlinedShape,
    track: OutlinedShape,
    thumb: OutlinedShape,
    arrows: [Arrow; 2],
}

/// `matrix` moved by `offset`.
fn moved(matrix: Matrix, offset: Vec2) -> Matrix {
    Matrix {
        tx: matrix.tx + offset.x,
        ty: matrix.ty + offset.y,
        ..matrix
    }
}

impl QuantityLayout {
    /// The menu as the movie authors it; the label shows its authored text through `rules`.
    pub fn resolve(
        layout: &UiLayout,
        keys: &QuantityKeys,
        rules: &SetTextRules,
    ) -> Result<Self, UiLayoutError> {
        let instance = layout.get(&keys.instance)?.world.matrix;
        let offset = Vec2::new(instance.tx, instance.ty);
        let placed = |key: &PlacementKey| -> Result<Matrix, UiLayoutError> {
            Ok(moved(layout.get(key)?.world.matrix, offset))
        };
        let shape = |key: &ShapeKey| -> Result<OutlinedShape, UiLayoutError> {
            Ok(OutlinedShape::resolve(layout, key)?.translated(offset))
        };
        let arrow = |clip: &PlacementKey, glyph: &ShapeKey, step| -> Result<Arrow, UiLayoutError> {
            let glyph = layout.get(glyph)?;
            Ok(Arrow {
                matrix: placed(clip)?,
                hit: rect_of(glyph.placement.world.matrix.bounds(glyph.bounds)).translate(offset),
                step,
            })
        };
        Ok(Self {
            alpha: layout.lit_number(&keys.open_alpha, 0)? as f32,
            wheel_step: wheel_step(layout, &keys.wheel_steps)?,
            label: FieldSpec::resolve(layout, &keys.label, TextAutoSize::None)?.translated(offset),
            label_text: crate::rendering::pipboy::pages::inv::authored_text(
                layout,
                &keys.label,
                rules,
            )?,
            value: FieldSpec::resolve(layout, &keys.value, TextAutoSize::None)?.translated(offset),
            brackets: [placed(&keys.left_bracket)?, placed(&keys.right_bracket)?],
            bottom_bracket: shape(&keys.bottom_bracket)?,
            track: shape(&keys.track)?,
            thumb: shape(&keys.thumb)?,
            arrows: [
                arrow(&keys.left_arrow, &keys.left_arrow_glyph, -1)?,
                arrow(&keys.right_arrow, &keys.right_arrow_glyph, 1)?,
            ],
        })
    }

    /// Where the thumb's left edge sits for `quantity`. Assumption, unmeasured, pending vanilla
    /// capture: `Option_Scrollbar` computes its thumb's travel in code the document does not
    /// hold, so the thumb slides inside the track from its left end at nothing to its right end
    /// at the whole stack (`OpenMenu` sets the bar's minimum to 0).
    fn thumb_left(&self, quantity: &Quantity) -> f32 {
        let track = self.track.bounds();
        let travel = track.width() - self.thumb.bounds().width();
        let share = quantity.value() as f32 / quantity.max().max(1) as f32;
        track.min.x + travel * share
    }

    /// Draws the open menu showing `quantity`. Assumption, unmeasured, pending vanilla capture:
    /// the brackets stay where the movie authors them; `FitBrackets` fits them to the label in
    /// code the document holds only in part.
    pub fn draw(
        &self,
        painter: &Painter,
        canvas: &mut impl ArtCanvas,
        quantity: &Quantity,
        tint: Color32,
    ) {
        let mut painter = painter.clone();
        painter.multiply_opacity(self.alpha);
        let colour = canvas.tint();
        self.label.paint(&painter, &self.label_text, tint);
        self.value
            .paint(&painter, &quantity.value().to_string(), tint);
        for bracket in &self.brackets {
            canvas.draw_fixed_affine(FixedArt::ContainerQuantityBracket, 0, bracket, colour);
        }
        self.bottom_bracket.paint(&painter, tint);
        self.track.paint(&painter, tint);
        let shift = self.thumb_left(quantity) - self.thumb.bounds().min.x;
        self.thumb
            .translated(Vec2::new(shift, 0.0))
            .paint(&painter, tint);
        for arrow in &self.arrows {
            canvas.draw_fixed_affine(FixedArt::ContainerScrollbarArrow, 0, &arrow.matrix, colour);
        }
    }

    /// How much `lines` whole wheel lines (positive away from the user) change the count: the
    /// menu's `onMouseWheel` steps it once a wheel event, which a line is.
    pub fn wheel(&self, lines: i32) -> i64 {
        i64::from(lines) * self.wheel_step
    }

    /// The step a click at `at` gives the count, on one of the scroll bar's arrows.
    pub fn click(&self, at: Pos2) -> Option<i64> {
        self.arrows
            .iter()
            .find(|arrow| arrow.hit.contains(at))
            .map(|arrow| arrow.step)
    }
}

/// The step a wheel line turned away from the user gives the count, from `onMouseWheel`'s two
/// calls of `modifyQuantity`, which must step by the same amount either way. Assumption,
/// unmeasured, pending vanilla capture: the first call, which raises the count, is the one for a
/// wheel turned away from the user; the document does not hold which test of the wheel's
/// `delta` leads to which call.
fn wheel_step(layout: &UiLayout, key: &LiteralKey) -> Result<i64, UiLayoutError> {
    let (up, down) = (layout.lit_number(key, 0)?, layout.lit_number(key, 1)?);
    if up > 0.0 && down.total_cmp(&-up).is_eq() && up.fract().abs() < f64::EPSILON {
        Ok(up as i64)
    } else {
        Err(UiLayoutError::unresolved(
            key.movie,
            key.path,
            format!("the wheel steps {up} and {down} are not one whole step either way"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::inventory::ItemId;

    /// The installed movie's menu resolves, and its thumb runs from the track's left end to its
    /// right end.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_installed_quantity_menu_resolves_and_its_thumb_spans_the_track() {
        let layout = crate::ui_layout::test_support::installed_layout();
        let screen = super::super::layout::ContainerMenuLayout::resolve(&layout).unwrap();
        let menu = &screen.quantity;
        let track = menu.track.bounds();

        let at = |value: u32| {
            let mut quantity = Quantity::new(ItemId(0), 10, 1);
            quantity.set(value);
            menu.thumb_left(&quantity)
        };

        assert_eq!(menu.label_text, layout.translate_text("$QUANTITY").unwrap());
        assert!((at(10) + menu.thumb.bounds().width() - track.max.x).abs() < 1e-3);
        assert!(at(1) > track.min.x && at(1) < at(10));
        assert_eq!(menu.click(menu.arrows[1].hit.center()), Some(1));
        assert_eq!((menu.wheel(1), menu.wheel(-3)), (1, -3));
    }
}
