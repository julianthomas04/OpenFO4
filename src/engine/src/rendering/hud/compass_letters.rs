//! The compass letters: N, E, S and W at bearings 0, 90, 180 and 270, each drawn as the movie's
//! `DirectionMarkerWidget` symbol (the `Direction_tf` text field below the baseline and a tick
//! under the bar) at its place on the strip, their text the translate strings
//! `$Compass_North`, `$Compass_East`, `$Compass_South` and `$Compass_West`.
//!
//! A letter is drawn whole while it is inside the strip's half angle and not at all outside it:
//! in the vanilla capture job `20261214-0057-hud_compass_strip` no letter shows partly cut or
//! faded, a letter at 45 degrees off the view is drawn at full colour and one at exactly 50 is
//! absent. Pending: the exact threshold between 45 and 50 degrees.

use super::compass_strip::Strip;
use super::field_text::{ScreenMap, TextItem};
use super::layout::Layout;
use super::quad::{PxRect, QuadBuilder};
use super::shape::{StageRect, shown_fill, stage_rect};
use super::text_face::TextFace;
use crate::rendering::ui_colour::UiTint;
use crate::ui_layout::{KeyGroup, ShapeKey, TextKey, TranslateKey, UiLayout, UiLayoutError};

const MOVIE: &str = "HUDMenu";
const TEXT: TextKey = TextKey::new(MOVIE, "[DirectionMarkerWidget]/Direction_tf");
const TICK: ShapeKey = ShapeKey::new(MOVIE, "[DirectionMarkerWidget]/@2");
/// The letters and the compass bearings they stand at.
const LETTERS: [(TranslateKey, f32); 4] = [
    (TranslateKey::text("$Compass_North"), 0.0),
    (TranslateKey::text("$Compass_East"), 90.0),
    (TranslateKey::text("$Compass_South"), 180.0),
    (TranslateKey::text("$Compass_West"), 270.0),
];

/// The letter keys, checked at boot.
pub static KEYS: KeyGroup = KeyGroup(&[
    &TEXT,
    &TICK,
    &LETTERS[0].0,
    &LETTERS[1].0,
    &LETTERS[2].0,
    &LETTERS[3].0,
]);

/// The letters as the movie authors them, relative to the symbol's registration point.
#[derive(Debug, Clone, PartialEq)]
pub struct LetterSpec {
    face: TextFace,
    tick: StageRect,
    tick_colour: [f32; 4],
    /// Each letter's text and the bearing it stands at.
    letters: Vec<(String, f32)>,
}

impl LetterSpec {
    pub fn resolve(layout: &UiLayout) -> Result<Self, UiLayoutError> {
        let tick = layout.get(&TICK)?;
        let letters = LETTERS
            .iter()
            .map(|(key, bearing)| Ok((layout.get(key)?, *bearing)))
            .collect::<Result<_, UiLayoutError>>()?;
        Ok(Self {
            face: TextFace::resolve(layout, &TEXT, None)?,
            tick: stage_rect(MOVIE, TICK.path, &tick)?,
            tick_colour: shown_fill(MOVIE, TICK.path, &tick)?,
            letters,
        })
    }

    /// The font family the letters are drawn in.
    pub fn family(&self) -> &str {
        &self.face.family
    }

