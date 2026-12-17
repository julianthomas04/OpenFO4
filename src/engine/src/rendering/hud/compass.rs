//! The compass: the baseline and end ticks of `CompassBar_mc`, the panel the native engine draws
//! over the rectangle of `CompassBGHolder_mc` ([`super::compass_panel`]), and the letters, marker
//! icons and the player-set marker's number it places around `OtherMarkerHolder_mc` along the
//! strip ([`Strip`]). The bar is
//! flattened from the converted `HUDMenu` movie ([`super::clip`]) at its place on the stage;
//! everything moves with `BottomCenterGroup_mc`, which the HUD locks to the bottom centre of the
//! safe rect.

use super::art::HudArt;
use super::clip::{ClipRect, flatten_clip};
use super::compass_distance::DistanceText;
use super::compass_icons::{IconPlace, place_icons};
use super::compass_letters::LetterSpec;
use super::compass_marker_laws::CompassMarkerConfig;
use super::compass_panel::{self, PanelLook};
use super::compass_strip::Strip;
use super::field_text::TextItem;
use super::layout::Layout;
use super::quad::{HudVertex, PxRect, QuadBuilder};
use crate::rendering::game_settings::SafeZone;
use crate::rendering::safe_rect::{SafeRectAnchor, plain_origin};
use crate::rendering::ui_colour::UiTint;
use crate::sim::CompassFeed;
use crate::ui_layout::{
    BoundsKey, KeyGroup, Movie, PlacementKey, TimelineKey, UiLayout, UiLayoutError,
};

const MOVIE: &str = "HUDMenu";
const GROUP: PlacementKey = PlacementKey::new(MOVIE, "BottomCenterGroup_mc");
/// The clip the native engine fills with the letters and the location icons.
const MARKER_HOLDER: PlacementKey = PlacementKey::new(
    MOVIE,
    "BottomCenterGroup_mc/CompassWidget_mc/OtherMarkerHolder_mc",
);
/// The clip whose rectangle the native panel covers; its own hidden bitmap is not drawn.
const PANEL: BoundsKey = BoundsKey::new(
    MOVIE,
    "BottomCenterGroup_mc/CompassWidget_mc/CompassBGHolder_mc",
);

/// A static clip of the compass, read as its timeline and its place on the stage.
struct Piece {
    timeline: TimelineKey,
    placement: PlacementKey,
}

impl Piece {
    const fn new(path: &'static str) -> Self {
        Self {
            timeline: TimelineKey::new(MOVIE, path),
            placement: PlacementKey::new(MOVIE, path),
        }
    }
}

const BAR: Piece = Piece::new("BottomCenterGroup_mc/CompassWidget_mc/CompassBar_mc");

/// The compass keys, checked at boot.
pub static KEYS: KeyGroup = KeyGroup(&[
    &GROUP,
    &PANEL,
    &BAR.timeline,
    &BAR.placement,
    &MARKER_HOLDER,
]);

/// The compass as the movie authors it, in stage pixels.
#[derive(Debug)]
pub struct CompassSpec {
    /// Where the group the compass moves with is authored; the safe-rect anchor moves it from here.
    group_origin: (f32, f32),
    /// The rectangles of the bar, in drawing order.
    rects: Vec<ClipRect>,
    /// The stage y of the bottom of the bar as authored: where the player-set marker stands.
    bar_bottom: f32,
    /// The rectangle the panel covers, `[left, top, right, bottom]`.
    panel: [f32; 4],
    /// Where the marker holder's registration point is authored.
    holder_origin: (f32, f32),
    strip: Strip,
    letters: LetterSpec,
    distance: DistanceText,
}

impl CompassSpec {
    pub fn resolve(layout: &UiLayout) -> Result<Self, UiLayoutError> {
        let movie = layout.movie(MOVIE)?;
        let rects = piece_rects(layout, &movie, &BAR)?;
        if rects.is_empty() {
            return Err(UiLayoutError::unresolved(
                MOVIE,
                BAR.timeline.path,
                "the compass bar shows nothing",
            ));
        }
        let holder_origin = plain_origin(layout, &MARKER_HOLDER)?;
        let strip = Strip::resolve(MOVIE, BAR.timeline.path, holder_origin.0, &rects)?;
        let bar_bottom = rects
            .iter()
            .map(|rect| rect.y + rect.h)
            .fold(f32::NEG_INFINITY, f32::max);
        Ok(Self {
            group_origin: plain_origin(layout, &GROUP)?,
            rects,
            bar_bottom,
            panel: layout.get(&PANEL)?,
            holder_origin,
            strip,
            letters: LetterSpec::resolve(layout)?,
            distance: DistanceText::resolve(layout)?,
        })
    }

