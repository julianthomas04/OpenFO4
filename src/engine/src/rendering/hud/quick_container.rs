//! The quick-loot widget of the HUD movie: the name of the container aimed at, the bracket pair
//! around its list and one row per stack, the selected row on its selection bar. The movie places
//! all of it relative to the centre of the stage, where the crosshair is. Scrolling, the hint
//! row, the row icons, the empty state and the fade are not drawn yet.

use std::sync::Arc;

use super::field_text::{ScreenMap, TextItem};
use super::layout::Layout;
use super::meters;
use super::quad::{PxRect, QuadBuilder};
use super::shape::{StageBox, outline_boxes};
use super::text_face::TextFace;
use crate::rendering::ui_colour::UiTint;
use crate::sim::inventory::InventoryItem;
use crate::sim::quick_loot::QuickLootSnapshot;
use crate::ui_layout::set_text::SetTextRules;
use crate::ui_layout::{
    LiteralKey, PlacementKey, ShapeKey, TextKey, UiLayout, UiLayoutError, key_check_fields,
};

const MOVIE: &str = meters::MOVIE;

macro_rules! widget_path {
    ($rest:expr) => {
        concat!("CenterGroup_mc/QuickContainerWidget_mc/", $rest)
    };
}

macro_rules! row_keys {
    ($index:literal) => {
        RowKeys {
            indicator: ShapeKey::new(
                MOVIE,
                widget_path!(concat!(
                    "ListItems_mc/ItemText",
                    $index,
                    "/SelectionIndicator_mc/@1"
                )),
            ),
            name: TextKey::new(
                MOVIE,
                widget_path!(concat!("ListItems_mc/ItemText", $index, "/ItemName_tf")),
            ),
        }
    };
}

/// One row clip of the list.
pub struct RowKeys {
    indicator: ShapeKey,
    name: TextKey,
}

key_check_fields!(RowKeys { indicator, name });

pub struct QuickContainerKeys {
    centre: PlacementKey,
    header: TextKey,
    header_upper_case: LiteralKey,
    upper_bracket: ShapeKey,
    lower_bracket: ShapeKey,
    /// The row clips the movie lays out, top to bottom.
    rows: [RowKeys; 5],
    /// The text colour of a selected row, then of any other (the order of the movie's choice).
    row_text_colours: LiteralKey,
    /// The selection bar's opacity on a selected row, then on any other.
    indicator_alphas: LiteralKey,
    count_shown_above: LiteralKey,
    count_prefix: LiteralKey,
    count_suffix: LiteralKey,
    /// The row text's `SetText` arguments, once for a row with and once without its count.
    row_upper_case: LiteralKey,
    row_truncates: LiteralKey,
    row_auto_size: LiteralKey,
}

pub static KEYS: QuickContainerKeys = QuickContainerKeys {
    centre: PlacementKey::new(MOVIE, "CenterGroup_mc"),
    header: TextKey::new(
        MOVIE,
        widget_path!("ListHeaderAndBracket_mc/ContainerName_mc/textField_tf"),
    ),
    header_upper_case: LiteralKey::flags(
        MOVIE,
        "QuickContainerWidget.set:containerName#GlobalFunc.SetText(3)",
        1,
    ),
    upper_bracket: ShapeKey::new(
        MOVIE,
        widget_path!("ListHeaderAndBracket_mc/BracketPairHolder_mc/UpperBracket_mc/@1"),
    ),
    lower_bracket: ShapeKey::new(
        MOVIE,
        widget_path!("ListHeaderAndBracket_mc/BracketPairHolder_mc/LowerBracket_mc/@1"),
    ),
    rows: [
        row_keys!("0"),
        row_keys!("1"),
        row_keys!("2"),
        row_keys!("3"),
        row_keys!("4"),
    ],
    row_text_colours: LiteralKey::new(
        MOVIE,
        "QuickContainerItem.redrawUIComponent#ItemName_tf.textColor=",
        2,
    ),
    indicator_alphas: LiteralKey::new(
        MOVIE,
        "QuickContainerItem.redrawUIComponent#SelectionIndicator_mc.alpha=",
        2,
    ),
    count_shown_above: LiteralKey::new(
        MOVIE,
        "QuickContainerItem.redrawUIComponent#data.count>",
        1,
    ),
    count_prefix: LiteralKey::texts(MOVIE, "QuickContainerItem.redrawUIComponent#data.text+", 1),
    count_suffix: LiteralKey::texts(
        MOVIE,
        "QuickContainerItem.redrawUIComponent#((data.text+\" (\")+data.count)+",
        1,
    ),
    row_upper_case: LiteralKey::flags(
        MOVIE,
        "QuickContainerItem.redrawUIComponent#GlobalFunc.SetText(3)",
        2,
    ),
    row_truncates: LiteralKey::flags(
        MOVIE,
        "QuickContainerItem.redrawUIComponent#GlobalFunc.SetText(4)",
        2,
    ),
    row_auto_size: LiteralKey::texts(
        MOVIE,
        "QuickContainerItem.<init>#TextFieldEx.setTextAutoSize(1)",
        1,
    ),
};

