//! The quick-loot widget of the HUD movie (`CenterGroup_mc/QuickContainerWidget_mc`): the name of
//! the container aimed at, its bracket art, its shaded background, one row per shown stack with the
//! selected row on its selection bar, and the hint row below. The movie places all of it relative
//! to the centre of the stage, where the crosshair is.
//!
//! Drawn from the layout document:
//! - The header field `ListHeaderAndBracket_mc/ContainerName_mc/textField_tf` and the two bracket
//!   shapes `UpperBracket_mc` and `LowerBracket_mc` under `BracketPairHolder_mc`, which the
//!   document places visible.
//! - The component settings of `BracketPairHolder_mc`
//!   (`HUDMenu_fla.ListHeaderAndBracket_50.__setProp_BracketPairHolder_mc_...`):
//!   `bUseShadedBackground` (true in the installed movie) draws the shaded background with
//!   [`super::backdrop`] over the holder's bounds; `bShowBrackets` (false there) would add the
//!   component's own brackets, drawn only when the document enables them.
//! - As many row clips as `QuickContainerWidget.cuiNumClips` (5) names, each
//!   `ListItems_mc/ItemText<n>` with its `SelectionIndicator_mc` and `ItemName_tf`, and the
//!   `QuickContainerItem` literals for the text colour, the bar's alpha, the count suffix and the
//!   `SetText` arguments. A list longer than the clips shows a window of it that follows the
//!   selection, with a marker for the stacks below it in the last clip ([`Window`]).
//! - The placement for the list's size (`PositionForListSize`, see [`ListPlacement`]): the header,
//!   the upper bracket, the rows and the top of the background move down by the row clips' pitch
//!   for every clip the list leaves empty; the lower bracket and the hint row stay. A list of one
//!   stack of the same container keeps the placement before it (the first list after a load, and
//!   one of another container, take one row), a
//!   container emptied while looked into keeps it ([`ListPlacement::rows_for`] says which cases are measured), and a load
//!   forgets it ([`QuickContainerWidget::forget_placement`]).
//! - The hint row `ButtonHintBar_mc`: the hints of the widget's `new BSButtonHintData` literals,
//!   laid out and greyed out by the shared button hint component ([`HintRowSpec`]); boot refuses
//!   a layout that turns the bar's own brackets or background on.
//!
//! Assumptions, each a measurement of the original without a source in the document:
//! - [`hint_states`]: which hints show and which are greyed out.
//! - An empty container shows no shaded background (measured on one empty container; the shader
//!   is native, and when it is drawn is not in the document).
//! - The background's look is the one measured on the message list ([`MESSAGE_LIST_LOOK`]), whose
//!   holder names the same native shader method and type. Open point: on the quick-loot list the
//!   original reads as a layer of about 0.61 alpha blended in display (sRGB) values, which also
//!   fits the message list's measurement; the HUD pass blends in linear light, so over dark scenes
//!   this engine's background is more opaque and greener than the original's.
//!
//! A container whose owner is not the player (see [`QuickLootSnapshot::stealing`]) shows its take
//! hint as [`STEAL_LABEL`], its unselected rows in the warning colour and its selection bar in the
//! same colour, which the HUD tint does not multiply ([`super::warning`]); the header, the
//! brackets, the transfer hint and the selected row's text keep their look. Measured in the
//! original, job `20261214-1931-cl_steal_lock`, frames `s1_aim_a` and `s1_aim_b`: peak RGB about
//! (255, 95, 60) on the rows and the bar, which [`WARNING_RGB`] matches within one level.
//!
//! The fade ([`SHOW_FADE`], [`HIDE_FADE`]) multiplies the whole widget: frame, rows, bar and
//! hints. The HUD document does not hold it: the widget's constructor holds only `alpha=0` and
//! `visible=false` (`QuickContainerWidget.<init>#alpha=`, `visible=`), so the timing is the
//! executable's and comes from the measurements on the constants.
//!
//! Not drawn: the row icons (legendary, favourite, tagged for search, better than
//! equipped): their art is exported, but nothing marks a container's stack with these states yet.

use std::sync::Arc;

use super::bracket::{BracketKeys, BracketSpec, bracket_keys};
use super::fade::{Fade, FadeTiming};
use super::field_text::{ScreenMap, TextExtent, TextItem};
use super::hint_row::{HintRowSpec, HudHint};
use super::layout::Layout;
use super::messages::OBSERVED as MESSAGE_LIST_LOOK;
use super::meters;
use super::quad::{PxRect, QuadBuilder};
use super::shape::{StageBox, StageRect, outline_boxes};
use super::text_face::{TextFace, TextShadow};
use super::warning::{WARNING_RGB, warning_linear};
use crate::rendering::scaleform::shaded_background::{BackdropKeys, BackdropSpec, backdrop_keys};
use crate::rendering::ui_colour::UiTint;
use crate::sim::quick_loot::QuickLootSnapshot;
use crate::ui_layout::button_hint::ButtonHintKeys;
use crate::ui_layout::set_text::SetTextRules;
use crate::ui_layout::{
    BoundsKey, LiteralKey, NumberKey, PlacementKey, ShapeKey, TextKey, UiLayout, UiLayoutError,
    key_check_fields,
};

const MOVIE: &str = meters::MOVIE;

/// The setting literals of the bracket holder, which carry its bracket and background settings.
macro_rules! holder_prefix {
    () => {
        "HUDMenu_fla.ListHeaderAndBracket_50.__setProp_BracketPairHolder_mc_ListHeaderAndBracket_BracketPairHolder_mc_0#BracketPairHolder_mc"
    };
}

/// The setting literals of the hint bar.
macro_rules! bar_prefix {
    () => {
        "QuickContainerWidget.__setProp_ButtonHintBar_mc_QuickContainerWidget_ButtonHintBar_mc_0#ButtonHintBar_mc"
    };
}

macro_rules! widget_path {
    ($rest:expr) => {
        concat!("CenterGroup_mc/QuickContainerWidget_mc/", $rest)
    };
}

macro_rules! row_keys {
    ($index:literal) => {
        RowKeys {
            clip: PlacementKey::new(
                MOVIE,
                widget_path!(concat!("ListItems_mc/ItemText", $index)),
            ),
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
    clip: PlacementKey,
    indicator: ShapeKey,
    name: TextKey,
}

key_check_fields!(RowKeys {
    clip,
    indicator,
    name
});

pub struct QuickContainerKeys {
    centre: PlacementKey,
    header: TextKey,
    header_upper_case: LiteralKey,
    upper_bracket: ShapeKey,
    lower_bracket: ShapeKey,
    /// The bracket holder, whose bounds the shaded background covers.
    holder: BoundsKey,
    holder_brackets: BracketKeys,
    holder_backdrop: BackdropKeys,
    /// How many row clips the movie lays out.
    row_count: NumberKey,
    /// Keys of the row clips, top to bottom; the movie uses the first `row_count`.
    rows: [RowKeys; 5],
    /// How many positions `PositionForListSize` holds beyond `cuiNumClips` (see
    /// [`ListPlacement`]).
    positions_beyond_clips: LiteralKey,
    /// The list size whose position `PositionForListSize` is read at by a literal index: the
    /// size an empty list is placed as.
    empty_list_size: LiteralKey,
    /// The two values `textColor` takes in the row's redraw (see [`SELECTED`]).
    row_text_colours: LiteralKey,
    /// The two values the selection bar's `alpha` takes in the row's redraw (see [`SELECTED`]).
    indicator_alphas: LiteralKey,
    count_shown_above: LiteralKey,
    count_prefix: LiteralKey,
    count_suffix: LiteralKey,
    /// The row text's `SetText` arguments, once for a row with and once without its count.
    row_upper_case: LiteralKey,
    row_truncates: LiteralKey,
    row_auto_size: LiteralKey,
    /// The hint bar, its component settings, and the labels and PC keys of its hints in the order
    /// the widget creates them.
    bar: PlacementKey,
    bar_brackets: LiteralKey,
    bar_backdrop: LiteralKey,
    hint: ButtonHintKeys,
    hint_labels: LiteralKey,
    hint_keys: LiteralKey,
}

/// The hints the widget creates: take, transfer and a special action, in this order.
const HINTS: usize = 3;

/// The take hint's label for a container whose owner is not the player. Measured in the original,
/// job `20261214-1931-cl_steal_lock`, frames `s1_aim_a` and `s1_aim_b`: the hint reads the steal
/// text. The movie's constructor creates the hint with the take label only, so the key is the one
/// the transfer screen's accept getter lists (`ContainerMenu.get:AcceptButtonText#return`).
/// Assumption, unmeasured: that the quick-loot list uses that key and no other that translates to
/// the same text.
const STEAL_LABEL: &str = "$STEAL";
/// The take hint's place among the hints the widget creates.
const TAKE_HINT: usize = 0;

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
    holder: BoundsKey::new(
        MOVIE,
        widget_path!("ListHeaderAndBracket_mc/BracketPairHolder_mc"),
    ),
    holder_brackets: bracket_keys!(MOVIE, holder_prefix!()),
    holder_backdrop: backdrop_keys!(MOVIE, holder_prefix!()),
    row_count: NumberKey::new(MOVIE, "QuickContainerWidget.cuiNumClips"),
    rows: [
        row_keys!("0"),
        row_keys!("1"),
        row_keys!("2"),
        row_keys!("3"),
        row_keys!("4"),
    ],
    positions_beyond_clips: LiteralKey::new(MOVIE, "QuickContainerWidget.<init>#cuiNumClips+", 1),
    empty_list_size: LiteralKey::new(
        MOVIE,
        "QuickContainerWidget.<init>#PositionForListSize[]",
        1,
    ),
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
    bar: PlacementKey::new(MOVIE, widget_path!("ButtonHintBar_mc")),
    bar_brackets: LiteralKey::flags(MOVIE, concat!(bar_prefix!(), ".bShowBrackets="), 1),
    bar_backdrop: LiteralKey::flags(MOVIE, concat!(bar_prefix!(), ".bUseShadedBackground="), 1),
    hint: ButtonHintKeys::of(MOVIE),
    hint_labels: LiteralKey::texts(
        MOVIE,
        "QuickContainerWidget.<init>#new BSButtonHintData(0)",
        HINTS,
    ),
    hint_keys: LiteralKey::texts(
        MOVIE,
        "QuickContainerWidget.<init>#new BSButtonHintData(1)",
        HINTS,
    ),
};

key_check_fields!(QuickContainerKeys {
    centre,
    header,
    header_upper_case,
    upper_bracket,
    lower_bracket,
    holder,
    holder_brackets,
    holder_backdrop,
    row_count,
    rows,
    positions_beyond_clips,
    empty_list_size,
    row_text_colours,
    indicator_alphas,
    count_shown_above,
    count_prefix,
    count_suffix,
    row_upper_case,
    row_truncates,
    row_auto_size,
    bar,
    bar_brackets,
    bar_backdrop,
    hint,
    hint_labels,
    hint_keys,
});

/// How a hint of the row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HintState {
    Hidden,
    Enabled,
    Disabled,
}

/// The state of each hint, in the order the widget creates them: take is greyed out while the
/// container is empty, transfer always shows, the special action never does.
///
/// Assumption, measured in the original on one container with stacks and one empty container: the
/// widget's `PopulateButtonBar` sets each hint's visibility from values the game passes in, which
/// the document does not hold; whether take is disabled or hidden on any other condition is not
/// known.
pub(super) fn hint_states(has_stacks: bool) -> [HintState; HINTS] {
    let take = if has_stacks {
        HintState::Enabled
    } else {
        HintState::Disabled
    };
    [take, HintState::Enabled, HintState::Hidden]
}

/// The value of a two-value row literal (`textColor`, `alpha`) that a selected row takes: the
/// first, confirmed by the original, whose selected row is black (`textColor` 0) on its opaque bar
/// (`alpha` 1). The measured core of the original's selected text, about (1, 16, 1) at 1600 x 900,
/// is the bar showing through the edges of thin glyph strokes, not a colour of the text: its
/// darkest pixels are black.
const SELECTED: usize = 0;
const UNSELECTED: usize = 1;