    /// Draws the letters inside the strip for a view facing `heading` (compass degrees), with the
    /// symbol's registration point at the stage point `holder` offset along the strip: the ticks
    /// into `qb`, the text into `items`.
    pub fn emit(
        &self,
        qb: &mut QuadBuilder,
        items: &mut Vec<TextItem>,
        layout: &Layout,
        holder: (f32, f32),
        strip: Strip,
        heading: f32,
        tint: &UiTint,
    ) {
        let map = ScreenMap {
            origin: layout.stage_point(0.0, 0.0),
            scale: layout.scale(),
        };
        for (text, bearing) in &self.letters {
            let Some(offset) = strip.offset_of_bearing(*bearing, heading) else {
                continue;
            };
            let (x, y) = (holder.0 + offset, holder.1);
            let (tick_x, tick_y) = layout.stage_point(x + self.tick.x, y + self.tick.y);
            qb.rect(
                PxRect {
                    x: tick_x,
                    y: tick_y,
                    w: layout.s(self.tick.w),
                    h: layout.s(self.tick.h),
                },
                self.tick_colour,
            );
            items.push(self.face.item(
                self.face.geometry.translated(x, y),
                text.clone(),
                map,
                tint,
            ));
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::rendering::hud::compass_strip::HALF_ANGLE_DEG;
    use crate::rendering::hud::quad::{HudVertex, recorded_rects};
    use crate::ui_layout::test_support::{font_config_json, instance, movie_json, text_character};

    const TINT: UiTint = UiTint {
        color: [1.0; 3],
        opacity: 1.0,
    };
    const HOLDER: (f32, f32) = (640.0, 660.0);
    /// Stage pixels per degree of the test strip.
    const SCALE: f32 = 3.0;

    pub(in crate::rendering::hud) fn translate() -> String {
        json!({
            "format": 1, "extractor": 1, "kind": "translate", "language": "en",
            "entries": {"$Compass_North": "N", "$Compass_East": "E",
                        "$Compass_South": "S", "$Compass_West": "W"},
            "unresolved": {},
        })
        .to_string()
    }

    /// The symbol's characters and instances: a 64 wide text field centred below the
    /// registration point and a 2 x 7 tick at x 0, as the game authors them.
    pub(in crate::rendering::hud) fn symbol_parts() -> (Value, Value) {
        let mut text = instance(101, "text", -30.0, 5.75);
        text["world"]["matrix"] = json!([1, 0, 0, 1, -30, 5.75]);
        let characters = json!({
            "101": text_character([-2.0, -2.0, 62.0, 27.05]),
            "102": {"kind": "shape", "bounds": [-1, 0.1, 1, 7.1],
                  "fills": [{"type": "solid", "color": [255, 255, 255, 255]}], "lines": [], "paths": []},
        });
        let instances = json!({
            "[DirectionMarkerWidget]/Direction_tf": text,
            "[DirectionMarkerWidget]/@2": instance(102, "shape", 0.0, 0.0),
        });
        (characters, instances)
    }

    /// The letters of the synthetic symbol, for the compass and scene tests.
    pub(in crate::rendering::hud) fn synthetic() -> LetterSpec {
        LetterSpec::resolve(&layout(&translate())).unwrap()
    }

    fn layout(translate: &str) -> UiLayout {
        let (characters, instances) = symbol_parts();
        let parts = json!({"characters": characters, "instances": instances});
        UiLayout::from_documents(
            translate,
            &font_config_json(),
            &[(MOVIE, &movie_json(MOVIE, &parts))],
        )
        .unwrap()
    }

    /// The letters drawn at `heading`: each text with its field's centre x, and each tick's
    /// `[left, top, width, height]`, in stage pixels of a 1280 x 720 framebuffer.
    fn drawn(heading: f32) -> (Vec<(String, f32)>, Vec<[f32; 4]>) {
        let spec = LetterSpec::resolve(&layout(&translate())).unwrap();
        let fb = (1280, 720);
        let mut verts: Vec<HudVertex> = Vec::new();
        let mut items = Vec::new();
        let mut qb = QuadBuilder::new(&mut verts, 1280.0, 720.0, 0.0, [0.0; 4]);
        spec.emit(
            &mut qb,
            &mut items,
            &Layout::hud_stage(fb),
            HOLDER,
            Strip::with_scale(SCALE),
            heading,
            &TINT,
        );
        qb.finish();
        let texts = items
            .iter()
            .map(|item| {
                let centre = f32::midpoint(item.geometry.left, item.geometry.right);
                (item.text.clone(), centre)
            })
            .collect();
        let ticks = recorded_rects(&verts, (1280.0, 720.0))
            .into_iter()
            .map(|(r, _)| [r.x, r.y, r.w, r.h])
            .collect();
        (texts, ticks)
    }

    fn assert_near(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-3, "{actual} vs {expected}");
    }

    #[test]
    fn facing_north_only_n_shows_centred_with_its_tick_below_the_baseline() {
        let (texts, ticks) = drawn(0.0);
        assert_eq!(texts.len(), 1);
        assert_eq!(texts[0].0, "N");
        assert_near(texts[0].1, 640.0);
        assert_eq!(ticks.len(), 1);
        for (actual, expected) in ticks[0].iter().zip([639.0, 660.1, 2.0, 7.0]) {
            assert_near(*actual, expected);
        }
    }

    #[test]
    fn turning_right_moves_the_letters_left_by_the_strip_scale() {
        let (texts, ticks) = drawn(20.0);
        assert_eq!(texts.len(), 1);
        assert_near(texts[0].1, 640.0 - 20.0 * SCALE);
        assert_near(ticks[0][0], 640.0 - 20.0 * SCALE - 1.0);
        let (texts, _) = drawn(80.0);
        assert_eq!(texts.len(), 1);
        assert_eq!(texts[0].0, "E");
        assert_near(texts[0].1, 640.0 + 10.0 * SCALE);
    }

    #[test]
    fn north_shows_across_the_wrap_at_360_degrees() {
        let (texts, _) = drawn(350.0);
        assert_eq!(texts.len(), 1);
        assert_eq!(texts[0].0, "N");
        assert_near(texts[0].1, 640.0 + 10.0 * SCALE);
    }

    #[test]
    fn a_letter_is_drawn_whole_inside_the_half_angle_and_not_at_all_from_it_on() {
        let east_at = |relative: f32| {
            let (texts, ticks) = drawn(90.0 - relative);
            assert_eq!(texts.len(), ticks.len(), "every letter comes with its tick");
            texts.iter().filter(|(text, _)| text == "E").count()
        };
        assert_eq!(east_at(HALF_ANGLE_DEG - 0.1), 1);
        assert_eq!(east_at(-(HALF_ANGLE_DEG - 0.1)), 1);
        for outside in [HALF_ANGLE_DEG, HALF_ANGLE_DEG + 0.1] {
            assert_eq!(east_at(outside), 0, "{outside}");
            assert_eq!(east_at(-outside), 0, "{outside}");
        }
    }

    #[test]
    fn halfway_between_two_letters_both_show_at_the_strip_edges() {
        let (texts, _) = drawn(225.0);
        let names: Vec<_> = texts.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(names, ["S", "W"]);
        assert_near(texts[0].1, 640.0 - 45.0 * SCALE);
        assert_near(texts[1].1, 640.0 + 45.0 * SCALE);
    }

    /// The letters' font size in the game's `HUDMenu` (`Direction_tf`, stage pixels).
    const GAME_LETTER_SIZE: f64 = 19.0;
    /// Measured shadow offset of the letter N at 1920x1080 in the original: 2.0 px in x and y,
    /// +- 0.1 (capture job `20261217-1044-hud_compass_l`).
    const MEASURED_OFFSET_PX: f32 = 2.0;
    const MEASURED_TOLERANCE_PX: f32 = 0.1;

    #[test]
    fn a_letter_at_the_games_font_size_has_the_measured_shadow_offset_at_1080p() {
        let (mut characters, instances) = symbol_parts();
        characters["101"]["size"] = json!(GAME_LETTER_SIZE);
        let parts = json!({"characters": characters, "instances": instances});
        let layout = UiLayout::from_documents(
            &translate(),
            &font_config_json(),
            &[(MOVIE, &movie_json(MOVIE, &parts))],
        )
        .unwrap();
        let spec = LetterSpec::resolve(&layout).unwrap();
        let mut verts: Vec<HudVertex> = Vec::new();
        let mut items = Vec::new();
        let mut qb = QuadBuilder::new(&mut verts, 1920.0, 1080.0, 0.0, [0.0; 4]);
        spec.emit(
            &mut qb,
            &mut items,
            &Layout::hud_stage((1920, 1080)),
            HOLDER,
            Strip::with_scale(SCALE),
            0.0,
            &TINT,
        );
        qb.finish();
        let offset = items[0]
            .shadow
            .as_ref()
            .expect("letters have a shadow")
            .offset;
        assert!(
            (offset - MEASURED_OFFSET_PX).abs() <= MEASURED_TOLERANCE_PX,
            "{offset} px against the measured {MEASURED_OFFSET_PX} px"
        );
    }

    #[test]
    fn the_letters_take_the_translated_text() {
        let translated = translate().replace("\"N\"", "\"Nord\"");
        let spec = LetterSpec::resolve(&layout(&translated)).unwrap();
        assert_eq!(spec.letters[0], ("Nord".to_owned(), 0.0));
    }

    #[test]
    fn a_missing_translation_is_refused_at_boot() {
        let missing = translate().replace("$Compass_West", "$Compass_Elsewhere");
        let error = layout(&missing).validate(&[&KEYS]).unwrap_err().to_string();
        assert!(error.contains("$Compass_West"), "{error}");
    }
}