key_check_fields!(QuickContainerKeys {
    centre,
    header,
    header_upper_case,
    upper_bracket,
    lower_bracket,
    rows,
    row_text_colours,
    indicator_alphas,
    count_shown_above,
    count_prefix,
    count_suffix,
    row_upper_case,
    row_truncates,
    row_auto_size,
});

/// The value of a row literal that picks between a selected and an unselected row: the movie
/// lists the selected row's value first.
const SELECTED: usize = 0;
const UNSELECTED: usize = 1;

/// How a row looks selected or not.
#[derive(Debug, Clone, Copy, PartialEq)]
struct RowLook {
    text: [u8; 3],
    indicator_alpha: f32,
}

#[derive(Debug, Clone, PartialEq)]
struct RowSpec {
    indicator: Vec<StageBox>,
    name: TextFace,
}

/// The quick-loot widget's values from the layout, resolved once. Positions are stage pixels of
/// the HUD movie.
#[derive(Debug, Clone, PartialEq)]
pub struct QuickContainerSpec {
    /// The stage point the crosshair sits at.
    centre: (f32, f32),
    header: TextFace,
    header_upper_case: bool,
    brackets: Vec<StageBox>,
    rows: Vec<RowSpec>,
    selected: RowLook,
    unselected: RowLook,
    count_shown_above: u32,
    count_prefix: String,
    count_suffix: String,
    row_upper_case: bool,
    row_truncates: bool,
    row_shrinks: bool,
    set_text: SetTextRules,
}

impl QuickContainerSpec {
    pub fn resolve(layout: &UiLayout) -> Result<Self, UiLayoutError> {
        let centre = layout.get(&KEYS.centre)?.world.matrix;
        let shape_boxes = |key: &ShapeKey| outline_boxes(MOVIE, key.path, &layout.get(key)?);
        let mut brackets = shape_boxes(&KEYS.upper_bracket)?;
        brackets.extend(shape_boxes(&KEYS.lower_bracket)?);
        let rows = KEYS
            .rows
            .iter()
            .map(|row| {
                Ok(RowSpec {
                    indicator: shape_boxes(&row.indicator)?,
                    name: TextFace::resolve(layout, &row.name, None)?,
                })
            })
            .collect::<Result<Vec<_>, UiLayoutError>>()?;
        let look = |index| {
            Ok::<_, UiLayoutError>(RowLook {
                text: rgb_of(layout, &KEYS.row_text_colours, index)?,
                indicator_alpha: layout.lit_number(&KEYS.indicator_alphas, index)? as f32,
            })
        };
        Ok(Self {
            centre: (centre.tx, centre.ty),
            header: TextFace::resolve(layout, &KEYS.header, None)?,
            header_upper_case: layout.lit_flag(&KEYS.header_upper_case, 0)?,
            brackets,
            rows,
            selected: look(SELECTED)?,
            unselected: look(UNSELECTED)?,
            count_shown_above: layout.lit_whole(&KEYS.count_shown_above, 0)?,
            count_prefix: layout.lit_string(&KEYS.count_prefix, 0)?,
            count_suffix: layout.lit_string(&KEYS.count_suffix, 0)?,
            row_upper_case: same_for_both_rows(layout, &KEYS.row_upper_case)?,
            row_truncates: same_for_both_rows(layout, &KEYS.row_truncates)?,
            row_shrinks: shrinks(layout)?,
            set_text: meters::SET_TEXT.resolve(layout)?,
        })
    }