/// (b) Measured in the original: the selected row's dark text on its filled bar has no shadow,
/// while the unselected rows' text has one (a black pixel right of each stem). Seen at 1600 x 900
/// in capture job `20261214-2051-cl_quick_order2`, frames `o2_n14_down_03`, `o2_n14_down_07` and
/// `o2_n15_down_09`: the stems of the selected text are as wide as the lit stems of the
/// unselected text, with antialiasing on both sides and no swept dark edge.
const SELECTED_SHADOW: TextShadow = TextShadow::None;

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

/// Where the list sits for its size, read from the widget's `PositionForListSize`: the script
/// keeps one vertical position per list size, `cuiNumClips` plus `cuiNumClips+` (1) of them, so
/// sizes 0 to `cuiNumClips`, writes the entry of size 0 by a literal index and reads the entry of
/// size `PositionForListSize[]` (1) by a literal index, which places an empty list as a list of
/// that size. The script computes the positions themselves; the reading here is that a list `rows`
/// long has its top at the authored place of the full list moved down by the row clips' pitch for
/// each clip it leaves empty, while the lower bracket and the hint row stay where they are
/// authored. Confirmed in the original for 2, 3, 4 and 5 or more stacks (jobs `job2a_short_list`
/// and `cl_quick`) and for an empty container (job `cl_search`). Which size the frame is laid out
/// for is [`Self::rows_for`]: a list of one stack does not take its own entry.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ListPlacement {
    /// The vertical distance between two row clips, from their authored positions.
    pitch: f32,
    clips: usize,
    /// The size an empty list is placed as.
    least_rows: usize,
}

/// The rows a list of one stack is laid out for when the frame is laid out fresh: after a load,
/// and when the aimed container is not the one laid out before. The one-row place, upper bracket
/// line at 342.4 on the 1280 x 720 stage. Measured (class b): job `20261214-1944-cl_quick_order`,
/// frame `s1_n01` (first list after a load, 341.6 read against 342.4 nominal; caveat: the player
/// may have faced the cabinet before the frame), and job `20261215-0211-cl_open_rows_b`, frames
/// `ob_b1` (first list after a load, upper line 427 px = 341.6 stage) and `ob_b3`/`ob_b5` (one
/// stack of cabinet 000ADF3A after a five-row list of another container, 427 again, not 277).
const FRESH_ONE_STACK_ROWS: usize = 1;

/// The fewest rows a list of one stack takes after the frame was laid out for an empty list. Measured (class b): job `20261214-1215-cl_quick`, frames `q1_desk_a` to
/// `q1_desk_c`: the desk, first aimed at while empty (one-row place, 342.4, job 0c's frame of the
/// same desk and pose), showed the two-row place (312.0) once it held one stack while still aimed
/// at. Every other kept layout is at least this already (see [`ListPlacement::rows_for`]).
const ONE_STACK_AFTER_EMPTY_ROWS: usize = 2;

/// The size the frame was last laid out for, and for which container.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Placed {
    rows: usize,
    container: String,
    /// The frame was laid out for an empty list, at its place.
    for_empty_list: bool,
}

impl ListPlacement {
    fn resolve(layout: &UiLayout, clips: &[RowKeys]) -> Result<Self, UiLayoutError> {
        let beyond = layout.lit_whole(&KEYS.positions_beyond_clips, 0)?;
        if beyond != 1 {
            return Err(UiLayoutError::unresolved(
                MOVIE,
                KEYS.positions_beyond_clips.path,
                format!(
                    "the list keeps {beyond} positions beyond its clips, not one per list size"
                ),
            ));
        }
        let least_rows = layout.lit_whole(&KEYS.empty_list_size, 0)? as usize;
        if least_rows > clips.len() {
            return Err(UiLayoutError::unresolved(
                MOVIE,
                KEYS.empty_list_size.path,
                format!(
                    "an empty list is placed as {least_rows} rows, more than the {} clips",
                    clips.len()
                ),
            ));
        }
        let tops = clips
            .iter()
            .map(|clip| Ok(layout.get(&clip.clip)?.world.matrix.ty))
            .collect::<Result<Vec<f32>, UiLayoutError>>()?;
        Ok(Self {
            pitch: row_pitch(&tops)?,
            clips: clips.len(),
            least_rows,
        })
    }

    /// The size the frame is laid out for when a list `len` long of `container` shows, after it
    /// was laid out as `previous`:
    /// - Two stacks or more: that many rows, at most the clips (the reading above). Assumption,
    ///   unmeasured: a take that leaves two of three stacks lays the frame out anew at the two-row
    ///   place; no measured frame shows a list a take shrank from three stacks to two.
    /// - One stack: the rows laid out before while the list shows the same container, also after
    ///   looking away and back (measured, class b: job `20261214-1944-cl_quick_order`, frames
    ///   `s2_n05`/`s2_n01` 5 rows to one stack at 221.6, `s3_n03`/`s3_n01` 3 rows at 281.6,
    ///   `s4_added_n01` 3 rows kept after looking away and back at 281.6; job
    ///   `20261214-1215-cl_quick`: a take that left one of two stayed at the two-row place, a
    ///   rebuild with one stack after four stayed at four), but at least
    ///   [`ONE_STACK_AFTER_EMPTY_ROWS`] after a frame laid out for an empty list. With no layout
    ///   before, or for another container than the one laid out before, the frame is laid out
    ///   fresh: [`FRESH_ONE_STACK_ROWS`] (rule (b), measured: job `20261215-0211-cl_open_rows_b`,
    ///   frames `ob_b1..ob_b5` upper lines 427/277/427/427/427, one stack after a five-row list of
    ///   another container at 427, not 277).
    /// - No stack: the empty-list size for a container other than the one laid out before
    ///   (measured in the original, job `cl_search`: an empty desk aimed at after a two-row
    ///   cabinet at 342.4), and the layout kept when the same container empties, also after
    ///   looking away and back (measured, class b: job `cl_quick`, the cabinet emptied by takes
    ///   stayed at 312.0; job `20261214-1944-cl_quick_order`, frame `s4_empty`, 3 rows kept at
    ///   281.6). Assumption, unmeasured: that the container, not the list being shown anew,
    ///   decides between the two.
    fn rows_for(&self, len: usize, container: &str, previous: Option<&Placed>) -> usize {
        match (len, previous) {
            (0, Some(placed)) if placed.container == container => placed.rows,
            (0, _) => self.least_rows,
            (1, None) => FRESH_ONE_STACK_ROWS,
            (1, Some(placed)) if placed.container != container => FRESH_ONE_STACK_ROWS,
            (1, Some(placed)) if placed.for_empty_list => {
                placed.rows.max(ONE_STACK_AFTER_EMPTY_ROWS).min(self.clips)
            }
            (1, Some(placed)) => placed.rows.min(self.clips),
            _ => len.min(self.clips),
        }
    }

    /// How far down from its authored place the list's top sits for a frame laid out for `rows`.
    fn shift(&self, rows: usize) -> f32 {
        self.pitch * self.clips.saturating_sub(rows) as f32
    }
}

/// The one distance between consecutive row clips, whose authored tops are `tops`.
fn row_pitch(tops: &[f32]) -> Result<f32, UiLayoutError> {
    let path = KEYS.rows[0].clip.path;
    let [first, second, ..] = tops else {
        return Err(UiLayoutError::unresolved(
            MOVIE,
            path,
            "fewer than two row clips give no row pitch",
        ));
    };
    let pitch = second - first;
    let even = tops
        .windows(2)
        .all(|pair| ((pair[1] - pair[0]) - pitch).abs() < 1e-3);
    if pitch <= 0.0 || !even {
        return Err(UiLayoutError::unresolved(
            MOVIE,
            path,
            format!("the row clips at {tops:?} are not evenly spaced downwards"),
        ));
    }
    Ok(pitch)
}

/// The text the last row clip reads in place of a stack while more stacks follow the window than
/// the clips show. Measured in the original (jobs `job2a_short_list` and `cl_quick`): three dots in
/// the fifth clip of every list of more than five stacks, centred as the names are; the widget's
/// script holds no such literal.
const MORE_STACKS: &str = "...";

/// What the row clips show of a list: `stacks` stacks from stack `first` on in the first clips
/// and, when `more` is set, [`MORE_STACKS`] in the clip after them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Window {
    first: usize,
    stacks: usize,
    more: bool,
}

impl Window {
    /// The window of a list `len` long in `clips` row clips with stack `selected` selected, after
    /// the window started at stack `previous_first`.
    ///
    /// A list of at most `clips` stacks shows whole. A longer one shows a stack fewer than the
    /// clips and [`MORE_STACKS`] in the last clip; the selection walks down to the last of those
    /// stacks, then the window follows it a stack at a time, and going up the selection walks up
    /// inside the window before the window follows it (measured in the original, job `cl_quick`: a
    /// list of 12 scrolled down to its seventh stack and back up two).
    ///
    /// Assumption, unmeasured (the original was never scrolled to the end of a list): once the
    /// window reaches the last stack, the last clip shows that stack in place of the marker, and
    /// the selection moves onto it.
    fn of(previous_first: usize, selected: usize, len: usize, clips: usize) -> Self {
        if len <= clips {
            return Self {
                first: 0,
                stacks: len,
                more: false,
            };
        }
        let last_first = len - clips;
        let lowest_selected_clip = clips.saturating_sub(2);
        let first = previous_first
            .max(selected.saturating_sub(lowest_selected_clip))
            .min(selected)
            .min(last_first);
        let reaches_the_end = first == last_first;
        Self {
            first,
            stacks: if reaches_the_end { clips } else { clips - 1 },
            more: !reaches_the_end,
        }
    }
}

/// The quick-loot widget's values from the layout, resolved once. Positions are stage pixels of
/// the HUD movie.
#[derive(Debug, Clone, PartialEq)]
pub struct QuickContainerSpec {
    /// The stage point the crosshair sits at.
    centre: (f32, f32),
    header: TextFace,
    header_upper_case: bool,
    upper_bracket: Vec<StageBox>,
    lower_bracket: Vec<StageBox>,
    /// The bracket holder's bounds as authored for a full list, which its shaded background and
    /// its own brackets frame.
    holder: StageRect,
    holder_brackets: Option<BracketSpec>,
    holder_backdrop: Option<BackdropSpec>,
    rows: Vec<RowSpec>,
    placement: ListPlacement,
    selected: RowLook,
    unselected: RowLook,
    count_shown_above: u32,
    count_prefix: String,
    count_suffix: String,
    row_upper_case: bool,
    row_truncates: bool,
    row_shrinks: bool,
    set_text: SetTextRules,
    /// The registration point of the hint bar.
    bar: (f32, f32),
    hints: HintRowSpec,
    hint_labels: [String; HINTS],
    hint_keys: [String; HINTS],
}