    /// The font families the letters and the distance number are drawn in.
    pub fn families(&self) -> [&str; 2] {
        [self.letters.family(), self.distance.family()]
    }

    /// The stage offset that locks `BottomCenterGroup_mc` to the bottom centre of the safe rect.
    fn shift(&self, layout: &Layout, safe_zone: SafeZone) -> (f32, f32) {
        SafeRectAnchor::BottomCenter.shift(
            layout.visible_stage_rect(),
            safe_zone,
            self.group_origin,
        )
    }

    /// The marker holder's registration point on the stage, moved with the group.
    fn holder(&self, layout: &Layout, safe_zone: SafeZone) -> (f32, f32) {
        let (dx, dy) = self.shift(layout, safe_zone);
        (self.holder_origin.0 + dx, self.holder_origin.1 + dy)
    }

    /// Draws the bar, and the letters for a view facing `heading` (compass degrees): their ticks
    /// into `qb` after the bar, their text into `items`.
    pub fn emit(
        &self,
        qb: &mut QuadBuilder,
        items: &mut Vec<TextItem>,
        layout: &Layout,
        safe_zone: SafeZone,
        heading: f32,
        tint: &UiTint,
    ) {
        let (dx, dy) = self.shift(layout, safe_zone);
        for r in &self.rects {
            let (x, y) = layout.stage_point(r.x + dx, r.y + dy);
            let rect = PxRect {
                x,
                y,
                w: layout.s(r.w),
                h: layout.s(r.h),
            };
            qb.rect(rect, [r.colour[0], r.colour[1], r.colour[2], r.alpha]);
        }
        let holder = self.holder(layout, safe_zone);
        self.letters
            .emit(qb, items, layout, holder, self.strip, heading, tint);
    }

    /// Replaces `verts` with the panel in `look`, beneath everything else of the compass.
    pub fn emit_panel(
        &self,
        verts: &mut Vec<HudVertex>,
        layout: &Layout,
        safe_zone: SafeZone,
        look: PanelLook,
        tint: &UiTint,
        target: (u32, u32),
    ) {
        let (dx, dy) = self.shift(layout, safe_zone);
        let [left, top, right, bottom] = self.panel;
        let (x, y) = layout.stage_point(left + dx, top + dy);
        let frame = PxRect {
            x,
            y,
            w: layout.s(right - left),
            h: layout.s(bottom - top),
        };
        compass_panel::emit(verts, frame, bottom - top, look, tint, target);
    }

    /// The stage y of the bottom of the bar, moved with the group: the foot of the player-set
    /// marker.
    fn foot(&self, layout: &Layout, safe_zone: SafeZone) -> f32 {
        self.bar_bottom + self.shift(layout, safe_zone).1
    }

    /// Replaces `out` with the marker icons of `feed`: the location icons with their art bottom
    /// `marker_y` stage pixels below the baseline, brightened and enlarged by their distance below
    /// the fade start of `config` by its location law, and the player-set marker
    /// standing on the bottom of the bar, scaled by its distance by the player-set law.
    pub fn place_icons(
        &self,
        art: &HudArt,
        feed: &CompassFeed,
        layout: &Layout,
        safe_zone: SafeZone,
        marker_y: f32,
        config: CompassMarkerConfig,
        out: &mut Vec<IconPlace>,
    ) {
        let holder = self.holder(layout, safe_zone);
        let foot = self.foot(layout, safe_zone);
        place_icons(art, feed, holder, self.strip, marker_y, foot, config, out);
    }

    /// Appends the distance number of the player-set marker of `feed`, if it has one, to `items`,
    /// cut at the same edge as the icons ([`Self::icon_clip`]).
    pub fn emit_distances(
        &self,
        items: &mut Vec<TextItem>,
        layout: &Layout,
        safe_zone: SafeZone,
        feed: &CompassFeed,
        fade_start: f32,
        tint: &UiTint,
        target: (u32, u32),
    ) {
        let holder = self.holder(layout, safe_zone);
        self.distance.emit(
            items,
            layout,
            feed,
            holder.0,
            self.foot(layout, safe_zone),
            self.strip,
            fade_start,
            self.icon_clip(layout, safe_zone, target),
            tint,
        );
    }