    /// The families of the faces the widget draws in.
    pub fn families(&self) -> impl Iterator<Item = &str> {
        std::iter::once(&self.header)
            .chain(self.rows.iter().map(|row| &row.name))
            .map(|face| face.family.as_str())
    }

    fn look(&self, selected: bool) -> RowLook {
        if selected {
            self.selected
        } else {
            self.unselected
        }
    }

    /// The text of a row: the name, followed by the count when it is above the movie's threshold.
    fn row_label(&self, name: &str, count: u32) -> String {
        if count > self.count_shown_above {
            format!("{name}{}{count}{}", self.count_prefix, self.count_suffix)
        } else {
            name.to_owned()
        }
    }

    /// The rows shown: the first stacks, one per row clip.
    fn shown_rows<'v>(
        &'v self,
        stacks: &'v [InventoryItem],
    ) -> impl Iterator<Item = (usize, &'v RowSpec, &'v InventoryItem)> {
        self.rows
            .iter()
            .zip(stacks)
            .enumerate()
            .map(|(index, (spec, stack))| (index, spec, stack))
    }

    fn items(
        &self,
        view: &QuickLootSnapshot<'_>,
        ui: &UiLayout,
        layout: &Layout,
        tint: &UiTint,
    ) -> Vec<TextItem> {
        let map = ScreenMap::centred_on(layout, self.centre);
        // The header's call passes no truncate argument.
        let header_text = self
            .set_text
            .apply(ui, view.name, self.header_upper_case, false);
        let header = self
            .header
            .item(self.header.geometry, header_text, map, tint);
        let rows = self.shown_rows(view.stacks).map(|(index, spec, stack)| {
            let face = TextFace {
                colour: self.look(index == view.selected).text,
                ..spec.name.clone()
            };
            let text = self.set_text.apply(
                ui,
                &self.row_label(&stack.name, stack.count),
                self.row_upper_case,
                self.row_truncates,
            );
            TextItem {
                shrink: self.row_shrinks,
                ..face.item(face.geometry, text, map, tint)
            }
        });
        std::iter::once(header).chain(rows).collect()
    }

    /// The brackets and, of the first `rows` row clips, the selection bar of row `selected`.
    fn emit(&self, rows: usize, selected: usize, qb: &mut QuadBuilder, layout: &Layout) {
        let map = ScreenMap::centred_on(layout, self.centre);
        let mut draw = |stage_box: &StageBox, alpha: f32| {
            let [r, g, b, a] = stage_box.colour;
            let (x, y) = map.point(stage_box.rect.x, stage_box.rect.y);
            qb.rect(
                PxRect {
                    x,
                    y,
                    w: stage_box.rect.w * map.scale,
                    h: stage_box.rect.h * map.scale,
                },
                [r, g, b, a * alpha],
            );
        };
        for bracket in &self.brackets {
            draw(bracket, 1.0);
        }
        for (index, spec) in self.rows.iter().take(rows).enumerate() {
            let alpha = self.look(index == selected).indicator_alpha;
            if alpha > 0.0 {
                for part in &spec.indicator {
                    draw(part, alpha);
                }
            }
        }
    }
}

/// A `textColor` literal as RGB bytes.
fn rgb_of(layout: &UiLayout, key: &LiteralKey, index: usize) -> Result<[u8; 3], UiLayoutError> {
    let value = layout.lit_whole(key, index)?;
    if value > 0x00FF_FFFF {
        return Err(UiLayoutError::unresolved(
            key.movie,
            key.path,
            format!("the colour {value:#x} is not an RGB value"),
        ));
    }
    let [_, r, g, b] = value.to_be_bytes();
    Ok([r, g, b])
}

/// A row `SetText` argument, which the movie passes alike for a row with and without its count.
fn same_for_both_rows(layout: &UiLayout, key: &LiteralKey) -> Result<bool, UiLayoutError> {
    let (with_count, without) = (layout.lit_flag(key, 0)?, layout.lit_flag(key, 1)?);
    if with_count != without {
        return Err(UiLayoutError::unresolved(
            key.movie,
            key.path,
            "a row is set differently with and without its count, which the HUD does not draw",
        ));
    }
    Ok(with_count)
}