impl QuickContainerSpec {
    pub fn resolve(layout: &UiLayout) -> Result<Self, UiLayoutError> {
        for setting in [&KEYS.bar_brackets, &KEYS.bar_backdrop] {
            if layout.lit_flag(setting, 0)? {
                return Err(UiLayoutError::unresolved(
                    MOVIE,
                    setting.path,
                    "the quick-loot hint bar draws brackets or a shaded background, which the HUD does not draw",
                ));
            }
        }
        let centre = layout.get(&KEYS.centre)?.world.matrix;
        let bar = layout.get(&KEYS.bar)?.world.matrix;
        let shape_boxes = |key: &ShapeKey| outline_boxes(MOVIE, key.path, &layout.get(key)?);
        let [x0, y0, x1, y1] = layout.get(&KEYS.holder)?;
        let clips = row_keys(layout)?;
        let rows = clips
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
        let hint_texts = |key: &LiteralKey| {
            let mut texts: [String; HINTS] = Default::default();
            for (index, text) in texts.iter_mut().enumerate() {
                *text = layout.lit_string(key, index)?;
            }
            Ok::<_, UiLayoutError>(texts)
        };
        let set_text = meters::SET_TEXT.resolve(layout)?;
        layout.translate_text(STEAL_LABEL)?;
        Ok(Self {
            centre: (centre.tx, centre.ty),
            header: TextFace::resolve(layout, &KEYS.header, None)?,
            header_upper_case: layout.lit_flag(&KEYS.header_upper_case, 0)?,
            upper_bracket: shape_boxes(&KEYS.upper_bracket)?,
            lower_bracket: shape_boxes(&KEYS.lower_bracket)?,
            holder: StageRect {
                x: x0,
                y: y0,
                w: x1 - x0,
                h: y1 - y0,
            },
            holder_brackets: BracketSpec::resolve(layout, &KEYS.holder_brackets)?,
            holder_backdrop: BackdropSpec::resolve(layout, &KEYS.holder_backdrop)?,
            rows,
            placement: ListPlacement::resolve(layout, clips)?,
            selected: look(SELECTED)?,
            unselected: look(UNSELECTED)?,
            count_shown_above: layout.lit_whole(&KEYS.count_shown_above, 0)?,
            count_prefix: layout.lit_string(&KEYS.count_prefix, 0)?,
            count_suffix: layout.lit_string(&KEYS.count_suffix, 0)?,
            row_upper_case: same_for_both_rows(layout, &KEYS.row_upper_case)?,
            row_truncates: same_for_both_rows(layout, &KEYS.row_truncates)?,
            row_shrinks: shrinks(layout)?,
            hints: HintRowSpec::resolve(layout, &KEYS.hint, set_text.clone())?,
            set_text,
            bar: (bar.tx, bar.ty),
            hint_labels: hint_texts(&KEYS.hint_labels)?,
            hint_keys: hint_texts(&KEYS.hint_keys)?,
        })
    }

    /// The families of the faces the widget draws in.
    pub fn families(&self) -> impl Iterator<Item = &str> {
        std::iter::once(&self.header)
            .chain(self.rows.iter().map(|row| &row.name))
            .map(|face| face.family.as_str())
            .chain(self.hints.families())
    }

    /// How many stacks show at once.
    fn clips(&self) -> usize {
        self.rows.len()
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

    /// The hints the row shows for a list with or without stacks, left to right; the take hint
    /// reads [`STEAL_LABEL`] while `stealing`.
    fn shown_hints(&self, has_stacks: bool, stealing: bool) -> Vec<HudHint<'_>> {
        let take_label = if stealing {
            STEAL_LABEL
        } else {
            self.hint_labels[TAKE_HINT].as_str()
        };
        hint_states(has_stacks)
            .into_iter()
            .zip(self.hint_keys.iter().zip(&self.hint_labels))
            .enumerate()
            .filter(|(_, (state, _))| *state != HintState::Hidden)
            .map(|(index, (state, (key, label)))| HudHint {
                key,
                label: if index == TAKE_HINT {
                    take_label
                } else {
                    label
                },
                detail: None,
                enabled: state == HintState::Enabled,
            })
            .collect()
    }

    /// The header, the rows of `window`, and the hint row.
    #[allow(
        clippy::too_many_arguments,
        reason = "one list's inputs, named at the call"
    )]
    fn items(
        &self,
        view: &QuickLootSnapshot<'_>,
        window: Window,
        placed_rows: usize,
        ui: &UiLayout,
        layout: &Layout,
        tint: &UiTint,
        measure: impl FnMut(&TextItem) -> TextExtent,
    ) -> Vec<TextItem> {
        let map = ScreenMap::centred_on(layout, self.centre);
        let shift = self.placement.shift(placed_rows);
        // The header's call passes no truncate argument.
        let header_text = self
            .set_text
            .apply(ui, view.name, self.header_upper_case, false);
        let header = self.header.item(
            self.header.geometry.translated(0.0, shift),
            header_text,
            map,
            tint,
        );
        let shown = view
            .stacks
            .iter()
            .enumerate()
            .skip(window.first)
            .take(window.stacks)
            .map(|(index, stack)| {
                (
                    index == view.selected,
                    self.row_label(&stack.name, stack.count),
                )
            });
        let marker = window.more.then(|| (false, MORE_STACKS.to_owned()));
        let rows = self
            .rows
            .iter()
            .zip(shown.chain(marker))
            .map(|(spec, (selected, label))| {
                let face = TextFace {
                    colour: self.look(selected).text,
                    shadow: if selected {
                        SELECTED_SHADOW
                    } else {
                        TextShadow::Drop
                    },
                    ..spec.name.clone()
                };
                let text = self
                    .set_text
                    .apply(ui, &label, self.row_upper_case, self.row_truncates);
                let item = TextItem {
                    shrink: self.row_shrinks,
                    ..face.item(face.geometry.translated(0.0, shift), text, map, tint)
                };
                if view.stealing && !selected {
                    warning_row(item)
                } else {
                    item
                }
            });
        let hints = self.shown_hints(!view.stacks.is_empty(), view.stealing);
        let hint_items = self
            .hints
            .items(self.bar, &hints, ui, layout, map, tint, measure);
        std::iter::once(header)
            .chain(rows)
            .chain(hint_items)
            .collect()
    }

    /// The bracket art, the selection bar in slot `selected_slot` of the first `slots` row clips,
    /// the holder's own brackets when the movie enables them and, for a list with stacks, its
    /// shaded background, which as a flat rectangle is pushed after every shadowed one and drawn
    /// beneath them, all placed for a frame laid out for `placed_rows`. The selection bar takes
    /// the warning colour while `stealing`. Every alpha is multiplied by `opacity`.
    #[allow(
        clippy::too_many_arguments,
        reason = "one list's inputs, named at the call"
    )]
    fn emit(
        &self,
        placed_rows: usize,
        has_stacks: bool,
        slots: usize,
        selected_slot: usize,
        stealing: bool,
        opacity: f32,
        qb: &mut QuadBuilder,
        layout: &Layout,
        tint: &UiTint,
    ) {
        let map = ScreenMap::centred_on(layout, self.centre);
        let shift = self.placement.shift(placed_rows);
        let (x, y) = map.point(self.holder.x, self.holder.y + shift);
        let holder = PxRect {
            x,
            y,
            w: self.holder.w * map.scale,
            h: (self.holder.h - shift) * map.scale,
        };
        let mut draw = |stage_box: &StageBox, dy: f32, alpha: f32, warning: bool| {
            let [r, g, b, a] = stage_box.colour;
            let (x, y) = map.point(stage_box.rect.x, stage_box.rect.y + dy);
            let rect = PxRect {
                x,
                y,
                w: stage_box.rect.w * map.scale,
                h: stage_box.rect.h * map.scale,
            };
            if warning {
                let [r, g, b] = warning_linear();
                qb.rect_untinted(rect, [r, g, b, a * alpha * opacity]);
            } else {
                qb.rect(rect, [r, g, b, a * alpha * opacity]);
            }
        };
        for bracket in &self.upper_bracket {
            draw(bracket, shift, 1.0, false);
        }
        for bracket in &self.lower_bracket {
            draw(bracket, 0.0, 1.0, false);
        }
        for (slot, spec) in self.rows.iter().take(slots).enumerate() {
            let alpha = self.look(slot == selected_slot).indicator_alpha;
            if alpha > 0.0 {
                for part in &spec.indicator {
                    draw(part, shift, alpha, stealing);
                }
            }
        }
        if let Some(brackets) = &self.holder_brackets {
            brackets.emit(qb, layout, brackets.frame(holder, layout), opacity);
        }
        if self.holder_backdrop.is_some() && has_stacks {
            BackdropSpec::emit(qb, holder, MESSAGE_LIST_LOOK.backdrop, tint, opacity);
        }
    }
}

/// `item` in the warning colour in place of its tinted colour, which keeps its alpha.
fn warning_row(item: TextItem) -> TextItem {
    let [_, _, _, alpha] = item.colour;
    let [r, g, b] = WARNING_RGB;
    TextItem {
        colour: [r, g, b, alpha],
        ..item
    }
}

/// The keys of the row clips the movie lays out: `cuiNumClips` of them.
fn row_keys(layout: &UiLayout) -> Result<&'static [RowKeys], UiLayoutError> {
    let count = layout.whole_constant(&KEYS.row_count)? as usize;
    KEYS.rows.get(..count).ok_or_else(|| {
        UiLayoutError::unresolved(
            MOVIE,
            KEYS.row_count.path,
            format!(
                "the movie lays out {count} row clips; the HUD knows the keys of {}",
                KEYS.rows.len()
            ),
        )
    })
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

/// What the widget last built its items for: the list's revision and length, its selection, its
/// window and the size its frame is laid out for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shown {
    revision: u64,
    fb: (u32, u32),
    len: usize,
    selected: usize,
    window: Window,
    placed_rows: usize,
    stealing: bool,
}

/// (b) Measured in the original, in the bar's opacity: after the aim changes the list keeps its
/// old opacity for two rendered frames, 33 ms at 60 fps and 67 ms at 30 fps, in both directions.
/// Jobs `20261215-0608-cl_ql_fade` (60 fps, four fade-ins and four fade-outs),
/// `20261215-0328-cl_fade_rec` (60 fps, four fade-outs) and `20261215-0708-cl_ql_fade` (target
/// `laptop-vanilla-30hz`, 30 fps, four fade-ins and four fade-outs). That the hold is a frame
/// count and not a time was decided by the 30 Hz run, sealed prediction
/// `containers-looting_predictions-ql-fade-30.md`, whose verdict was "neither A nor B": the delay
/// counts frames, the ramp counts time. (The first 30 fps job, `20261215-0638-cl_ql_fade`, was
/// void: the game ran at 60 fps.)
///
/// The frames are counted from the frame that draws the new aim, as the measurement counts them:
/// there f0 is the first video frame in which the world has moved, and f0 and f1 keep the old
/// opacity, so the first change of opacity is on f2. The engine's latency from the pick to the
/// draw is zero frames (capture `wp20`/OE-B2: the world jump and the list switching fully on are
/// the same frame, 30, and on hide both are frame 120), so the update that first sees the new
/// target is f0 and the opacity first changes on the third update.
const HOLD_FRAMES: u32 = 2;

/// (b) Measured in the original, in the bar's opacity, from the first frame on the container (f0):
/// the mean per frame of the fade-ins of jobs `20261215-0608-cl_ql_fade` (60 fps) and
/// `20261215-0708-cl_ql_fade` (30 fps), fitted by least squares over one ramp duration of the
/// model of [`HOLD_FRAMES`]: frames f0 and f1 keep the opacity, then each frame from f2 on adds
/// its own dt over the ramp, clamped to 1. A free start frame fitted to 1.99. Fit: ramp 0.090 s
/// (90.5 ms, rounded to 1 ms); residual at most 0.028 at 60 fps (frame 6) and 0.007 at 30 fps
/// (frame 3). The script is `fit_fade.py` of the session; the per-frame means are in the findings
/// sections `ql_fade` and `ql_fade 30 Hz` of the vanilla-open-rows notes.
pub(super) const SHOW_FADE: FadeTiming = FadeTiming {
    hold_frames: HOLD_FRAMES,
    ramp: 0.090,
};

/// (b) Measured in the original, in the bar's opacity, from the first frame off the container
/// (f0): the mean per frame of the fade-outs of jobs `20261215-0608-cl_ql_fade` and
/// `20261215-0328-cl_fade_rec` (60 fps) and `20261215-0708-cl_ql_fade` (30 fps), fitted as for
/// [`SHOW_FADE`] on 1 minus the opacity. Fit: ramp 0.092 s (91.6 ms, rounded to 1 ms); residual
/// at most 0.096 at 60 fps (frame 2 of `0608`; the two 60 fps jobs differ from each other by up to
/// 0.10 per frame, `0608` falling slower than `0328`) and 0.053 at 30 fps (frame 2). With the
/// start frame free the fit prefers 2.37 and 81 ms, a better fit by 0.025 of squared error; the
/// model keeps the start at f2 as in [`SHOW_FADE`].
///
/// (c) Assumption, unmeasured: a crosshair that returns during a hide, or leaves during a show,
/// turns the ramp from the current opacity with no new hold; the original was captured only
/// through uninterrupted cycles.
pub(super) const HIDE_FADE: FadeTiming = FadeTiming {
    hold_frames: HOLD_FRAMES,
    ramp: 0.092,
};