    /// The framebuffer rectangle the marker icons and the distance number are cut to: the strip's
    /// clip edge on either side of the marker holder, over the whole height of the `target`
    /// framebuffer.
    pub fn icon_clip(&self, layout: &Layout, safe_zone: SafeZone, target: (u32, u32)) -> PxRect {
        let holder = self.holder(layout, safe_zone);
        let edge = self.strip.edge();
        let (left, _) = layout.stage_point(holder.0 - edge, holder.1);
        let (right, _) = layout.stage_point(holder.0 + edge, holder.1);
        PxRect {
            x: left,
            y: 0.0,
            w: right - left,
            h: target.1 as f32,
        }
    }
}

/// The rectangles a static piece shows, at its place on the stage.
fn piece_rects(
    layout: &UiLayout,
    movie: &Movie,
    piece: &Piece,
) -> Result<Vec<ClipRect>, UiLayoutError> {
    let path = piece.timeline.path;
    let frame_count = layout.get(&piece.timeline)?.frame_count;
    if frame_count != 1 {
        return Err(UiLayoutError::unresolved(
            MOVIE,
            path,
            format!("the clip has {frame_count} frames, but the compass draws it as a still"),
        ));
    }
    let (x, y) = plain_origin(layout, &piece.placement)?;
    let mut frames =
        flatten_clip(movie, path, frame_count).map_err(|error| error.into_layout(MOVIE, path))?;
    let mut rects = frames.swap_remove(0);
    for rect in &mut rects {
        rect.x += x;
        rect.y += y;
    }
    Ok(rects)
}