/// Whether the row text shrinks to fit its field, by the auto-size mode the row sets.
fn shrinks(layout: &UiLayout) -> Result<bool, UiLayoutError> {
    let key = &KEYS.row_auto_size;
    match layout.lit_string(key, 0)?.as_str() {
        "shrink" => Ok(true),
        "none" => Ok(false),
        other => Err(UiLayoutError::unresolved(
            MOVIE,
            key.path,
            format!("the auto-size mode '{other}' is not one the HUD draws"),
        )),
    }
}

/// What the widget last built its items for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shown {
    revision: u64,
    fb: (u32, u32),
    rows: usize,
    selected: usize,
}

impl Shown {
    fn of(view: &QuickLootSnapshot<'_>, fb: (u32, u32)) -> Self {
        Self {
            revision: view.revision,
            fb,
            rows: view.stacks.len(),
            selected: view.selected,
        }
    }
}

/// The quick-loot widget's text items, rebuilt only when the list's revision or the framebuffer
/// size changes, and its quads.
pub struct QuickContainerWidget {
    spec: QuickContainerSpec,
    ui: Arc<UiLayout>,
    shown: Option<Shown>,
    items: Vec<TextItem>,
}

impl QuickContainerWidget {
    pub fn new(spec: QuickContainerSpec, ui: Arc<UiLayout>) -> Self {
        Self {
            spec,
            ui,
            shown: None,
            items: Vec::new(),
        }
    }

    pub fn items(&self) -> &[TextItem] {
        &self.items
    }

    /// Shows `view` (or nothing) on a framebuffer of `fb` pixels laid out by `layout`; true when
    /// the items changed.
    pub fn update(
        &mut self,
        view: Option<QuickLootSnapshot<'_>>,
        fb: (u32, u32),
        layout: &Layout,
        tint: &UiTint,
    ) -> bool {
        let shown = view.as_ref().map(|view| Shown::of(view, fb));
        if shown == self.shown {
            return false;
        }
        self.items = view.map_or_else(Vec::new, |view| {
            self.spec.items(&view, &self.ui, layout, tint)
        });
        self.shown = shown;
        true
    }