/// The frame delta the fade integrates; a non-finite or negative one counts as none, as the sim's does.
fn frame_delta(dt: f32) -> f32 {
    if dt.is_finite() { dt.max(0.0) } else { 0.0 }
}

/// The quick-loot widget's text items, rebuilt only when the list's revision, its window or the
/// framebuffer size changes, and its quads. It keeps where the window of shown stacks starts, and
/// the layout of its frame also while no list shows. While the list fades out it keeps drawing
/// the list it last showed, at the fade's opacity; a list for another container replaces it at
/// once.
pub struct QuickContainerWidget {
    spec: QuickContainerSpec,
    ui: Arc<UiLayout>,
    shown: Option<Shown>,
    placed: Option<Placed>,
    fade: Fade,
    /// The items of `shown` at full opacity.
    laid_out: Vec<TextItem>,
    /// `laid_out` at `drawn_opacity`.
    items: Vec<TextItem>,
    drawn_opacity: f32,
    settle_on_next_update: bool,
}

impl QuickContainerWidget {
    pub fn new(spec: QuickContainerSpec, ui: Arc<UiLayout>) -> Self {
        Self {
            spec,
            ui,
            shown: None,
            placed: None,
            fade: Fade::new(SHOW_FADE, HIDE_FADE),
            laid_out: Vec::new(),
            items: Vec::new(),
            drawn_opacity: 0.0,
            settle_on_next_update: false,
        }
    }

    pub fn items(&self) -> &[TextItem] {
        &self.items
    }

    /// Forgets the size the frame was laid out for, so the next list is placed as the first one,
    /// and settles the fade on the next update. Called on every load (another worldspace or an
    /// interior entered). Assumption, unmeasured: that a load resets the frame; it is chosen so
    /// that a list never takes its place from a container of a world left behind. Crossing
    /// exterior cells keeps it.
    pub fn forget_placement(&mut self) {
        self.placed = None;
        self.settle_on_next_update = true;
    }

    /// Puts the fade at the sim's state of `shown` with no ramp, and drops the list drawn so far so
    /// the next list is laid out afresh. Returns whether the drawn items changed.
    /// (c) Assumption, unmeasured: a menu, a hidden HUD or a load snaps the fade to the sim's
    /// state rather than resuming the ramp it was in.
    pub fn settle(&mut self, shown: bool) -> bool {
        let had_contents = self.shown.is_some() || !self.items.is_empty();
        self.fade.settle(shown);
        self.shown = None;
        self.laid_out.clear();
        self.items.clear();
        self.drawn_opacity = self.fade.opacity();
        self.settle_on_next_update = false;
        had_contents
    }

    /// Shows `view` (or fades out the list last shown) on a framebuffer of `fb` pixels laid out
    /// by `layout`, `dt` seconds after the last call; true when the items or their opacity
    /// changed. `measure` reports how much room a text takes, which the hint row needs. Whether
    /// the list takes input is the sim's, which follows `view`, not the fade.
    pub fn update(
        &mut self,
        view: Option<QuickLootSnapshot<'_>>,
        dt: f32,
        fb: (u32, u32),
        layout: &Layout,
        tint: &UiTint,
        measure: impl FnMut(&TextItem) -> TextExtent,
    ) -> bool {
        let settled = self.settle_on_next_update && self.settle(view.is_some());
        self.fade.advance(view.is_some(), frame_delta(dt));
        let mut changed = match view {
            Some(view) => self.lay_out(&view, fb, layout, tint, measure),
            None if self.fade.is_gone() && self.shown.is_some() => {
                self.shown = None;
                self.laid_out.clear();
                true
            }
            None => false,
        };
        changed |= settled;
        let opacity = self.fade.opacity();
        if changed || (opacity - self.drawn_opacity).abs() > 0.0 {
            self.items.clone_from(&self.laid_out);
            for item in &mut self.items {
                item.fade(opacity);
            }
            self.drawn_opacity = opacity;
            changed = true;
        }
        changed
    }

    fn lay_out(
        &mut self,
        view: &QuickLootSnapshot<'_>,
        fb: (u32, u32),
        layout: &Layout,
        tint: &UiTint,
        measure: impl FnMut(&TextItem) -> TextExtent,
    ) -> bool {
        let previous_first = self.shown.map_or(0, |shown| shown.window.first);
        let placed_rows =
            self.spec
                .placement
                .rows_for(view.stacks.len(), view.container, self.placed.as_ref());
        if self
            .placed
            .as_ref()
            .is_none_or(|placed| placed.rows != placed_rows || placed.container != view.container)
        {
            self.placed = Some(Placed {
                rows: placed_rows,
                container: view.container.to_owned(),
                for_empty_list: view.stacks.is_empty(),
            });
        }
        let shown = Shown {
            revision: view.revision,
            fb,
            len: view.stacks.len(),
            selected: view.selected,
            window: Window::of(
                previous_first,
                view.selected,
                view.stacks.len(),
                self.spec.clips(),
            ),
            placed_rows,
            stealing: view.stealing,
        };
        if self.shown == Some(shown) {
            return false;
        }
        self.laid_out = self.spec.items(
            view,
            shown.window,
            placed_rows,
            &self.ui,
            layout,
            tint,
            measure,
        );
        self.shown = Some(shown);
        true
    }

    /// The brackets, the selection bar and the background of what `update` last showed.
    pub fn emit(&self, qb: &mut QuadBuilder, layout: &Layout, tint: &UiTint) {
        if let Some(shown) = &self.shown {
            self.spec.emit(
                shown.placed_rows,
                shown.len > 0,
                shown.window.stacks,
                shown.selected.wrapping_sub(shown.window.first),
                shown.stealing,
                self.fade.opacity(),
                qb,
                layout,
                tint,
            );
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::rendering::hud::quad::recorded_rects;
    use crate::sim::inventory::{InventoryCategory, InventoryItem, ItemDetails, ItemId};
    use crate::ui_layout::test_support::{
        FIXTURE_REGULAR_CLASS, assert_close, identity_color, instance, set_text_parts,
        synthesized_layout,
    };
    use serde_json::{Value, json};

    const HEADER_PATH: &str = "CenterGroup_mc/QuickContainerWidget_mc/ListHeaderAndBracket_mc/ContainerName_mc/textField_tf";
    const UPPER_PATH: &str = "CenterGroup_mc/QuickContainerWidget_mc/ListHeaderAndBracket_mc/BracketPairHolder_mc/UpperBracket_mc/@1";
    const LOWER_PATH: &str = "CenterGroup_mc/QuickContainerWidget_mc/ListHeaderAndBracket_mc/BracketPairHolder_mc/LowerBracket_mc/@1";
    const HOLDER_PATH: &str =
        "CenterGroup_mc/QuickContainerWidget_mc/ListHeaderAndBracket_mc/BracketPairHolder_mc";
    const BAR_PATH: &str = "CenterGroup_mc/QuickContainerWidget_mc/ButtonHintBar_mc";
    /// Where the fixture places the header box, the upper and lower bracket and the first row,
    /// and the rows' pitch.
    const HEADER_AT: (f64, f64) = (700.0, 100.0);
    const UPPER_Y: f32 = 130.0;
    const LOWER_Y: f32 = 300.0;
    const FIRST_ROW_Y: f64 = 140.0;
    const ROW_PITCH: f64 = 30.0;
    const CLIPS: usize = 5;
    const SELECTED_RGB: [u8; 3] = [0x10, 0x20, 0x30];
    const OTHER_RGB: [u8; 3] = [0xF0, 0xE0, 0xD0];
    const GREY_OUT: f32 = 0.25;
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

    fn row_clip_path(index: usize) -> String {
        format!("CenterGroup_mc/QuickContainerWidget_mc/ListItems_mc/ItemText{index}")
    }

    /// Rows whose selection bar is a 10x10 box scaled to 180x28 two pixels above and ten left of
    /// the row's name box; a header and two 200x4 bars standing in for the brackets; the hints
    /// "K", "L" and "M" labelled with two translate keys and a plain text.
    fn fixture() -> Arc<UiLayout> {
        Arc::new(fixture_with(json!({})))
    }

    /// The fixture's holder settings: the shaded background on, the holder's own brackets off.
    fn holder_settings() -> serde_json::Map<String, Value> {
        let setting = |name: &str| format!("{}.{name}", holder_prefix!());
        [
            ("BracketStyle=", json!("horizontal")),
            ("bShowBrackets=", json!(false)),
            ("bracketCornerLength=", json!(6)),
            ("bracketLineWidth=", json!(1.5)),
            ("bracketPaddingX=", json!(0)),
            ("bracketPaddingY=", json!(0)),
            ("bUseShadedBackground=", json!(true)),
            ("ShadedBackgroundMethod=", json!("Shader")),
            ("ShadedBackgroundType=", json!("normal")),
        ]
        .into_iter()
        .map(|(name, value)| (setting(name), json!({"values": [value]})))
        .collect()
    }

    fn holder_setting(name: &str, value: bool) -> Value {
        json!({"literals": {format!("{}.{name}", holder_prefix!()): {"values": [value]}}})
    }

    fn bar_setting(name: &str, value: bool) -> Value {
        json!({"literals": {format!("{}.{name}", bar_prefix!()): {"values": [value]}}})
    }

    /// The fixture with the sections of `changes` laid over it.
    fn fixture_with(changes: Value) -> UiLayout {
        let literal = |values: Value| json!({"values": values});
        let colour = |rgb: [u8; 3]| u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]]);
        let mut instances = serde_json::Map::new();
        instances.insert("CenterGroup_mc".into(), instance(1, "sprite", 640.0, 360.0));
        instances.insert(
            HEADER_PATH.into(),
            instance(10, "text", HEADER_AT.0, HEADER_AT.1),
        );
        instances.insert(
            UPPER_PATH.into(),
            instance(20, "shape", 690.0, f64::from(UPPER_Y)),
        );
        instances.insert(
            LOWER_PATH.into(),
            instance(20, "shape", 690.0, f64::from(LOWER_Y)),
        );
        instances.insert(
            HOLDER_PATH.into(),
            instance(1, "sprite", 690.0, f64::from(UPPER_Y)),
        );
        instances.insert(BAR_PATH.into(), instance(1, "sprite", 790.0, 330.0));
        for index in 0..CLIPS {
            let row = row_clip_path(index);
            instances.insert(row.clone(), instance(1, "sprite", 690.0, row_y(index)));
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
        let hint = "Shared.AS3.BSButtonHint";
        let mut literals = holder_settings();
        literals.extend(
            json!({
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
                "QuickContainerWidget.<init>#cuiNumClips+": literal(json!([1])),
                "QuickContainerWidget.<init>#PositionForListSize[]": literal(json!([1])),
                "QuickContainerWidget.<init>#new BSButtonHintData(0)":
                    literal(json!(["$FIXTURE_A", "$FIXTURE_B", "Extra"])),
                "QuickContainerWidget.<init>#new BSButtonHintData(1)": literal(json!(["K", "L", "M"])),
                format!("{}.bShowBrackets=", bar_prefix!()): literal(json!([false])),
                format!("{}.bUseShadedBackground=", bar_prefix!()): literal(json!([false])),
                format!("{hint}.GetExpectedFont#$1="): literal(json!(vec![FIXTURE_REGULAR_CLASS; 3])),
                format!("{hint}.get:PCKey#_buttonHintData.PCKey+"): literal(json!([")"])),
            })
            .as_object()
            .unwrap()
            .clone(),
        );
        let overlay = json!({
            "characters": {
                "10": text_character([-2.0, -2.0, 202.0, 28.0]),
                "11": text_character([-2.0, -2.0, 182.0, 28.0]),
                "20": filled_box(200.0, 4.0),
                "21": filled_box(10.0, 10.0),
            },
            "instances": instances,
            "constants": {
                "QuickContainerWidget.cuiNumClips": CLIPS,
                format!("{hint}.DISABLED_GREY_OUT_ALPHA"): GREY_OUT,
            },
            "literals": literals,
        });
        synthesized_layout(
            &[&KEYS, &meters::SET_TEXT],
            &[
                (MOVIE, set_text_parts()),
                (MOVIE, overlay),
                (MOVIE, changes),
            ],
        )
    }

