//! A HUD text field resolved from the layout: its face, place and colour, and the text item it
//! draws as.

use super::field_text::{ScreenMap, TextItem};
use super::shadow;
use crate::rendering::ui_colour::UiTint;
use crate::ui_layout::scaleform_text::FieldGeometry;
use crate::ui_layout::values::TextSetting;
use crate::ui_layout::{TextKey, UiLayout, UiLayoutError};

/// Whether a text draws the HUD's drop shadow beneath it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextShadow {
    /// The shadow of [`shadow::text`]: every HUD text has it unless a measurement says otherwise.
    Drop,
    /// No shadow, for dark text on a filled bar.
    None,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextFace {
    pub family: String,
    pub geometry: FieldGeometry,
    pub colour: [u8; 3],
    pub shadow: TextShadow,
}

impl TextFace {
    /// The field `key`, in the font class `font` when the movie's code sets one, showing text set
    /// as HTML: in the format of its authored HTML run, letter spacing included.
    pub fn resolve(
        layout: &UiLayout,
        key: &TextKey,
        font: Option<&str>,
    ) -> Result<Self, UiLayoutError> {
        Self::resolve_set_as(layout, key, font, TextSetting::Html)
    }

    /// The field `key` showing text set the way `setting` says (see [`TextField::set_as`]). Use
    /// [`TextSetting::Plain`] for a field whose text native code sets as plain text, where no
    /// script call says how, and for one a script sets as plain text: its text then shows
    /// without the letter spacing of the field's authored HTML run (the one measured difference)
    /// and with the record's paragraph attributes. Assumption, unmeasured: plain text keeps the
    /// HTML run's font, size and colour.
    ///
    /// [`TextField::set_as`]: crate::ui_layout::values::TextField::set_as
    pub fn resolve_set_as(
        layout: &UiLayout,
        key: &TextKey,
        font: Option<&str>,
        setting: TextSetting,
    ) -> Result<Self, UiLayoutError> {
        let field = layout.get(key)?.set_as(setting);
        let font = font.unwrap_or(field.font.as_str());
        let colour = field.color.ok_or_else(|| {
            UiLayoutError::unresolved(key.movie, key.path, "the text field has no colour")
        })?;
        Ok(Self {
            family: layout.font_family(font)?,
            geometry: FieldGeometry::of(&field, layout.font_metrics(font)?),
            colour: [colour[0], colour[1], colour[2]],
            shadow: TextShadow::Drop,
        })
    }

    /// `text` in the field `geometry` (the face's own, or moved), single line, with the HUD's text
    /// colour and, unless the face has [`TextShadow::None`], shadow.
    pub fn item(
        &self,
        geometry: FieldGeometry,
        text: String,
        map: ScreenMap,
        tint: &UiTint,
    ) -> TextItem {
        let [_, _, _, alpha] = tint.text_rgba();
        let [r, g, b] = tint.apply_to(self.colour);
        TextItem {
            text,
            family: self.family.clone(),
            geometry,
            map,
            shrink: false,
            colour: [r, g, b, alpha],
            shadow: match self.shadow {
                TextShadow::Drop => Some(shadow::text(geometry.size, map.scale, tint)),
                TextShadow::None => None,
            },
            wrap_width: None,
            max_height: None,
            clip: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::rendering::hud::field_text::extent_of;
    use crate::rendering::ui_fonts::test_support as fonts;
    use crate::ui_layout::test_support::{instance, layout_with_movie, movie_json, text_character};
    use crate::ui_layout::values::Align;

    const MOVIE: &str = "Fixture";
    const FIELD: TextKey = TextKey::new(MOVIE, "Native_tf");
    const SPACING: f32 = 4.0;
    const TEXT: &str = "NATIVE";
    const RUN_LEFT_MARGIN: f32 = 6.0;

    /// A movie whose one field's initial HTML run carries a letter spacing of [`SPACING`] and
    /// differs from the field's record (left aligned, no margin) in its alignment and left margin.
    fn layout() -> UiLayout {
        let mut field = text_character([-2.0, -2.0, 402.0, 40.0]);
        field["flags"]["html"] = json!(true);
        field["htmlFormat"] = json!({
            "FONT.LETTERSPACING": SPACING,
            "P.ALIGN": "right",
            "TEXTFORMAT.LEFTMARGIN": RUN_LEFT_MARGIN,
        });
        let movie = movie_json(
            MOVIE,
            &json!({
                "characters": {"10": field},
                "instances": {"Native_tf": instance(10, "text", 0.0, 0.0)},
            }),
        );
        layout_with_movie(MOVIE, &movie)
    }

    /// How wide [`TEXT`] shapes in `face`, or in `face` without letter spacing.
    fn width(face: &TextFace, spacing: Option<f32>) -> f32 {
        let geometry = FieldGeometry {
            letter_spacing: spacing.unwrap_or(face.geometry.letter_spacing),
            ..face.geometry
        };
        let map = ScreenMap {
            origin: (0.0, 0.0),
            scale: 1.0,
        };
        let tint = UiTint {
            color: [1.0; 3],
            opacity: 1.0,
        };
        let item = TextItem {
            family: fonts::family(),
            ..face.item(geometry, TEXT.to_owned(), map, &tint)
        };
        extent_of(&mut fonts::ui_fonts().font_system(), &item).width
    }

    #[test]
    fn a_face_draws_its_drop_shadow_unless_it_has_none() {
        let map = ScreenMap {
            origin: (0.0, 0.0),
            scale: 1.5,
        };
        let tint = UiTint {
            color: [1.0; 3],
            opacity: 1.0,
        };
        let drawn = |shadow| {
            let face = TextFace {
                shadow,
                ..TextFace::resolve(&layout(), &FIELD, None).unwrap()
            };
            face.item(face.geometry, TEXT.to_owned(), map, &tint).shadow
        };

        assert!(drawn(TextShadow::Drop).is_some_and(|shadow| shadow.offset > 0.0));
        assert_eq!(drawn(TextShadow::None), None);
    }

    #[test]
    fn a_field_declared_as_set_as_plain_text_shapes_without_its_html_letter_spacing() {
        let layout = layout();

        let plain = TextFace::resolve_set_as(&layout, &FIELD, None, TextSetting::Plain).unwrap();
        let undeclared = TextFace::resolve(&layout, &FIELD, None).unwrap();

        let plain_advances = width(&undeclared, Some(0.0));
        assert!((width(&plain, None) - plain_advances).abs() < 0.01);
        let spaced = width(&undeclared, None);
        let gaps = (TEXT.len() - 1) as f32;
        assert!(
            spaced - plain_advances >= SPACING * gaps - 0.5,
            "spaced {spaced} against plain {plain_advances}"
        );
    }

    #[test]
    fn plain_text_takes_the_records_paragraph_and_html_text_the_runs() {
        let layout = layout();

        let plain = TextFace::resolve_set_as(&layout, &FIELD, None, TextSetting::Plain).unwrap();
        let html = TextFace::resolve(&layout, &FIELD, None).unwrap();

        assert_eq!(plain.geometry.align, Align::Left);
        assert_eq!(html.geometry.align, Align::Right);
        assert!(
            (html.geometry.left_inset - plain.geometry.left_inset - RUN_LEFT_MARGIN).abs() < 1e-3,
            "html {:?} against plain {:?}",
            html.geometry,
            plain.geometry
        );
    }
}