#[cfg(test)]
impl CompassSpec {
    /// A one-rect bar authored at the bottom centre of a 640 x 360 stage with a 200 x 22 panel
    /// above it, the marker holder at the bar's bottom centre, 2 stage pixels per degree and the letters of the synthetic
    /// symbol, for the scene tests.
    pub(super) fn synthetic() -> Self {
        Self {
            group_origin: (320.0, 340.0),
            rects: vec![ClipRect {
                x: 220.0,
                y: 330.0,
                w: 200.0,
                h: 2.0,
                colour: [1.0; 3],
                alpha: 1.0,
            }],
            bar_bottom: 332.0,
            panel: [220.0, 310.0, 420.0, 332.0],
            holder_origin: (320.0, 332.0),
            strip: Strip::with_geometry(2.0, 100.0),
            letters: super::compass_letters::tests::synthetic(),
            distance: super::compass_distance::tests::synthetic(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::rendering::hud::compass_distance::tests::symbol_parts as distance_symbol_parts;
    use crate::rendering::hud::compass_letters::tests::{symbol_parts, translate};
    use crate::rendering::hud::compass_marker_laws::CompassMarkerLaws;
    use crate::rendering::hud::compass_range::MarkerDistances;
    use crate::rendering::hud::compass_strip::HALF_ANGLE_DEG;
    use crate::rendering::hud::quad::{HudVertex, recorded_rects};
    use crate::sim::{CompassMarker, CompassMarkerKind};
    use crate::ui_layout::test_support::{assert_close, font_config_json, instance, movie_json};

    const SAFE: SafeZone = SafeZone { x: 50.0, y: 36.0 };
    const FADE_START: f32 = 10_000.0;

    fn config() -> CompassMarkerConfig {
        CompassMarkerConfig {
            distances: MarkerDistances {
                fade_start: FADE_START,
                location_range: 2.0 * FADE_START,
            },
            laws: CompassMarkerLaws::without_records(),
        }
    }

    /// A U-shaped bar of baseline 300 x 2 with 2 x 8 end ticks, 24 above a group at the bottom
    /// centre of the 1280 x 720 stage, and a 300 x 22 background above the baseline that is hidden
    /// and filled with a bitmap as the game authors it.
    fn parts() -> Value {
        let bar_outline = json!({
            "fillLeft": 1, "fillRight": 0, "line": 0, "start": [150, -8],
            "edges": [[150, -2], [-150, -2], [-150, -8], [-152, -8], [-152, 0], [152, 0], [152, -8], [150, -8]],
        });
        let background_outline = json!({
            "fillLeft": 0, "fillRight": 1, "line": 0, "start": [-150, -22],
            "edges": [[150, -22], [150, 0], [-150, 0], [-150, -22]],
        });
        let sprite = json!({"kind": "sprite", "frameCount": 1, "labels": {}});
        let placed = |char: u32, kind: &str, x: f64, y: f64| {
            let mut value = instance(char, kind, 0.0, 0.0);
            value["world"]["matrix"] = json!([1, 0, 0, 1, x, y]);
            value
        };
        let mut hidden = placed(4, "sprite", 640.0, 660.0);
        hidden["local"]["visible"] = json!(false);
        let (letter_characters, letter_instances) = symbol_parts();
        let (distance_characters, distance_instances) = distance_symbol_parts();
        let mut parts = json!({
            "characters": {
                "1": sprite, "2": sprite, "3": sprite, "4": sprite,
                "5": {"kind": "shape", "bounds": [-152, -8, 152, 0],
                      "fills": [{"type": "solid", "color": [255, 255, 255, 255]}],
                      "lines": [], "paths": [bar_outline]},
                "6": {"kind": "shape", "bounds": [-150, -22, 150, 0],
                      "fills": [{"type": "bitmap", "bitmap": 9}],
                      "lines": [], "paths": [background_outline]},
            },
            "instances": {
                "BottomCenterGroup_mc": placed(1, "sprite", 640.0, 684.0),
                "BottomCenterGroup_mc/CompassWidget_mc": placed(2, "sprite", 640.0, 660.0),
                "BottomCenterGroup_mc/CompassWidget_mc/CompassBGHolder_mc": placed(3, "sprite", 640.0, 660.0),
                "BottomCenterGroup_mc/CompassWidget_mc/CompassBGHolder_mc/@1": hidden,
                "BottomCenterGroup_mc/CompassWidget_mc/CompassBGHolder_mc/@1/@1": placed(6, "shape", 640.0, 660.0),
                "BottomCenterGroup_mc/CompassWidget_mc/CompassBar_mc": placed(3, "sprite", 640.0, 660.0),
                "BottomCenterGroup_mc/CompassWidget_mc/CompassBar_mc/@1": placed(5, "shape", 640.0, 660.0),
                "BottomCenterGroup_mc/CompassWidget_mc/OtherMarkerHolder_mc": placed(3, "sprite", 640.0, 660.0),
            },
        });
        for (characters, instances) in [
            (letter_characters, letter_instances),
            (distance_characters, distance_instances),
        ] {
            for (key, value) in characters.as_object().unwrap() {
                parts["characters"][key] = value.clone();
            }
            for (key, value) in instances.as_object().unwrap() {
                parts["instances"][key] = value.clone();
            }
        }
        parts
    }

    fn layout(parts: &Value) -> UiLayout {
        UiLayout::from_documents(
            &translate(),
            &font_config_json(),
            &[(MOVIE, &movie_json(MOVIE, parts))],
        )
        .unwrap()
    }

    fn resolve(parts: &Value) -> Result<CompassSpec, UiLayoutError> {
        CompassSpec::resolve(&layout(parts))
    }

    const TINT: UiTint = UiTint {
        color: [1.0; 3],
        opacity: 1.0,
    };
    /// The framebuffer rectangles the compass draws facing `heading`, as
    /// `[left, top, right, bottom]`, and the letters' text items.
    fn drawn_at(
        spec: &CompassSpec,
        fb: (u32, u32),
        heading: f32,
    ) -> (Vec<[f32; 4]>, Vec<TextItem>) {
        let mut verts: Vec<HudVertex> = Vec::new();
        let mut items = Vec::new();
        let mut qb = QuadBuilder::new(&mut verts, fb.0 as f32, fb.1 as f32, 0.0, [0.0; 4]);
        spec.emit(
            &mut qb,
            &mut items,
            &Layout::hud_stage(fb),
            SAFE,
            heading,
            &TINT,
        );
        qb.finish();
        let rects = recorded_rects(&verts, (fb.0 as f32, fb.1 as f32))
            .into_iter()
            .map(|(r, _)| [r.x, r.y, r.x + r.w, r.y + r.h])
            .collect();
        (rects, items)
    }

    /// The bar's framebuffer rectangles: the ones drawn before the letters' ticks.
    fn drawn(spec: &CompassSpec, fb: (u32, u32)) -> Vec<[f32; 4]> {
        let (mut rects, _) = drawn_at(spec, fb, 0.0);
        rects.truncate(spec.rects.len());
        rects
    }

    fn assert_rects(actual: &[[f32; 4]], expected: &[[f32; 4]]) {
        assert_eq!(actual.len(), expected.len(), "{actual:?}");
        for (a, e) in actual.iter().zip(expected) {
            for (a, e) in a.iter().zip(e) {
                assert_close(*a, *e);
            }
        }
    }

    #[test]
    fn the_bar_is_its_baseline_and_two_end_ticks() {
        let spec = resolve(&parts()).unwrap();
        assert_rects(
            &drawn(&spec, (1280, 720)),
            &[
                [488.0, 652.0, 490.0, 658.0],
                [790.0, 652.0, 792.0, 658.0],
                [488.0, 658.0, 792.0, 660.0],
            ],
        );
    }

    #[test]
    fn on_a_16_by_9_screen_the_bar_scales_with_the_stage() {
        let spec = resolve(&parts()).unwrap();
        let baseline = drawn(&spec, (1920, 1080))[2];
        assert_rects(&[baseline], &[[732.0, 987.0, 1188.0, 990.0]]);
    }

    #[test]
    fn on_a_4_by_3_screen_the_bar_stays_centred_and_keeps_its_height_above_the_bottom() {
        let spec = resolve(&parts()).unwrap();
        let baseline = drawn(&spec, (1440, 1080))[2];
        let scale = 1440.0 / 1280.0;
        let bottom_gap = (36.0 + 24.0) * scale;
        assert_rects(
            &[baseline],
            &[[
                720.0 - 152.0 * scale,
                1080.0 - bottom_gap - 2.0 * scale,
                720.0 + 152.0 * scale,
                1080.0 - bottom_gap,
            ]],
        );
    }

    #[test]
    fn the_strip_scale_is_the_end_tick_centre_from_the_marker_holder_over_the_half_angle() {
        let spec = resolve(&parts()).unwrap();
        assert_close(spec.strip.px_per_degree(), 151.0 / HALF_ANGLE_DEG);
    }

    #[test]
    fn a_letter_hangs_from_the_marker_holder_and_moves_with_the_group() {
        let spec = resolve(&parts()).unwrap();
        for fb in [(1920_u32, 1080_u32), (1440, 1080)] {
            let (rects, items) = drawn_at(&spec, fb, 10.0);
            let baseline = rects[2];
            let tick = rects[3];
            let scale = fb.0 as f32 / 1280.0;
            let holder_x = fb.0 as f32 / 2.0;
            let expected_centre = holder_x - 10.0 * 151.0 / HALF_ANGLE_DEG * scale;
            assert_close(f32::midpoint(tick[0], tick[2]), expected_centre);
            assert_close(tick[1], baseline[3] + 0.1 * scale);
            assert_eq!(items.len(), 1);
            let field = items[0].geometry;
            let field_centre = items[0]
                .map
                .point(f32::midpoint(field.left, field.right), 0.0)
                .0;
            assert_close(field_centre, expected_centre);
        }
    }

    /// The icons of a feed with the player-set marker `distance_units` away and a location icon at
    /// the same distance, placed at the marker's foot.
    fn player_set_feed(distance_units: f32) -> CompassFeed {
        CompassFeed {
            heading_deg: 0.0,
            markers: vec![CompassMarker {
                bearing_deg: 0.0,
                distance_units,
                kind: CompassMarkerKind::PlayerSet,
            }],
        }
    }

    fn the_art() -> HudArt {
        let dir = tempfile::tempdir().unwrap();
        let library = crate::rendering::hud::art::test_support::library(dir.path(), vec![], &[]);
        HudArt::load(
            &library,
            [],
            crate::rendering::hud::art::test_support::MARKER_HEIGHT,
        )
        .unwrap()
    }

    #[test]
    fn the_player_set_marker_stands_on_the_bottom_of_the_bar_on_every_screen() {
        let spec = resolve(&parts()).unwrap();
        let art = the_art();
        for fb in [(1280_u32, 720_u32), (1920, 1080), (1440, 1080)] {
            let layout = Layout::hud_stage(fb);
            let bar_bottom = drawn(&spec, fb)
                .iter()
                .map(|r| r[3])
                .fold(f32::MIN, f32::max);
            let mut icons = Vec::new();
            spec.place_icons(
                &art,
                &player_set_feed(0.0),
                &layout,
                SAFE,
                0.0,
                config(),
                &mut icons,
            );
            assert_eq!(icons.len(), 1);
            assert_close(layout.stage_point(0.0, icons[0].at.1).1, bar_bottom);
        }
    }

    #[test]
    fn the_distance_number_is_cut_at_the_icon_clip() {
        let spec = resolve(&parts()).unwrap();
        let fb = (1920_u32, 1080_u32);
        let layout = Layout::hud_stage(fb);
        let mut items = Vec::new();
        spec.emit_distances(
            &mut items,
            &layout,
            SAFE,
            &player_set_feed(2950.0),
            FADE_START,
            &TINT,
            fb,
        );
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, "29");
        assert_eq!(items[0].clip, Some(spec.icon_clip(&layout, SAFE, fb)));
    }

    #[test]
    fn a_movie_without_the_letter_symbol_is_refused() {
        let mut missing = parts();
        missing["instances"]
            .as_object_mut()
            .unwrap()
            .remove("[DirectionMarkerWidget]/Direction_tf");
        let error = resolve(&missing).unwrap_err();
        assert!(error.to_string().contains("Direction_tf"), "{error}");
    }

    /// The panel's framebuffer rectangle as `[left, top, right, bottom]`.
    fn panel_at(spec: &CompassSpec, fb: (u32, u32)) -> [f32; 4] {
        let mut verts = Vec::new();
        let tint = crate::rendering::hud::compass_panel::tests::hud_tint(1.0);
        spec.emit_panel(
            &mut verts,
            &Layout::hud_stage(fb),
            SAFE,
            crate::rendering::hud::compass_panel::MEASURED,
            &tint,
            fb,
        );
        let rects = recorded_rects(&verts, (fb.0 as f32, fb.1 as f32));
        assert_eq!(rects.len(), 1);
        let (r, _) = rects[0];
        [r.x, r.y, r.x + r.w, r.y + r.h]
    }

    #[test]
    fn the_panel_covers_the_hidden_background_clip_and_moves_with_the_bar() {
        let spec = resolve(&parts()).unwrap();
        assert_rects(
            &[panel_at(&spec, (1280, 720))],
            &[[490.0, 638.0, 790.0, 660.0]],
        );
        assert_rects(
            &[panel_at(&spec, (1920, 1080))],
            &[[735.0, 957.0, 1185.0, 990.0]],
        );
        let scale = 1440.0 / 1280.0;
        let bottom = 1080.0 - (36.0 + 24.0) * scale;
        assert_rects(
            &[panel_at(&spec, (1440, 1080))],
            &[[
                720.0 - 150.0 * scale,
                bottom - 22.0 * scale,
                720.0 + 150.0 * scale,
                bottom,
            ]],
        );
    }

    #[test]
    fn a_shown_background_still_draws_only_the_native_panel() {
        let mut shown = parts();
        shown["instances"]["BottomCenterGroup_mc/CompassWidget_mc/CompassBGHolder_mc/@1"]["local"]
            ["visible"] = json!(true);
        let spec = resolve(&shown).unwrap();
        assert_eq!(drawn(&spec, (1280, 720)).len(), 3);
        assert_rects(
            &[panel_at(&spec, (1280, 720))],
            &[[490.0, 638.0, 790.0, 660.0]],
        );
    }

    #[test]
    fn a_movie_without_the_background_clip_is_refused_naming_it() {
        let mut missing = parts();
        let instances = missing["instances"].as_object_mut().unwrap();
        instances.retain(|path, _| !path.contains("CompassBGHolder_mc"));
        let error = resolve(&missing).unwrap_err();
        assert!(error.to_string().contains("CompassBGHolder_mc"), "{error}");
    }

    #[test]
    fn a_bar_that_shows_nothing_is_refused() {
        let mut empty = parts();
        empty["instances"]["BottomCenterGroup_mc/CompassWidget_mc/CompassBar_mc/@1"]["local"]["color"]
            ["mult"] = json!([1, 1, 1, 0]);
        let error = resolve(&empty).unwrap_err();
        assert!(error.to_string().contains("shows nothing"), "{error}");
    }

    #[test]
    fn an_animated_bar_is_refused() {
        let mut animated = parts();
        animated["characters"]["3"]["frameCount"] = json!(2);
        let error = resolve(&animated).unwrap_err();
        assert!(error.to_string().contains("2 frames"), "{error}");
    }

    #[test]
    fn a_scaled_bar_is_refused() {
        let mut scaled = parts();
        scaled["instances"]["BottomCenterGroup_mc/CompassWidget_mc/CompassBar_mc"]["world"]["matrix"] =
            json!([2, 0, 0, 1, 640, 660]);
        let error = resolve(&scaled).unwrap_err();
        assert!(error.to_string().contains("CompassBar_mc"), "{error}");
    }

    #[test]
    fn the_keys_of_a_movie_without_the_compass_are_all_listed() {
        let mut missing = parts();
        missing["instances"] = json!({});
        let layout = layout(&missing);
        let error = layout.validate(&[&KEYS]).unwrap_err().to_string();
        for path in [
            "BottomCenterGroup_mc",
            "CompassBGHolder_mc",
            "CompassBar_mc",
            "OtherMarkerHolder_mc",
        ] {
            assert!(error.contains(path), "{path}: {error}");
        }
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_installed_bar_is_centred_on_the_screen_above_the_safe_zone() {
        let layout = crate::rendering::hud::real_install::installed_layout();
        let spec = CompassSpec::resolve(&layout).unwrap();
        for fb in [(1920_u32, 1080_u32), (1440, 1080), (2560, 1080)] {
            let rects = drawn(&spec, fb);
            println!("fb {fb:?} rects [left, top, right, bottom] {rects:?}");
            let left = rects.iter().map(|r| r[0]).fold(f32::MAX, f32::min);
            let right = rects.iter().map(|r| r[2]).fold(f32::MIN, f32::max);
            let bottom = rects.iter().map(|r| r[3]).fold(f32::MIN, f32::max);
            assert_close(f32::midpoint(left, right), fb.0 as f32 / 2.0);
            assert!(bottom < fb.1 as f32, "{fb:?}");
        }
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_installed_panel_is_centred_and_ends_at_the_bottom_of_the_bar() {
        let layout = crate::rendering::hud::real_install::installed_layout();
        let spec = CompassSpec::resolve(&layout).unwrap();
        println!("panel stage rect {:?}", spec.panel);
        for fb in [(1920_u32, 1080_u32), (1440, 1080)] {
            let panel = panel_at(&spec, fb);
            let bar = drawn(&spec, fb);
            println!("fb {fb:?} panel {panel:?}");
            let bar_bottom = bar.iter().map(|r| r[3]).fold(f32::MIN, f32::max);
            assert_close(f32::midpoint(panel[0], panel[2]), fb.0 as f32 / 2.0);
            assert_close(panel[3], bar_bottom);
        }
    }

    /// The stage y the player-set marker's clip bottom stands at in the original, in the vanilla
    /// capture job `20261214-1228-hud_compass_d_marker` at 1920x1080 (mean 660.15 over ten
    /// distances, +-0.3 from whole-pixel tops).
    const MEASURED_FOOT_Y: f32 = 660.15;
    const MEASURED_FOOT_TOLERANCE: f32 = 0.3;

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_installed_bar_bottom_is_the_measured_foot_line_of_the_player_set_marker() {
        let layout = crate::rendering::hud::real_install::installed_layout();
        let spec = CompassSpec::resolve(&layout).unwrap();
        let foot = spec.foot(&Layout::hud_stage((1920, 1080)), SAFE);
        println!("bar bottom (foot) stage y {foot}");
        assert!(
            (foot - MEASURED_FOOT_Y).abs() <= MEASURED_FOOT_TOLERANCE,
            "{foot}"
        );
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_installed_bar_covers_the_extent_its_shape_declares() {
        use crate::rendering::hud::shape::stage_rect;
        let layout = crate::rendering::hud::real_install::installed_layout();
        let movie = layout.movie(MOVIE).unwrap();
        let drawn = piece_rects(&layout, &movie, &BAR).unwrap();
        let declared: Vec<_> = movie
            .paths_under(BAR.timeline.path)
            .into_iter()
            .filter_map(|path| {
                let shape = movie.shape(&path).ok()?;
                Some(stage_rect(MOVIE, &path, &shape).unwrap())
            })
            .collect();
        assert_ne!(declared.len(), 0);
        let extent = |rects: &mut dyn Iterator<Item = [f32; 4]>| {
            rects.fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |e, r| {
                [
                    e[0].min(r[0]),
                    e[1].min(r[1]),
                    e[2].max(r[2]),
                    e[3].max(r[3]),
                ]
            })
        };
        let drawn = extent(&mut drawn.iter().map(|r| [r.x, r.y, r.x + r.w, r.y + r.h]));
        let declared = extent(&mut declared.iter().map(|r| [r.x, r.y, r.right(), r.bottom()]));
        println!("drawn {drawn:?} declared {declared:?}");
        for (drawn, declared) in drawn.into_iter().zip(declared) {
            assert_close(drawn, declared);
        }
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents and art manifest"]
    fn the_installed_letters_strip_and_marker_art_resolve() {
        use crate::assets::pipboy_art::{ArtLibrary, hud_marker_clip_id};
        use crate::rendering::hud::CompassMarkerSettings;
        use crate::rendering::hud::art::{Discovery, HudArt};
        use crate::rendering::hud::compass_letters;
        let layout = crate::rendering::hud::real_install::installed_layout();
        layout.validate(&[&KEYS, &compass_letters::KEYS]).unwrap();
        let spec = CompassSpec::resolve(&layout).unwrap();
        let k = spec.strip.px_per_degree();
        println!(
            "holder {:?} k {k} stage px/deg, end tick centre {}",
            spec.holder_origin,
            k * HALF_ANGLE_DEG
        );
        let (_, letters) = drawn_at(&spec, (1920, 1080), 0.0);
        let texts: Vec<_> = letters.iter().map(|item| item.text.as_str()).collect();
        assert_eq!(texts, ["N"]);
        let (_, letters) = drawn_at(&spec, (1920, 1080), 225.0);
        let texts: Vec<_> = letters.iter().map(|item| item.text.as_str()).collect();
        assert_eq!(texts.len(), 2, "{texts:?}");

        let install = std::env::var(crate::assets::INSTALL_DIR_VAR).expect("OPENFO4_INSTALL_DIR");
        let root = format!("{install}/{}", crate::assets::layout::ASSETS_DIR);
        let library = ArtLibrary::load(std::path::Path::new(&root)).unwrap();
        let settings = CompassMarkerSettings::original();
        // The two marker types measured in the original: Sanctuary and Vault 111.
        let types = [12_u16, 15];
        let art = HudArt::load(&library, types, settings.height()).unwrap();
        let fb = (1920_u32, 1080_u32);
        let stage = Layout::hud_stage(fb);
        let holder = spec.holder(&stage, SAFE);
        for marker_type in types {
            let authored = library
                .clip(&hud_marker_clip_id(marker_type))
                .unwrap()
                .bounds;
            for discovery in [Discovery::Discovered, Discovery::Undiscovered] {
                let frame = art.marker(marker_type, discovery).unwrap();
                let feed = CompassFeed {
                    heading_deg: 0.0,
                    markers: vec![CompassMarker {
                        bearing_deg: 16.0,
                        distance_units: 10_000.0,
                        kind: CompassMarkerKind::Location {
                            marker_type,
                            discovered: discovery == Discovery::Discovered,
                        },
                    }],
                };
                let mut icons = Vec::new();
                spec.place_icons(
                    &art,
                    &feed,
                    &stage,
                    SAFE,
                    settings.y(),
                    config(),
                    &mut icons,
                );
                assert_eq!(icons.len(), 1);
                assert_eq!(icons[0].frame, frame);
                let drawn = art.bounds(frame);
                let scale = (drawn[3] - drawn[1]) / (authored[3] - authored[1]);
                let art_bottom = icons[0].at.1 + art.art_bottom(frame);
                let bounds_bottom = icons[0].at.1 + drawn[3];
                println!(
                    "type {marker_type} {discovery:?}: authored bounds {authored:?}, scale {scale}, \
                     centre x {} (screen {}), art bottom stage {art_bottom}, bounds bottom stage \
                     {bounds_bottom}",
                    icons[0].at.0,
                    stage.stage_point(icons[0].at.0, 0.0).0
                );
                assert_close(art_bottom, holder.1 + settings.y());
            }
        }
    }
}