    fn spec() -> QuickContainerSpec {
        QuickContainerSpec::resolve(&fixture()).expect("the fixture resolves")
    }

    /// The synthetic quick-loot spec, for the scene tests of the HUD.
    pub(in crate::rendering::hud) fn synthetic() -> QuickContainerSpec {
        spec()
    }

    pub(in crate::rendering::hud) fn stacks(named: &[(&str, u32)]) -> Vec<InventoryItem> {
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

    /// `count` stacks named "Part 0", "Part 1" and so on, one unit each.
    fn parts(count: usize) -> Vec<InventoryItem> {
        let names: Vec<String> = (0..count).map(|index| format!("Part {index}")).collect();
        let named: Vec<(&str, u32)> = names.iter().map(|name| (name.as_str(), 1)).collect();
        stacks(&named)
    }

    const CONTAINER: &str = "0C1F01:Test.esm";
    const OTHER_CONTAINER: &str = "0C1F02:Test.esm";

    pub(in crate::rendering::hud) fn view(stacks: &[InventoryItem]) -> QuickLootSnapshot<'_> {
        QuickLootSnapshot {
            container: CONTAINER,
            name: "Test Bin",
            stealing: false,
            stacks: stacks.iter().collect(),
            selected: 0,
            revision: 1,
        }
    }

    fn hud_layout(fb: (u32, u32)) -> Layout {
        Layout::for_stage(1280.0, 720.0, fb.0 as f32, fb.1 as f32)
    }

    /// Every character 10 stage pixels wide.
    fn fake_measure(item: &TextItem) -> TextExtent {
        TextExtent {
            left: 0.0,
            top: 0.0,
            width: item.text.chars().count() as f32 * 10.0 * item.map.scale,
            height: 0.0,
        }
    }

    /// The size the frame of a list `len` long is laid out for as the first list shown.
    fn first_placed(len: usize) -> usize {
        spec().placement.rows_for(len, CONTAINER, None)
    }

    /// The items of `view` as the first list shown, with its window after one that started at
    /// stack `previous_first`.
    fn items_of(
        view: &QuickLootSnapshot<'_>,
        previous_first: usize,
        fb: (u32, u32),
    ) -> Vec<TextItem> {
        let window = Window::of(previous_first, view.selected, view.stacks.len(), CLIPS);
        spec().items(
            view,
            window,
            first_placed(view.stacks.len()),
            &fixture(),
            &hud_layout(fb),
            &TINT,
            fake_measure,
        )
    }

    fn items_at(fb: (u32, u32), named: &[(&str, u32)]) -> Vec<TextItem> {
        items_of(&view(&stacks(named)), 0, fb)
    }

    fn texts(items: &[TextItem]) -> Vec<&str> {
        items.iter().map(|item| item.text.as_str()).collect()
    }

    /// The header and the row texts, without the hint row's two items per hint.
    fn list_texts(items: &[TextItem], hints: usize) -> Vec<&str> {
        texts(&items[..items.len() - 2 * hints])
    }

    #[test]
    fn a_row_shows_its_count_only_above_the_movies_threshold() {
        let items = items_at(
            (1280, 720),
            &[("Flux Gizmo", 3), ("Quill Sprocket", 2), ("Zeta Coil", 1)],
        );
        assert_eq!(
            list_texts(&items, 2),
            ["TEST BIN", "Flux Gizmo <3>", "Quill Sprocket", "Zeta Coil"]
        );
    }

    #[test]
    fn the_header_is_upper_case_and_the_rows_keep_their_case() {
        let items = items_at((1280, 720), &[("Flux gizmo", 1)]);
        assert_eq!(list_texts(&items, 2), ["TEST BIN", "Flux gizmo"]);
    }

    #[test]
    fn a_longer_list_shows_a_stack_fewer_and_the_marker_until_its_last_stack_shows() {
        let all = parts(7);
        let first = items_of(&view(&all), 0, (1280, 720));
        assert_eq!(
            list_texts(&first, 2)[1..],
            ["Part 0", "Part 1", "Part 2", "Part 3", MORE_STACKS]
        );
        let last_but_one = QuickLootSnapshot {
            selected: 5,
            ..view(&all)
        };
        let at_the_end = items_of(&last_but_one, 1, (1280, 720));
        assert_eq!(
            list_texts(&at_the_end, 2)[1..],
            ["Part 2", "Part 3", "Part 4", "Part 5", "Part 6"]
        );
    }

    #[test]
    fn a_list_as_long_as_the_clips_shows_every_stack_and_no_marker() {
        let all = parts(CLIPS);
        let items = items_of(&view(&all), 0, (1280, 720));
        assert_eq!(
            list_texts(&items, 2)[1..],
            ["Part 0", "Part 1", "Part 2", "Part 3", "Part 4"]
        );
    }

    #[test]
    fn the_marker_is_drawn_as_an_unselected_row_in_the_last_clip() {
        let all = parts(6);
        let items = items_of(&view(&all), 0, (1280, 720));
        let marker = &items[CLIPS];
        assert_eq!(marker.text, MORE_STACKS);
        let [r, g, b] = TINT.apply_to(OTHER_RGB);
        assert_eq!(marker.colour, [r, g, b, 255]);
        assert_close(
            marker.geometry.top,
            row_y(CLIPS - 1) as f32 - 2.0 + expected_shift(6),
        );
    }

    #[test]
    fn the_selected_row_is_drawn_in_its_colour_and_the_others_in_theirs() {
        let items = items_at(
            (1280, 720),
            &[("Flux Gizmo", 1), ("Quill Sprocket", 1), ("Zeta Coil", 1)],
        );
        let [r, g, b] = TINT.apply_to(SELECTED_RGB);
        assert_eq!(items[1].colour, [r, g, b, 255]);
        for item in &items[2..4] {
            let [r, g, b] = TINT.apply_to(OTHER_RGB);
            assert_eq!(item.colour, [r, g, b, 255], "{}", item.text);
        }
        assert!(items[1..4].iter().all(|item| item.shrink));
        assert!(!items[0].shrink);
    }

    #[test]
    fn the_selected_row_has_no_shadow_and_the_header_and_other_rows_keep_theirs() {
        let items = items_at(
            (1280, 720),
            &[("Flux Gizmo", 1), ("Quill Sprocket", 1), ("Zeta Coil", 1)],
        );
        assert!(items[1].shadow.is_none(), "{}", items[1].text);
        for item in [&items[0], &items[2], &items[3]] {
            assert!(item.shadow.is_some(), "{}", item.text);
        }
    }

    #[test]
    fn the_selection_is_coloured_in_its_row_of_the_window() {
        let all = parts(8);
        let selected = QuickLootSnapshot {
            selected: 6,
            ..view(&all)
        };
        let items = items_of(&selected, 2, (1280, 720));
        let [r, g, b] = TINT.apply_to(SELECTED_RGB);
        let coloured: Vec<&str> = items[1..=CLIPS]
            .iter()
            .filter(|item| item.colour == [r, g, b, 255])
            .map(|item| item.text.as_str())
            .collect();
        assert_eq!(coloured, ["Part 6"]);
    }

    /// Where the list's top sits for a first list `rows` long, by the placement rule: the authored
    /// full list moved down a pitch for each of the five clips left empty, an empty list counted
    /// as one row, and one stack, with no layout before it, as one row too.
    fn expected_shift(rows: usize) -> f32 {
        let laid_out_for = match rows {
            0 => 1,
            1 => FRESH_ONE_STACK_ROWS,
            more => more.min(CLIPS),
        };
        (ROW_PITCH as f32) * (CLIPS - laid_out_for) as f32
    }

    #[test]
    fn header_and_rows_sit_at_the_stage_centre_plus_their_offset_and_the_shift_at_any_size() {
        for fb in [(1280_u32, 720_u32), (3440, 1440)] {
            let items = items_at(fb, &[("Flux Gizmo", 1), ("Quill Sprocket", 1)]);
            let scale = hud_layout(fb).scale();
            let centre = (fb.0 as f32 / 2.0, fb.1 as f32 / 2.0);
            let shift = expected_shift(2);
            let origin = |item: &TextItem| {
                item.map
                    .point(item.geometry.content_left(), item.geometry.line_top())
            };
            let (x, y) = origin(&items[0]);
            assert_close(x, centre.0 + (HEADER_AT.0 as f32 - 640.0) * scale);
            assert_close(y, centre.1 + (HEADER_AT.1 as f32 + shift - 360.0) * scale);
            let (x, y) = origin(&items[2]);
            assert_close(x, centre.0 + (714.0 - 640.0) * scale);
            assert_close(y, centre.1 + (row_y(1) as f32 + shift - 360.0) * scale);
        }
    }

    #[test]
    fn the_list_is_placed_for_its_size_from_zero_rows_past_the_clips() {
        for rows in 0..=7 {
            let all = parts(rows);
            let shift = expected_shift(rows);
            let items = items_of(&view(&all), 0, (1280, 720));
            assert_close(items[0].geometry.top, HEADER_AT.1 as f32 - 2.0 + shift);
            let drawn = rects_of(rows, rows.min(CLIPS), 0, (1280, 720));
            let brackets: Vec<f32> = drawn
                .iter()
                .filter(|(rect, _)| (rect.h - 4.0).abs() < 1e-3)
                .map(|(rect, _)| rect.y)
                .collect();
            assert_eq!(brackets.len(), 2, "{rows} rows: {drawn:?}");
            assert_close(brackets[0], UPPER_Y + shift);
            assert_close(brackets[1], LOWER_Y);
        }
    }

    #[test]
    fn the_shaded_background_spans_from_the_moved_upper_to_the_lower_bracket_and_not_when_empty() {
        for rows in 1..=7 {
            let shift = expected_shift(rows);
            let (backdrop, colour) = rects_of(rows, rows.min(CLIPS), 0, (1280, 720))[0];
            assert_rect(
                backdrop,
                [
                    690.0,
                    UPPER_Y + shift,
                    200.0,
                    LOWER_Y + 4.0 - UPPER_Y - shift,
                ],
            );
            assert!((colour[3] - MESSAGE_LIST_LOOK.backdrop.alpha).abs() < 1e-6);
        }
        let empty = rects_of(0, 0, 0, (1280, 720));
        assert_eq!(empty.len(), 2, "the brackets only: {empty:?}");
        assert!(empty.iter().all(|(_, colour)| opaque_white(colour)));
    }

    #[test]
    fn a_placement_without_one_position_per_list_size_is_refused() {
        let error = QuickContainerSpec::resolve(&fixture_with(json!({"literals": {
            "QuickContainerWidget.<init>#cuiNumClips+": {"values": [2]},
        }})))
        .unwrap_err();
        assert!(error.to_string().contains("cuiNumClips+"), "{error}");
    }

    #[test]
    fn row_clips_not_evenly_spaced_are_refused() {
        let error = QuickContainerSpec::resolve(&fixture_with(json!({"instances": {
            row_clip_path(3): instance(1, "sprite", 690.0, row_y(3) + 1.0),
        }})))
        .unwrap_err();
        assert!(error.to_string().contains("evenly spaced"), "{error}");
    }