    /// The brackets and the selection bar of what `update` last showed.
    pub fn emit(&self, qb: &mut QuadBuilder, layout: &Layout) {
        if let Some(shown) = &self.shown {
            self.spec.emit(shown.rows, shown.selected, qb, layout);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::rendering::hud::quad::recorded_rects;
    use crate::sim::inventory::{InventoryCategory, ItemDetails, ItemId};
    use crate::ui_layout::test_support::{
        FIXTURE_REGULAR_CLASS, assert_close, identity_color, instance, set_text_parts,
        synthesized_layout,
    };
    use serde_json::{Value, json};

    const HEADER_PATH: &str = "CenterGroup_mc/QuickContainerWidget_mc/ListHeaderAndBracket_mc/ContainerName_mc/textField_tf";
    const UPPER_PATH: &str = "CenterGroup_mc/QuickContainerWidget_mc/ListHeaderAndBracket_mc/BracketPairHolder_mc/UpperBracket_mc/@1";
    const LOWER_PATH: &str = "CenterGroup_mc/QuickContainerWidget_mc/ListHeaderAndBracket_mc/BracketPairHolder_mc/LowerBracket_mc/@1";
    /// Where the fixture places the header box and the first row, and the rows' pitch.
    const HEADER_AT: (f64, f64) = (700.0, 100.0);
    const FIRST_ROW_Y: f64 = 140.0;
    const ROW_PITCH: f64 = 30.0;
    const SELECTED_RGB: [u8; 3] = [0x10, 0x20, 0x30];
    const OTHER_RGB: [u8; 3] = [0xF0, 0xE0, 0xD0];
    const TINT: UiTint = UiTint {
        color: [1.0; 3],
        opacity: 1.0,
    };

    fn text_character(bounds: [f64; 4]) -> Value {
        json!({
            "kind": "text", "bounds": bounds, "font": FIXTURE_REGULAR_CLASS, "size": 20,
            "color": [255, 255, 255, 255], "align": "center",
            "flags": {"wordWrap": false, "multiline": false, "autoSize": false, "html": false},
        })
    }

    /// A white shape filling `[0, 0, w, h]`.
    fn filled_box(w: f64, h: f64) -> Value {
        json!({
            "kind": "shape", "bounds": [0, 0, w, h],
            "fills": [{"type": "solid", "color": [255, 255, 255, 255]}], "lines": [],
            "paths": [{"fillLeft": 1, "fillRight": 0, "line": 0, "start": [0, 0],
                       "edges": [[w, 0], [w, h], [0, h], [0, 0]]}],
        })
    }

    fn scaled(char: u32, sx: f64, sy: f64, tx: f64, ty: f64) -> Value {
        json!({
            "char": char, "kind": "shape", "depth": 1, "frames": [1, 1],
            "local": {"matrix": [sx, 0, 0, sy, tx, ty], "color": identity_color(), "visible": true},
            "world": {"matrix": [sx, 0, 0, sy, tx, ty], "color": identity_color()},
        })
    }

    fn row_y(index: usize) -> f64 {
        FIRST_ROW_Y + ROW_PITCH * index as f64
    }

    /// Rows whose selection bar is a 10x10 box scaled to 180x28 two pixels above and ten left of
    /// the row's name box; a header and two 200x4 bars standing in for the brackets.
    fn fixture() -> Arc<UiLayout> {
        let literal = |values: Value| json!({"values": values});
        let colour = |rgb: [u8; 3]| u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]]);
        let mut instances = serde_json::Map::new();
        instances.insert("CenterGroup_mc".into(), instance(1, "sprite", 640.0, 360.0));
        instances.insert(
            HEADER_PATH.into(),
            instance(10, "text", HEADER_AT.0, HEADER_AT.1),
        );
        instances.insert(UPPER_PATH.into(), instance(20, "shape", 690.0, 130.0));
        instances.insert(LOWER_PATH.into(), instance(20, "shape", 690.0, 300.0));
        for index in 0..5 {
            let row =
                format!("CenterGroup_mc/QuickContainerWidget_mc/ListItems_mc/ItemText{index}");
            instances.insert(
                format!("{row}/ItemName_tf"),
                instance(11, "text", 714.0, row_y(index)),
            );
            instances.insert(
                format!("{row}/SelectionIndicator_mc/@1"),
                scaled(21, 18.0, 2.8, 704.0, row_y(index) - 2.0),
            );
        }
        let redraw = "QuickContainerItem.redrawUIComponent#";
        let overlay = json!({
            "characters": {
                "10": text_character([-2.0, -2.0, 202.0, 28.0]),
                "11": text_character([-2.0, -2.0, 182.0, 28.0]),
                "20": filled_box(200.0, 4.0),
                "21": filled_box(10.0, 10.0),
            },
            "instances": instances,
            "literals": {
                "QuickContainerWidget.set:containerName#GlobalFunc.SetText(3)": literal(json!([true])),
                format!("{redraw}ItemName_tf.textColor="):
                    literal(json!([colour(SELECTED_RGB), colour(OTHER_RGB)])),
                format!("{redraw}SelectionIndicator_mc.alpha="): literal(json!([1, 0])),
                format!("{redraw}data.count>"): literal(json!([2])),
                format!("{redraw}data.text+"): literal(json!([" <"])),
                format!("{redraw}((data.text+\" (\")+data.count)+"): literal(json!([">"])),
                format!("{redraw}GlobalFunc.SetText(3)"): literal(json!([false, false])),
                format!("{redraw}GlobalFunc.SetText(4)"): literal(json!([false, false])),
                "QuickContainerItem.<init>#TextFieldEx.setTextAutoSize(1)": literal(json!(["shrink"])),
            },
        });
        Arc::new(synthesized_layout(
            &[&KEYS, &meters::SET_TEXT],
            &[(MOVIE, set_text_parts()), (MOVIE, overlay)],
        ))
    }

    fn spec() -> QuickContainerSpec {
        QuickContainerSpec::resolve(&fixture()).expect("the fixture resolves")
    }

    /// The synthetic quick-loot spec, for the scene tests of the HUD.
    pub(in crate::rendering::hud) fn synthetic() -> QuickContainerSpec {
        spec()
    }

    fn stacks(named: &[(&str, u32)]) -> Vec<InventoryItem> {
        named
            .iter()
            .zip(0..)
            .map(|((name, count), id)| InventoryItem {
                id: ItemId(id),
                form_key: None,
                name: (*name).to_owned(),
                category: InventoryCategory::Misc,
                count: *count,
                weight: 1.0,
                value: 1,
                equipped: false,
                favourite: None,
                legendary: false,
                details: ItemDetails::Misc,
            })
            .collect()
    }

    fn view(stacks: &[InventoryItem]) -> QuickLootSnapshot<'_> {
        QuickLootSnapshot {
            name: "Test Bin",
            stacks,
            selected: 0,
            revision: 1,
        }
    }

    fn hud_layout(fb: (u32, u32)) -> Layout {
        Layout::for_stage(1280.0, 720.0, fb.0 as f32, fb.1 as f32)
    }

    fn items_at(fb: (u32, u32), named: &[(&str, u32)]) -> Vec<TextItem> {
        spec().items(&view(&stacks(named)), &fixture(), &hud_layout(fb), &TINT)
    }

    fn texts(items: &[TextItem]) -> Vec<&str> {
        items.iter().map(|item| item.text.as_str()).collect()
    }

    #[test]
    fn a_row_shows_its_count_only_above_the_movies_threshold() {
        let items = items_at(
            (1280, 720),
            &[("Flux Gizmo", 3), ("Quill Sprocket", 2), ("Zeta Coil", 1)],
        );
        assert_eq!(
            texts(&items),
            ["TEST BIN", "Flux Gizmo <3>", "Quill Sprocket", "Zeta Coil"]
        );
    }

    #[test]
    fn the_header_is_upper_case_and_the_rows_keep_their_case() {
        let items = items_at((1280, 720), &[("Flux gizmo", 1)]);
        assert_eq!(texts(&items), ["TEST BIN", "Flux gizmo"]);
    }

    #[test]
    fn only_as_many_stacks_as_the_movie_has_rows_are_shown() {
        let names: Vec<String> = (0..7).map(|index| format!("Part {index}")).collect();
        let named: Vec<(&str, u32)> = names.iter().map(|name| (name.as_str(), 1)).collect();
        let items = items_at((1280, 720), &named);
        assert_eq!(items.len(), 1 + 5);
        assert_eq!(items[5].text, "Part 4");
    }

    #[test]
    fn the_selected_row_is_drawn_in_its_colour_and_the_others_in_theirs() {
        let items = items_at(
            (1280, 720),
            &[("Flux Gizmo", 1), ("Quill Sprocket", 1), ("Zeta Coil", 1)],
        );
        let [r, g, b] = TINT.apply_to(SELECTED_RGB);
        assert_eq!(items[1].colour, [r, g, b, 255]);
        for item in &items[2..] {
            let [r, g, b] = TINT.apply_to(OTHER_RGB);
            assert_eq!(item.colour, [r, g, b, 255], "{}", item.text);
        }
        assert!(items[1..].iter().all(|item| item.shrink));
        assert!(!items[0].shrink);
    }

    #[test]
    fn header_and_rows_sit_at_the_stage_centre_plus_their_offset_at_any_size() {
        for fb in [(1280_u32, 720_u32), (3440, 1440)] {
            let items = items_at(fb, &[("Flux Gizmo", 1), ("Quill Sprocket", 1)]);
            let scale = hud_layout(fb).scale();
            let centre = (fb.0 as f32 / 2.0, fb.1 as f32 / 2.0);
            let origin = |item: &TextItem| {
                item.map
                    .point(item.geometry.content_left(), item.geometry.line_top())
            };
            let (x, y) = origin(&items[0]);
            assert_close(x, centre.0 + (HEADER_AT.0 as f32 - 640.0) * scale);
            assert_close(y, centre.1 + (HEADER_AT.1 as f32 - 360.0) * scale);
            let (x, y) = origin(&items[2]);
            assert_close(x, centre.0 + (714.0 - 640.0) * scale);
            assert_close(y, centre.1 + (row_y(1) as f32 - 360.0) * scale);
        }
    }

    fn rects_of(rows: usize, selected: usize, fb: (u32, u32)) -> Vec<(PxRect, [f32; 4])> {
        let mut verts = Vec::new();
        let mut qb = QuadBuilder::new(&mut verts, fb.0 as f32, fb.1 as f32, 0.0, [0.0; 4]);
        spec().emit(rows, selected, &mut qb, &hud_layout(fb));
        qb.finish();
        recorded_rects(&verts, (fb.0 as f32, fb.1 as f32))
    }

    fn assert_rect(actual: PxRect, expected: [f32; 4]) {
        for (value, wanted) in [actual.x, actual.y, actual.w, actual.h]
            .into_iter()
            .zip(expected)
        {
            assert!(
                (value - wanted).abs() < 1e-3,
                "{actual:?} against {expected:?}"
            );
        }
    }

    #[test]
    fn both_brackets_and_only_the_selected_rows_bar_are_drawn() {
        let rects = rects_of(3, 0, (1280, 720));
        assert_eq!(rects.len(), 3);
        assert_rect(rects[0].0, [690.0, 130.0, 200.0, 4.0]);
        assert_rect(rects[1].0, [690.0, 300.0, 200.0, 4.0]);
        assert_rect(rects[2].0, [704.0, row_y(0) as f32 - 2.0, 180.0, 28.0]);
        let opaque_white =
            |colour: &[f32; 4]| colour.iter().all(|channel| (channel - 1.0).abs() < 1e-6);
        assert!(rects.iter().all(|(_, colour)| opaque_white(colour)));
    }

    #[test]
    fn the_bar_follows_the_selection_and_scales_with_the_framebuffer() {
        let rects = rects_of(2, 1, (2560, 1440));
        assert_eq!(rects.len(), 3);
        assert_rect(
            rects[2].0,
            [704.0 * 2.0, (row_y(1) as f32 - 2.0) * 2.0, 360.0, 56.0],
        );
    }

    #[test]
    fn rows_set_differently_with_and_without_their_count_are_refused() {
        let key = &KEYS.row_upper_case;
        let overlay = json!({
            "literals": { key.path: {"values": [true, false]} },
        });
        let altered = synthesized_layout(
            &[&KEYS, &meters::SET_TEXT],
            &[(MOVIE, set_text_parts()), (MOVIE, overlay)],
        );
        let error = same_for_both_rows(&altered, key).unwrap_err();
        assert!(error.to_string().contains("SetText(3)"), "{error}");
    }

    #[test]
    fn a_colour_literal_outside_rgb_is_refused() {
        let key = &KEYS.row_text_colours;
        let overlay = json!({
            "literals": { key.path: {"values": [0x0100_0000_u32, 0]} },
        });
        let altered = synthesized_layout(&[&KEYS], &[(MOVIE, overlay)]);
        let error = rgb_of(&altered, key, 0).unwrap_err();
        assert!(error.to_string().contains("not an RGB value"), "{error}");
    }

    fn widget() -> QuickContainerWidget {
        QuickContainerWidget::new(spec(), fixture())
    }

    #[test]
    fn items_are_rebuilt_only_when_the_revision_or_the_framebuffer_changes() {
        let mut widget = widget();
        let layout = hud_layout((1280, 720));
        let full = stacks(&[("Flux Gizmo", 3)]);
        assert!(!widget.update(None, (1280, 720), &layout, &TINT));
        assert!(widget.update(Some(view(&full)), (1280, 720), &layout, &TINT));
        assert!(!widget.update(Some(view(&full)), (1280, 720), &layout, &TINT));
        assert!(widget.update(Some(view(&full)), (2560, 1440), &layout, &TINT));
        let taken = QuickLootSnapshot {
            revision: 2,
            ..view(&[])
        };
        assert!(widget.update(Some(taken), (2560, 1440), &layout, &TINT));
        assert_eq!(texts(widget.items()), ["TEST BIN"]);
        assert!(widget.update(None, (2560, 1440), &layout, &TINT));
        assert_eq!(widget.items(), []);
    }

    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_installed_movie_resolves_the_quick_loot_widget() {
        let layout = super::super::real_install::installed_layout();
        layout.validate(&[&KEYS]).unwrap();
        let spec = QuickContainerSpec::resolve(&layout).unwrap();
        println!("{spec:#?}");
        assert_eq!(spec.rows.len(), 5);
    }
}