    /// The window of a list of 12 as the original was scrolled: down from the first stack to the
    /// seventh, then up two.
    #[test]
    fn the_window_moves_only_once_the_selection_passes_the_fourth_clip_or_the_window_top() {
        let more = |first| Window {
            first,
            stacks: CLIPS - 1,
            more: true,
        };
        let mut first = 0;
        for (selected, expected_first) in [
            (0, 0),
            (1, 0),
            (2, 0),
            (3, 0),
            (4, 1),
            (5, 2),
            (6, 3),
            (5, 3),
            (4, 3),
        ] {
            let window = Window::of(first, selected, 12, CLIPS);
            assert_eq!(window, more(expected_first), "stack {selected} selected");
            first = window.first;
        }
    }

    #[test]
    fn at_the_end_of_a_long_list_the_last_clip_shows_the_last_stack_and_the_selection_reaches_it() {
        let whole = |first| Window {
            first,
            stacks: CLIPS,
            more: false,
        };
        assert!(
            Window::of(5, 9, 12, CLIPS).more,
            "one stack below the window"
        );
        assert_eq!(Window::of(6, 10, 12, CLIPS), whole(7));
        assert_eq!(Window::of(7, 11, 12, CLIPS), whole(7));
        assert_eq!(
            Window::of(7, 8, 12, CLIPS),
            whole(7),
            "up inside the window"
        );
        assert_eq!(
            Window::of(7, 6, 12, CLIPS),
            Window {
                first: 6,
                stacks: CLIPS - 1,
                more: true
            }
        );
    }

    #[test]
    fn the_window_never_reaches_past_a_list_that_got_shorter() {
        assert_eq!(Window::of(7, 6, 8, CLIPS).first, 3);
        assert_eq!(
            Window::of(3, 2, 3, CLIPS),
            Window {
                first: 0,
                stacks: 3,
                more: false
            }
        );
        assert_eq!(
            Window::of(4, 0, 0, CLIPS),
            Window {
                first: 0,
                stacks: 0,
                more: false
            }
        );
    }

    #[test]
    fn take_shows_greyed_out_for_an_empty_list_transfer_always_and_the_special_action_never() {
        use HintState::{Disabled, Enabled, Hidden};
        assert_eq!(hint_states(true), [Enabled, Enabled, Hidden]);
        assert_eq!(hint_states(false), [Disabled, Enabled, Hidden]);
    }

    fn hint_items(items: &[TextItem]) -> Vec<(&str, u8)> {
        items[items.len() - 4..]
            .iter()
            .map(|item| (item.text.as_str(), item.colour[3]))
            .collect()
    }

    /// The labels are translate keys, shown as the table writes them.
    #[test]
    fn the_hint_row_shows_take_and_transfer_and_greys_out_take_for_an_empty_list() {
        let full = items_at((1280, 720), &[("Flux Gizmo", 1)]);
        assert_eq!(
            hint_items(&full),
            [
                ("K)", 255),
                ("Fixture alpha", 255),
                ("L)", 255),
                ("Fixture beta", 255)
            ]
        );
        let empty = items_at((1280, 720), &[]);
        let grey = (255.0 * GREY_OUT).round() as u8;
        assert_eq!(
            hint_items(&empty),
            [
                ("K)", grey),
                ("Fixture alpha", grey),
                ("L)", 255),
                ("Fixture beta", 255)
            ]
        );
        assert_eq!(texts(&empty).len(), 1 + 4, "the header and the hints");
    }

    #[test]
    fn the_hint_row_stays_on_its_bar_whatever_the_list_size() {
        let tops = |rows: usize| {
            let all = parts(rows);
            let items = items_of(&view(&all), 0, (1280, 720));
            items[items.len() - 4..]
                .iter()
                .map(|item| item.geometry.top)
                .collect::<Vec<f32>>()
        };
        assert_eq!(tops(0), tops(5));
        assert_eq!(tops(2), tops(7));
    }

    #[test]
    fn a_hint_bar_with_its_own_brackets_or_background_is_refused() {
        for setting in ["bShowBrackets=", "bUseShadedBackground="] {
            let error =
                QuickContainerSpec::resolve(&fixture_with(bar_setting(setting, true))).unwrap_err();
            assert!(error.to_string().contains(setting), "{error}");
        }
    }

    fn stealing_view(stacks: &[InventoryItem]) -> QuickLootSnapshot<'_> {
        QuickLootSnapshot {
            stealing: true,
            ..view(stacks)
        }
    }

    #[test]
    fn a_stolen_from_list_reads_the_steal_hint_and_keeps_the_transfer_hint_and_the_header() {
        let all = parts(2);
        let items = items_of(&stealing_view(&all), 0, (1280, 720));

        assert_eq!(list_texts(&items, 2)[0], "TEST BIN");
        assert_eq!(
            hint_items(&items),
            [
                ("K)", 255),
                ("Fixture steal", 255),
                ("L)", 255),
                ("Fixture beta", 255)
            ]
        );
    }

    #[test]
    fn a_stolen_from_list_draws_its_unselected_rows_in_the_warning_colour_and_the_selected_one_as_ever()
     {
        let all = parts(3);
        let items = items_of(&stealing_view(&all), 0, (1280, 720));

        let [r, g, b] = TINT.apply_to(SELECTED_RGB);
        assert_eq!(items[1].colour, [r, g, b, 255]);
        let [wr, wg, wb] = WARNING_RGB;
        for item in &items[2..4] {
            assert_eq!(item.colour, [wr, wg, wb, 255], "{}", item.text);
        }
    }

    #[test]
    fn a_stolen_from_lists_marker_row_takes_the_warning_colour_and_the_header_stays_in_the_tint() {
        let all = parts(6);
        let items = items_of(&stealing_view(&all), 0, (1280, 720));
        let ordinary = items_of(&view(&all), 0, (1280, 720));

        assert_eq!(items[CLIPS].text, MORE_STACKS);
        let [wr, wg, wb] = WARNING_RGB;
        assert_eq!(items[CLIPS].colour, [wr, wg, wb, 255]);
        assert_eq!(items[0].colour, ordinary[0].colour);
    }

    #[test]
    fn a_stolen_from_lists_bar_is_the_untinted_warning_colour_and_the_brackets_stay() {
        let spec = spec();
        let ordinary = rects_with(&spec, 5, 5, 0, (1280, 720));
        let stolen = rects_stealing(&spec, 5, 5, 0, true, (1280, 720));

        assert_eq!(stolen.len(), ordinary.len());
        let [r, g, b] = warning_linear();
        assert_eq!(stolen[3].1, [r, g, b, 1.0]);
        assert_eq!(stolen[..3], ordinary[..3]);
    }

    fn rects_of(
        len: usize,
        slots: usize,
        selected: usize,
        fb: (u32, u32),
    ) -> Vec<(PxRect, [f32; 4])> {
        rects_with(&spec(), len, slots, selected, fb)
    }

    /// The quads of a first list `len` long.
    fn rects_with(
        spec: &QuickContainerSpec,
        len: usize,
        slots: usize,
        selected: usize,
        fb: (u32, u32),
    ) -> Vec<(PxRect, [f32; 4])> {
        rects_stealing(spec, len, slots, selected, false, fb)
    }

    fn rects_stealing(
        spec: &QuickContainerSpec,
        len: usize,
        slots: usize,
        selected: usize,
        stealing: bool,
        fb: (u32, u32),
    ) -> Vec<(PxRect, [f32; 4])> {
        let mut verts = Vec::new();
        let mut qb = QuadBuilder::new(&mut verts, fb.0 as f32, fb.1 as f32, 0.0, [0.0; 4]);
        let placed = spec.placement.rows_for(len, CONTAINER, None);
        spec.emit(
            placed,
            len > 0,
            slots,
            selected,
            stealing,
            1.0,
            &mut qb,
            &hud_layout(fb),
            &TINT,
        );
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

    fn opaque_white(colour: &[f32; 4]) -> bool {
        colour.iter().all(|channel| (channel - 1.0).abs() < 1e-6)
    }

    #[test]
    fn the_bracket_art_the_selected_rows_bar_and_the_shaded_background_are_drawn() {
        let rects = rects_of(5, 5, 0, (1280, 720));
        assert_eq!(rects.len(), 4);
        assert_rect(rects[1].0, [690.0, UPPER_Y, 200.0, 4.0]);
        assert_rect(rects[2].0, [690.0, LOWER_Y, 200.0, 4.0]);
        assert_rect(rects[3].0, [704.0, row_y(0) as f32 - 2.0, 180.0, 28.0]);
        assert!(rects[1..].iter().all(|(_, colour)| opaque_white(colour)));
    }

    #[test]
    fn the_shaded_background_follows_its_setting() {
        let spec = QuickContainerSpec::resolve(&fixture_with(holder_setting(
            "bUseShadedBackground=",
            false,
        )))
        .unwrap();

        let rects = rects_with(&spec, 3, 3, 0, (1280, 720));

        assert_eq!(rects.len(), 3);
        assert!(rects.iter().all(|(_, colour)| opaque_white(colour)));
    }

    #[test]
    fn the_holders_own_brackets_are_drawn_only_when_the_movie_enables_them() {
        let spec =
            QuickContainerSpec::resolve(&fixture_with(holder_setting("bShowBrackets=", true)))
                .unwrap();

        let rects = rects_with(&spec, 5, 5, 0, (1280, 720));

        assert_eq!(rects.len(), 4 + 6, "two bars and four hooks more");
        let left_bar = rects[4].0;
        assert_rect(left_bar, [690.0, UPPER_Y, 1.5, 174.0]);
    }

    #[test]
    fn the_movies_row_count_limits_the_rows() {
        let three = QuickContainerSpec::resolve(&fixture_with(
            json!({"constants": {"QuickContainerWidget.cuiNumClips": 3}}),
        ))
        .unwrap();
        assert_eq!(three.rows.len(), 3);

        let error = QuickContainerSpec::resolve(&fixture_with(
            json!({"constants": {"QuickContainerWidget.cuiNumClips": 6}}),
        ))
        .unwrap_err();
        assert!(error.to_string().contains("cuiNumClips"), "{error}");
    }

    #[test]
    fn a_selection_bar_scaled_to_nothing_is_refused() {
        let indicator = "CenterGroup_mc/QuickContainerWidget_mc/ListItems_mc/ItemText0/SelectionIndicator_mc/@1";
        let error = QuickContainerSpec::resolve(&fixture_with(json!({
            "instances": {indicator: scaled(21, 0.0, 2.8, 704.0, row_y(0) - 2.0)},
        })))
        .unwrap_err();
        assert!(error.to_string().contains("scaled to nothing"), "{error}");
    }

    #[test]
    fn the_bar_follows_the_selection_and_scales_with_the_framebuffer() {
        let rects = rects_of(5, 5, 1, (2560, 1440));
        assert_eq!(rects.len(), 4);
        assert_rect(
            rects[3].0,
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

    /// A step long enough to finish any fade after the hold, so a test that is not about the fade
    /// sees the list at full opacity after one call and gone after one call without a view.
    const SETTLED: f32 = 10.0;

    fn widget() -> QuickContainerWidget {
        QuickContainerWidget::new(spec(), fixture())
    }

    /// Runs the hold frames and then one settling step; true when any of them changed the items
    /// or their opacity.
    fn update(widget: &mut QuickContainerWidget, view: Option<QuickLootSnapshot<'_>>) -> bool {
        let mut run = |view, dt| {
            widget.update(
                view,
                dt,
                (1280, 720),
                &hud_layout((1280, 720)),
                &TINT,
                fake_measure,
            )
        };
        let mut changed = false;
        for _ in 0..HOLD_FRAMES {
            changed |= run(view.clone(), 0.0);
        }
        changed | run(view, SETTLED)
    }

    #[test]
    fn items_are_rebuilt_only_when_the_revision_or_the_framebuffer_changes() {
        let mut widget = widget();
        let layout = hud_layout((1280, 720));
        let full = stacks(&[("Flux Gizmo", 3)]);
        assert!(!update(&mut widget, None));
        assert!(update(&mut widget, Some(view(&full))));
        assert!(!update(&mut widget, Some(view(&full))));
        assert!(widget.update(
            Some(view(&full)),
            SETTLED,
            (2560, 1440),
            &layout,
            &TINT,
            fake_measure
        ));
        let taken = QuickLootSnapshot {
            revision: 2,
            ..view(&[])
        };
        assert!(widget.update(
            Some(taken),
            SETTLED,
            (2560, 1440),
            &layout,
            &TINT,
            fake_measure
        ));
        assert_eq!(list_texts(widget.items(), 2), ["TEST BIN"]);
        for _ in 0..HOLD_FRAMES {
            widget.update(None, 0.0, (2560, 1440), &layout, &TINT, fake_measure);
        }
        assert!(widget.update(None, SETTLED, (2560, 1440), &layout, &TINT, fake_measure));
        assert_eq!(widget.items(), []);
    }

    /// The most opaque quad the widget emits, which is its backdrop.
    fn backdrop_alpha(widget: &QuickContainerWidget) -> f32 {
        let mut verts = Vec::new();
        let mut qb = QuadBuilder::new(&mut verts, 1280.0, 720.0, 0.0, [0.0; 4]);
        widget.emit(&mut qb, &hud_layout((1280, 720)), &TINT);
        qb.finish();
        recorded_rects(&verts, (1280.0, 720.0))
            .iter()
            .map(|(_, colour)| colour[3])
            .fold(0.0, f32::max)
    }

    /// The header's alpha and the backdrop's alpha of `view` at full opacity.
    fn at_full(view: &QuickLootSnapshot<'_>) -> (u8, f32) {
        let mut widget = widget();
        update(&mut widget, Some(view.clone()));
        (widget.items()[0].colour[3], backdrop_alpha(&widget))
    }

    /// The header's alpha and the backdrop's alpha as fractions of their full values.
    fn drawn_opacity(
        widget: &QuickContainerWidget,
        (full_header, full_backdrop): (u8, f32),
    ) -> (f32, f32) {
        (
            f32::from(widget.items()[0].colour[3]) / f32::from(full_header),
            backdrop_alpha(widget) / full_backdrop,
        )
    }

    fn step(widget: &mut QuickContainerWidget, view: Option<QuickLootSnapshot<'_>>, dt: f32) {
        widget.update(
            view,
            dt,
            (1280, 720),
            &hud_layout((1280, 720)),
            &TINT,
            fake_measure,
        );
    }

    /// Steps through the hold with no time passing and then one frame of `ramp_fraction` of
    /// `ramp`, from a settled fade.
    fn step_into_ramp(
        widget: &mut QuickContainerWidget,
        view: Option<QuickLootSnapshot<'_>>,
        ramp: f32,
        ramp_fraction: f32,
    ) {
        for _ in 0..HOLD_FRAMES {
            step(widget, view.clone(), 0.0);
        }
        step(widget, view, ramp * ramp_fraction);
    }

    /// The text's and the quads' opacity after each of `frames` frames of `dt` seconds; a list that
    /// is gone counts as 0.
    fn sampled_opacity(
        widget: &mut QuickContainerWidget,
        view: &QuickLootSnapshot<'_>,
        shown: bool,
        dt: f32,
        frames: usize,
    ) -> Vec<(f32, f32)> {
        let full_look = at_full(view);
        (0..frames)
            .map(|_| {
                step(widget, shown.then(|| view.clone()), dt);
                if widget.items().is_empty() {
                    (0.0, 0.0)
                } else {
                    drawn_opacity(widget, full_look)
                }
            })
            .collect()
    }

    #[test]
    fn a_list_holds_its_old_opacity_for_exactly_two_frames_at_any_frame_length() {
        let full = stacks(&[("Flux Gizmo", 3)]);
        let full_look = at_full(&view(&full));
        for dt in [0.0, 0.001, 1.0 / 60.0, 1.0 / 30.0, 1.0, SETTLED] {
            let mut showing = widget();
            for frame in 0..HOLD_FRAMES {
                step(&mut showing, Some(view(&full)), dt);
                assert_eq!(
                    drawn_opacity(&showing, full_look),
                    (0.0, 0.0),
                    "show, dt {dt}, frame {frame}"
                );
            }
            step(&mut showing, Some(view(&full)), SHOW_FADE.ramp * 0.25);
            let (text, quads) = drawn_opacity(&showing, full_look);
            assert!((text - 0.25).abs() < 0.01, "show, dt {dt}: text {text}");
            assert!((quads - 0.25).abs() < 0.01, "show, dt {dt}: quads {quads}");

            let mut hiding = widget();
            update(&mut hiding, Some(view(&full)));
            for frame in 0..HOLD_FRAMES {
                step(&mut hiding, None, dt);
                assert_eq!(
                    drawn_opacity(&hiding, full_look),
                    (1.0, 1.0),
                    "hide, dt {dt}, frame {frame}"
                );
            }
            step(&mut hiding, None, HIDE_FADE.ramp * 0.25);
            let (text, quads) = drawn_opacity(&hiding, full_look);
            assert!((text - 0.75).abs() < 0.01, "hide, dt {dt}: text {text}");
            assert!((quads - 0.75).abs() < 0.01, "hide, dt {dt}: quads {quads}");
        }
    }

    /// (b) The per-frame means of the original's bar opacity from the first frame after the aim
    /// changed, with the frame interval of the job and the largest residual of the fit plus 0.005
    /// as the tolerance: `(dt, means, tolerance)`. Jobs `20261215-0608-cl_ql_fade` (60 fps),
    /// `20261215-0328-cl_fade_rec` (60 fps, hide only) and `20261215-0708-cl_ql_fade` (30 fps).
    const MEASURED_SHOW: [(f32, &[f32], f32); 2] = [
        (
            0.0171,
            &[0.0, 0.0, 0.18, 0.40, 0.5775, 0.7575, 0.9225, 1.0],
            0.033,
        ),
        (0.0332, &[0.0, 0.0, 0.365, 0.745, 1.0, 1.0, 1.0], 0.012),
    ];
    const MEASURED_HIDE: [(f32, &[f32], f32); 3] = [
        (
            0.0171,
            &[1.0, 1.0, 0.91, 0.71, 0.51, 0.30, 0.03, 0.0],
            0.101,
        ),
        (
            1.0 / 60.0,
            &[1.0, 1.0, 0.9075, 0.6775, 0.44, 0.1975, 0.0, 0.0],
            0.101,
        ),
        (0.0332, &[1.0, 1.0, 0.6925, 0.2775, 0.0125, 0.0, 0.0], 0.058),
    ];

    #[test]
    fn the_fade_in_follows_the_measured_frames_at_60_and_30_fps() {
        let full = stacks(&[("Flux Gizmo", 3)]);
        for (dt, means, tolerance) in MEASURED_SHOW {
            let sampled = sampled_opacity(&mut widget(), &view(&full), true, dt, means.len());
            for (frame, ((text, quads), mean)) in sampled.iter().zip(means).enumerate() {
                assert!(
                    (text - mean).abs() <= tolerance && (quads - mean).abs() <= tolerance,
                    "dt {dt}, frame {frame}: text {text}, quads {quads}, measured {mean}"
                );
            }
        }
    }

    #[test]
    fn the_fade_out_follows_the_measured_frames_at_60_and_30_fps_and_then_the_list_is_gone() {
        let full = stacks(&[("Flux Gizmo", 3)]);
        for (dt, means, tolerance) in MEASURED_HIDE {
            let mut widget = widget();
            update(&mut widget, Some(view(&full)));
            let sampled = sampled_opacity(&mut widget, &view(&full), false, dt, means.len());
            for (frame, ((text, quads), mean)) in sampled.iter().zip(means).enumerate() {
                assert!(
                    (text - mean).abs() <= tolerance && (quads - mean).abs() <= tolerance,
                    "dt {dt}, frame {frame}: text {text}, quads {quads}, measured {mean}"
                );
            }
            step(&mut widget, None, dt);
            assert_eq!(widget.items(), [], "dt {dt}: gone once faded out");
        }
    }

    /// The index of the first frame whose opacity differs from the first, counted from f0, the
    /// frame that draws the new aim (the engine's latency from pick to draw is zero frames).
    #[test]
    fn the_opacity_first_changes_on_the_third_frame_counted_from_the_aim_change_frame() {
        let full = stacks(&[("Flux Gizmo", 3)]);
        let first_change = |widget: &mut QuickContainerWidget, shown: bool| {
            let sampled = sampled_opacity(widget, &view(&full), shown, 1.0 / 60.0, 6);
            sampled.iter().position(|opacity| *opacity != sampled[0])
        };
        assert_eq!(first_change(&mut widget(), true), Some(2), "show");
        let mut hiding = widget();
        update(&mut hiding, Some(view(&full)));
        assert_eq!(first_change(&mut hiding, false), Some(2), "hide");
    }

    #[test]
    fn a_return_during_a_hide_ramps_back_up_from_the_current_opacity_with_no_new_hold() {
        let full = stacks(&[("Flux Gizmo", 3)]);
        let full_look = at_full(&view(&full));
        let mut widget = widget();
        update(&mut widget, Some(view(&full)));
        step_into_ramp(&mut widget, None, HIDE_FADE.ramp, 0.5);
        let (low, _) = drawn_opacity(&widget, full_look);
        assert!((low - 0.5).abs() < 0.01, "{low}");
        step(&mut widget, Some(view(&full)), SHOW_FADE.ramp * 0.25);
        let (back, quads) = drawn_opacity(&widget, full_look);
        assert!((back - 0.75).abs() < 0.01, "text {back}");
        assert!((quads - 0.75).abs() < 0.01, "quads {quads}");
    }

    #[test]
    fn a_leave_during_a_show_ramps_down_from_the_current_opacity_with_no_new_hold() {
        let full = stacks(&[("Flux Gizmo", 3)]);
        let full_look = at_full(&view(&full));
        let mut widget = widget();
        step_into_ramp(&mut widget, Some(view(&full)), SHOW_FADE.ramp, 0.5);
        step(&mut widget, None, HIDE_FADE.ramp * 0.25);
        let (text, _) = drawn_opacity(&widget, full_look);
        assert!((text - 0.25).abs() < 0.01, "{text}");
    }

    /// (c) Assumption, unmeasured: a load settles the fade at the sim's state, with no ramp.
    #[test]
    fn a_load_settles_the_fade_at_the_sims_state_with_no_ramp() {
        let full = stacks(&[("Flux Gizmo", 3)]);
        let full_look = at_full(&view(&full));
        let mut widget = widget();
        update(&mut widget, Some(view(&full)));
        step_into_ramp(&mut widget, None, HIDE_FADE.ramp, 0.5);
        widget.forget_placement();
        step(&mut widget, None, 0.0);
        assert_eq!(widget.items(), [], "the stale list is dropped at once");

        let mut showing = self::widget();
        step_into_ramp(&mut showing, Some(view(&full)), SHOW_FADE.ramp, 0.5);
        showing.forget_placement();
        step(&mut showing, Some(view(&full)), 0.0);
        assert_eq!(drawn_opacity(&showing, full_look), (1.0, 1.0));
    }

    #[test]
    fn a_non_finite_or_negative_frame_delta_counts_as_none_but_still_as_a_frame() {
        let full = stacks(&[("Flux Gizmo", 3)]);
        let full_look = at_full(&view(&full));
        let mut widget = widget();
        step(&mut widget, Some(view(&full)), -1.0);
        step(&mut widget, Some(view(&full)), f32::NAN);
        assert_eq!(drawn_opacity(&widget, full_look), (0.0, 0.0), "both held");
        step(&mut widget, Some(view(&full)), SHOW_FADE.ramp * 0.5);
        let (text, quads) = drawn_opacity(&widget, full_look);
        assert!((text - 0.5).abs() < 0.01, "text {text}");
        assert!((quads - 0.5).abs() < 0.01, "quads {quads}");
        let before = drawn_opacity(&widget, full_look);
        for dt in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0] {
            step(&mut widget, Some(view(&full)), dt);
            assert_eq!(drawn_opacity(&widget, full_look), before, "dt {dt}");
        }
    }

    /// (c) Assumption, unmeasured: a container switch during a fade keeps the fade's current
    /// opacity with no new hold, as a reversal does; the original was not captured across a switch.
    #[test]
    fn the_contents_switch_to_a_new_container_at_once_while_the_fade_goes_on() {
        let first = stacks(&[("Flux Gizmo", 3)]);
        let second = stacks(&[("Other Thing", 1)]);
        let mut widget = widget();
        update(&mut widget, Some(view(&first)));
        step_into_ramp(&mut widget, None, HIDE_FADE.ramp, 0.5);
        assert!(list_texts(widget.items(), 2).contains(&"Flux Gizmo <3>"));
        let other = QuickLootSnapshot {
            revision: 2,
            ..view(&second)
        };
        step(&mut widget, Some(other.clone()), 0.0);
        let texts = list_texts(widget.items(), 2);
        assert!(texts.contains(&"Other Thing"), "{texts:?}");
        assert!(!texts.contains(&"Flux Gizmo <3>"), "{texts:?}");
        let (text, quads) = drawn_opacity(&widget, at_full(&other));
        assert!((text - 0.5).abs() < 0.01, "text {text}");
        assert!((quads - 0.5).abs() < 0.01, "quads {quads}");
    }

    #[test]
    fn the_widgets_window_follows_the_selection_down_and_back_up_with_its_bar_on_the_selected_row()
    {
        let mut widget = widget();
        let all = parts(12);
        let at = |selected: usize, revision: u64| QuickLootSnapshot {
            selected,
            revision,
            ..view(&all)
        };
        let shown_rows = |widget: &QuickContainerWidget| -> Vec<String> {
            list_texts(widget.items(), 2)[1..]
                .iter()
                .map(|text| (*text).to_owned())
                .collect()
        };
        let bar_top = |widget: &QuickContainerWidget| {
            let mut verts = Vec::new();
            let mut qb = QuadBuilder::new(&mut verts, 1280.0, 720.0, 0.0, [0.0; 4]);
            widget.emit(&mut qb, &hud_layout((1280, 720)), &TINT);
            qb.finish();
            let bars: Vec<f32> = recorded_rects(&verts, (1280.0, 720.0))
                .iter()
                .filter(|(rect, _)| (rect.h - 28.0).abs() < 1e-3)
                .map(|(rect, _)| rect.y)
                .collect();
            assert_eq!(bars.len(), 1, "one selection bar: {bars:?}");
            bars[0]
        };
        let slot_top = |slot: usize| row_y(slot) as f32 - 2.0 + expected_shift(12);

        update(&mut widget, Some(at(0, 1)));
        assert_eq!(
            shown_rows(&widget),
            ["Part 0", "Part 1", "Part 2", "Part 3", MORE_STACKS]
        );
        update(&mut widget, Some(at(6, 2)));
        assert_eq!(
            shown_rows(&widget),
            ["Part 3", "Part 4", "Part 5", "Part 6", MORE_STACKS]
        );
        assert_close(bar_top(&widget), slot_top(3));
        update(&mut widget, Some(at(4, 3)));
        assert_eq!(shown_rows(&widget)[0], "Part 3", "the window stays");
        assert_close(bar_top(&widget), slot_top(1));
        update(&mut widget, Some(at(2, 4)));
        assert_eq!(shown_rows(&widget)[0], "Part 2");
        assert_close(bar_top(&widget), slot_top(0));
    }

    /// How far below the authored header the widget's header sits.
    fn header_shift(widget: &QuickContainerWidget) -> f32 {
        widget.items()[0].geometry.top - (HEADER_AT.1 as f32 - 2.0)
    }

    /// Shows `stacks` of `container` as list `revision` and returns the header's shift.
    fn shift_for(
        widget: &mut QuickContainerWidget,
        container: &str,
        stacks: &[InventoryItem],
        revision: u64,
    ) -> f32 {
        update(
            widget,
            Some(QuickLootSnapshot {
                container,
                revision,
                ..view(stacks)
            }),
        );
        header_shift(widget)
    }

    /// The header's shift for the frame laid out for `rows`.
    fn shift_of_rows(rows: usize) -> f32 {
        ROW_PITCH as f32 * (CLIPS - rows) as f32
    }

    #[test]
    fn one_stack_after_a_list_of_four_keeps_the_four_row_place() {
        let mut widget = widget();
        shift_for(&mut widget, CONTAINER, &parts(4), 1);
        update(&mut widget, None);

        assert_close(
            shift_for(&mut widget, CONTAINER, &parts(1), 2),
            shift_of_rows(4),
        );
    }

    #[test]
    fn one_stack_left_by_a_take_from_two_keeps_the_two_row_place() {
        let mut widget = widget();
        shift_for(&mut widget, CONTAINER, &parts(2), 1);

        assert_close(
            shift_for(&mut widget, CONTAINER, &parts(1), 2),
            shift_of_rows(2),
        );
    }

    #[test]
    fn one_stack_in_a_container_first_shown_empty_takes_the_two_row_place() {
        let mut widget = widget();
        assert_close(shift_for(&mut widget, CONTAINER, &[], 1), shift_of_rows(1));

        assert_close(
            shift_for(&mut widget, CONTAINER, &parts(1), 2),
            shift_of_rows(ONE_STACK_AFTER_EMPTY_ROWS),
        );
    }

    #[test]
    fn a_first_list_of_one_stack_takes_the_one_row_place() {
        let mut widget = widget();

        assert_close(
            shift_for(&mut widget, CONTAINER, &parts(1), 1),
            shift_of_rows(FRESH_ONE_STACK_ROWS),
        );
    }

    #[test]
    fn a_list_of_one_stack_keeps_the_place_of_a_first_list_of_one_stack_or_of_five_rows() {
        for (before, rows) in [(1, 1), (3, 3), (5, 5)] {
            let mut widget = widget();
            shift_for(&mut widget, CONTAINER, &parts(before), 1);
            update(&mut widget, None);

            assert_close(
                shift_for(&mut widget, CONTAINER, &parts(1), 2),
                shift_of_rows(rows),
            );
        }
    }

    #[test]
    fn an_emptied_list_shown_as_one_stack_after_looking_away_and_back_keeps_its_place() {
        let mut widget = widget();
        shift_for(&mut widget, CONTAINER, &parts(3), 1);
        shift_for(&mut widget, CONTAINER, &[], 2);
        update(&mut widget, None);
        assert_close(shift_for(&mut widget, CONTAINER, &[], 3), shift_of_rows(3));
        update(&mut widget, None);

        assert_close(
            shift_for(&mut widget, CONTAINER, &parts(1), 4),
            shift_of_rows(3),
        );
    }

    #[test]
    fn a_list_emptied_while_looked_into_keeps_its_place() {
        let mut widget = widget();
        shift_for(&mut widget, CONTAINER, &parts(3), 1);

        assert_close(shift_for(&mut widget, CONTAINER, &[], 2), shift_of_rows(3));
    }

    #[test]
    fn an_empty_container_aimed_at_anew_takes_the_one_row_place() {
        let mut widget = widget();
        shift_for(&mut widget, CONTAINER, &parts(3), 1);
        update(&mut widget, None);

        assert_close(
            shift_for(&mut widget, OTHER_CONTAINER, &[], 2),
            shift_of_rows(1),
        );
    }

    #[test]
    fn one_stack_of_another_container_lays_the_frame_out_fresh_at_one_row() {
        let mut widget = widget();
        shift_for(&mut widget, CONTAINER, &parts(5), 1);
        update(&mut widget, None);

        assert_close(
            shift_for(&mut widget, OTHER_CONTAINER, &parts(1), 2),
            shift_of_rows(FRESH_ONE_STACK_ROWS),
        );
    }

    #[test]
    fn one_stack_of_another_container_lays_out_fresh_also_after_an_empty_list() {
        let mut widget = widget();
        shift_for(&mut widget, CONTAINER, &parts(5), 1);
        shift_for(&mut widget, OTHER_CONTAINER, &[], 2);

        assert_close(
            shift_for(&mut widget, CONTAINER, &parts(1), 3),
            shift_of_rows(FRESH_ONE_STACK_ROWS),
        );
    }

    #[test]
    fn one_stack_of_the_same_container_keeps_its_rows_after_looking_away() {
        let mut widget = widget();
        shift_for(&mut widget, CONTAINER, &parts(5), 1);
        update(&mut widget, None);
        update(&mut widget, None);

        assert_close(
            shift_for(&mut widget, CONTAINER, &parts(1), 2),
            shift_of_rows(5),
        );
    }

    #[test]
    fn after_a_load_one_stack_is_placed_as_a_first_list_and_an_empty_one_as_another_container() {
        let mut widget = widget();
        shift_for(&mut widget, CONTAINER, &parts(4), 1);
        update(&mut widget, None);

        widget.forget_placement();

        assert_close(
            shift_for(&mut widget, CONTAINER, &parts(1), 2),
            shift_of_rows(FRESH_ONE_STACK_ROWS),
        );
        update(&mut widget, None);
        widget.forget_placement();
        assert_close(shift_for(&mut widget, CONTAINER, &[], 3), shift_of_rows(1));
    }

    /// The installed movie resolves, and the placement it gives matches the original at 1280 x 720
    /// stage pixels (measured): the upper bracket line at y 342.4 for an empty container aimed at
    /// anew and for the first list of one stack after a load, 312.0 for 2 stacks, 281.6 to 282.4 for 3, 252.0 for 4 and 221.6 to 222.4 for 5 and
    /// more, the lower bracket line at 376.0 for every size; the ink sits within a stage pixel of
    /// the shape's edge.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_installed_movie_resolves_the_quick_loot_widget_and_places_it_as_the_original() {
        const MEASURING: f32 = 1.0;
        let layout = super::super::real_install::installed_layout();
        layout.validate(&[&KEYS]).unwrap();
        let spec = QuickContainerSpec::resolve(&layout).unwrap();
        let row_count = layout.whole_constant(&KEYS.row_count).unwrap() as usize;
        assert_eq!(spec.rows.len(), row_count);
        assert!(spec.holder_backdrop.is_some(), "bUseShadedBackground");
        assert!(spec.holder_brackets.is_none(), "bShowBrackets");
        let top = |boxes: &[StageBox]| {
            boxes
                .iter()
                .map(|part| part.rect.y)
                .fold(f32::INFINITY, f32::min)
        };
        let upper = top(&spec.upper_bracket);
        let lower = spec
            .lower_bracket
            .iter()
            .filter(|part| part.rect.w > part.rect.h)
            .map(|part| part.rect.y)
            .fold(f32::INFINITY, f32::min);
        for (stacks, measured) in [
            (0, 342.4),
            (1, 342.4),
            (2, 312.0),
            (3, 282.0),
            (4, 252.0),
            (6, 222.0),
        ] {
            let rows = spec.placement.rows_for(stacks, "0ADF3B:Fallout4.esm", None);
            let line = upper + spec.placement.shift(rows);
            assert!(
                (line - measured).abs() <= MEASURING,
                "{stacks} stacks: upper line {line} against {measured}"
            );
        }
        assert!((lower - 376.0).abs() <= MEASURING, "lower line {lower}");
        let take = spec.shown_hints(true, false);
        assert_eq!(take.len(), 2);
        let set_text = meters::SET_TEXT.resolve(&layout).unwrap();
        for hint in take {
            let label = set_text.apply(&layout, hint.label, true, false);
            assert!(
                !label.is_empty() && !label.starts_with('$'),
                "{}: {label}",
                hint.label
            );
        }
    }
}
