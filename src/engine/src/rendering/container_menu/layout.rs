//! The container screen as `ContainerMenu`'s layout document authors it, resolved once at boot.
//!
//! Every clip is read in the space of the movie's menu clip (`[ContainerMenu]/...`, the symbol of
//! `FilterHolder_mc/Menu_mc`), so its colours carry none of that clip's opening fade; the fade and
//! the slide of the menu clip are played from its own track ([`MenuIntro`]).

use egui::{Rect, Vec2};

use super::filters::{FilterKeys, Filters};
use super::frame::{FrameKeys, FrameStyleKeys, PaneFrame, frame_keys};
use super::hints::{HintKeys, HintLayout};
use super::quantity::{QuantityKeys, QuantityLayout};
use super::sounds::{ScreenSounds, SoundKeys};
use super::texts::{WeightText, WeightTextKeys};
use crate::assets::pipboy_art::{ArtLibrary, FixedArt, Icon};
use crate::rendering::pipboy::pages::inv::card_layout::{CardKeys, CardLayout};
use crate::rendering::scaleform::entry_text::{
    CountSuffix, CountSuffixKeys, EntryIconKeys, EntryIcons, IconKeys, icon_keys,
};
use crate::rendering::scaleform::scaleform_text::{FieldSpec, TextAutoSize};
use crate::rendering::scaleform::scrolling_list::{ListKeys, ListLayout, list_keys};
use crate::rendering::scaleform::shapes::{OutlinedShape, PlacedIcon, Shade, glyph_shade, rect_of};
use crate::sim::container_menu::Pane;
use crate::ui_layout::set_text::text_setting;
use crate::ui_layout::values::Matrix;
use crate::ui_layout::{
    LiteralKey, ModuleKeys, PlacementKey, ShapeKey, StageKey, TextKey, UiLayout, UiLayoutError,
    key_check_fields,
};

pub const MOVIE: &str = "ContainerMenu";
/// The `TextFieldEx` auto-size mode that shrinks a field's text to fit.
const SHRINK_MODE: &str = "shrink";

/// The keys of one pane's header: its text field and the two arrows beside it.
pub struct HeaderKeys {
    pub clip: PlacementKey,
    pub text: TextKey,
    pub left_arrow: PlacementKey,
    pub right_arrow: PlacementKey,
    /// The arrow's glyph, which colours both arrows.
    pub arrow: ShapeKey,
}

key_check_fields!(HeaderKeys {
    clip,
    text,
    left_arrow,
    right_arrow,
    arrow
});

/// The keys of one pane.
pub struct PaneKeys {
    pub list: ListKeys,
    pub header: HeaderKeys,
    /// The frame the pane's code draws around it.
    pub frame: FrameKeys,
    /// The decorations of the pane's entry class.
    pub icons: EntryIconKeys,
}

key_check_fields!(PaneKeys {
    list,
    header,
    frame,
    icons
});

/// The space `ItemListEntry.SetEntryText` keeps between a decoration's centre and the next.
const ICON_GAP: LiteralKey = LiteralKey::new(
    MOVIE,
    "ItemListEntry.SetEntryText#(FavoriteIcon_mc.width/2)+",
    1,
);
/// The space it keeps between the text and the first decoration.
const ICON_LEAD: LiteralKey = LiteralKey::new(
    MOVIE,
    "ItemListEntry.SetEntryText#(textField.getLineMetrics().width+textField.x)+",
    1,
);

macro_rules! entry_icon_keys {
    ($entry:literal, $legendary:literal, $favourite:literal, $search:literal) => {
        EntryIconKeys {
            text: TextKey::new(MOVIE, concat!("[", $entry, "]/textField")),
            legendary: Some(icon_keys!(MOVIE, $legendary)),
            favourite: Some(icon_keys!(MOVIE, $favourite)),
            search: icon_keys!(MOVIE, $search),
            equip: ShapeKey::new(MOVIE, concat!("[", $entry, "]/LeftIcon_mc/EquipIcon_mc/@1")),
            gap: ICON_GAP,
            lead: ICON_LEAD,
        }
    };
}

/// The weight and caps line under the player's pane: two fields, each on a shaded box after its
/// icon.
pub struct PlayerInfoKeys {
    pub weight: TextKey,
    pub caps: TextKey,
    pub weight_box: ShapeKey,
    pub caps_box: ShapeKey,
    pub weight_icon: ShapeKey,
    pub caps_icon: ShapeKey,
}

key_check_fields!(PlayerInfoKeys {
    weight,
    caps,
    weight_box,
    caps_box,
    weight_icon,
    caps_icon
});

pub struct ContainerMenuKeys {
    pub stage: StageKey,
    /// The clip that holds the menu clip, and the menu clip whose track fades and slides it in.
    pub holder: PlacementKey,
    pub menu: PlacementKey,
    /// The frame whose script stops the holder's timeline: the intro ends there.
    pub intro_stop: LiteralKey,
    pub player: PaneKeys,
    pub container: PaneKeys,
    pub frame_style: FrameStyleKeys,
    pub info: PlayerInfoKeys,
    pub filters: FilterKeys,
    pub header_auto_size: LiteralKey,
    pub header_arrow_gap: LiteralKey,
    /// How the header's and the rows' code sets their text: the html arguments of their
    /// `GlobalFunc.SetText` calls.
    pub header_text_html: LiteralKey,
    pub row_text_html: LiteralKey,
    pub weight: WeightTextKeys,
    pub count_suffix: CountSuffixKeys,
    pub hints: HintKeys,
    pub sounds: SoundKeys,
    pub quantity: QuantityKeys,
    pub card: CardKeys,
    /// The horizontal scale the constructor gives the card instance in code.
    pub card_scale_x: LiteralKey,
}

key_check_fields!(ContainerMenuKeys {
    stage,
    holder,
    menu,
    intro_stop,
    player,
    container,
    frame_style,
    info,
    filters,
    header_auto_size,
    header_arrow_gap,
    header_text_html,
    row_text_html,
    weight,
    count_suffix,
    hints,
    sounds,
    quantity,
    card,
    card_scale_x,
});

macro_rules! menu_path {
    ($path:literal) => {
        concat!("[ContainerMenu]/", $path)
    };
}

macro_rules! header_keys {
    ($path:literal) => {
        HeaderKeys {
            clip: PlacementKey::new(MOVIE, menu_path!($path)),
            text: TextKey::new(MOVIE, concat!(menu_path!($path), "/textField")),
            left_arrow: PlacementKey::new(MOVIE, concat!(menu_path!($path), "/LeftArrow")),
            right_arrow: PlacementKey::new(MOVIE, concat!(menu_path!($path), "/RightArrow")),
            arrow: ShapeKey::new(MOVIE, concat!(menu_path!($path), "/RightArrow/@2")),
        }
    };
}

pub static KEYS: ContainerMenuKeys = ContainerMenuKeys {
    stage: StageKey::of(MOVIE),
    holder: PlacementKey::new(MOVIE, "FilterHolder_mc"),
    menu: PlacementKey::new(MOVIE, "FilterHolder_mc/Menu_mc"),
    intro_stop: LiteralKey::new(
        MOVIE,
        "ContainerMenu_fla.FilterHolder_1.<init>#addFrameScript(0)",
        1,
    ),
    player: PaneKeys {
        list: list_keys!(
            movie: "ContainerMenu",
            list: "[ContainerMenu]/PlayerInventory_mc/PlayerList_mc",
            set_prop: "ContainerMenu_fla.PlayerInventory_11.__setProp_PlayerList_mc_PlayerInventory_Layer1_0",
            member: "PlayerList_mc",
            entry: "PlayerListEntry",
            border: "@1",
            arrows: "@2",
            arrow_art: FixedArt::ContainerScrollArrow,
        ),
        header: header_keys!("PlayerInventory_mc/PlayerListHeader"),
        frame: frame_keys!(
            "PlayerInventory_mc",
            "PlayerBracketBackground_mc",
            "PlayerListHeader"
        ),
        icons: entry_icon_keys!(
            "PlayerListEntry",
            "[PlayerListEntry]/LegendaryIcon_mc",
            "[PlayerListEntry]/FavoriteIcon_mc",
            "[PlayerListEntry]/TaggedForSearchIcon_mc"
        ),
    },
    container: PaneKeys {
        list: list_keys!(
            movie: "ContainerMenu",
            list: "[ContainerMenu]/ContainerList_mc",
            set_prop: "ContainerMenu.__setProp_ContainerList_mc_MenuObj_ContainerList_0",
            member: "ContainerList_mc",
            entry: "ContainerListEntry",
            border: "@1",
            arrows: "@2",
            arrow_art: FixedArt::ContainerScrollArrow,
        ),
        header: header_keys!("ContainerInventory_mc/ContainerListHeader"),
        frame: frame_keys!(
            "ContainerInventory_mc",
            "ContainerBracketBackground_mc",
            "ContainerListHeader"
        ),
        icons: entry_icon_keys!(
            "ContainerListEntry",
            "[ContainerListEntry]/LegendaryIcon_mc",
            "[ContainerListEntry]/FavoriteIcon_mc",
            "[ContainerListEntry]/TaggedForSearchIcon_mc"
        ),
    },
    frame_style: FrameStyleKeys::of(MOVIE),
    info: PlayerInfoKeys {
        weight: TextKey::new(MOVIE, menu_path!("PlayerInventory_mc/PlayerWeight_tf")),
        caps: TextKey::new(MOVIE, menu_path!("PlayerInventory_mc/PlayerCaps_tf")),
        weight_box: ShapeKey::new(MOVIE, menu_path!("PlayerInventory_mc/@16/@1")),
        caps_box: ShapeKey::new(MOVIE, menu_path!("PlayerInventory_mc/@18/@1")),
        weight_icon: ShapeKey::new(MOVIE, menu_path!("PlayerInventory_mc/@20/@1")),
        caps_icon: ShapeKey::new(MOVIE, menu_path!("PlayerInventory_mc/@22/@1")),
    },
    filters: FilterKeys::of(MOVIE),
    header_auto_size: LiteralKey::texts(
        MOVIE,
        "ListHeader.<init>#TextFieldEx.setTextAutoSize(1)",
        1,
    ),
    header_text_html: LiteralKey::flags(
        MOVIE,
        "ListHeader.set:headerText#GlobalFunc.SetText(2)",
        1,
    ),
    row_text_html: LiteralKey::flags(MOVIE, "ItemListEntry.SetEntryText#GlobalFunc.SetText(2)", 2),
    header_arrow_gap: LiteralKey::new(
        MOVIE,
        "ListHeader.set:headerText#(textField.x+$2.width)+",
        1,
    ),
    weight: WeightTextKeys::of(MOVIE),
    count_suffix: CountSuffixKeys::new(
        LiteralKey::texts(MOVIE, "ItemListEntry.SetEntryText#+$5", 1),
        LiteralKey::texts(MOVIE, "ItemListEntry.SetEntryText#(\" (\"+$5)+", 1),
    ),
    hints: HintKeys::of(MOVIE),
    sounds: SoundKeys::of(MOVIE),
    quantity: QuantityKeys::of(MOVIE),
    card: CardKeys::of(MOVIE, menu_path!("ItemCard_mc")),
    card_scale_x: LiteralKey::new(MOVIE, "ContainerMenu.<init>#ItemCard_mc.scaleX=", 1),
};

fn validate(layout: &UiLayout) -> Result<(), UiLayoutError> {
    ContainerMenuLayout::resolve(layout).map(drop)
}

/// Every layout key the container screen reads, resolved at boot.
pub static LAYOUT_KEYS: ModuleKeys = ModuleKeys {
    keys: &[&KEYS],
    resolve: validate,
};

/// The menu clip's opening: on each frame of its track an offset from where its children are
/// authored and an opacity, held on the last key, where the holder's frame script stops it.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuIntro {
    fps: f32,
    keys: Vec<(Vec2, f32)>,
}

impl MenuIntro {
    fn resolve(layout: &UiLayout) -> Result<Self, UiLayoutError> {
        let stage = layout.get(&KEYS.stage)?;
        let holder = layout.get(&KEYS.holder)?.world.matrix;
        translation_only(&KEYS.holder, &holder)?;
        let menu = layout.get(&KEYS.menu)?;
        let stop_frame = layout.lit_whole(&KEYS.intro_stop, 0)? + 1;
        let track = menu.track();
        let dense = track
            .iter()
            .enumerate()
            .all(|(index, key)| key.frame as usize == index + 1);
        if !dense {
            return Err(UiLayoutError::unresolved(
                MOVIE,
                KEYS.menu.path,
                "the menu clip's track skips a frame, but it is played one key a frame",
            ));
        }
        if track.last().map(|key| key.frame) != Some(stop_frame) {
            return Err(UiLayoutError::unresolved(
                MOVIE,
                KEYS.menu.path,
                format!(
                    "the menu clip's track does not end at frame {stop_frame}, where its holder stops"
                ),
            ));
        }
        let keys = track
            .iter()
            .map(|key| {
                translation_only(&KEYS.menu, &key.placement.matrix)?;
                Ok((
                    Vec2::new(
                        holder.tx + key.placement.matrix.tx,
                        holder.ty + key.placement.matrix.ty,
                    ),
                    key.placement.color.mult[3],
                ))
            })
            .collect::<Result<Vec<_>, UiLayoutError>>()?;
        Ok(Self {
            fps: stage.fps,
            keys,
        })
    }

    /// The offset and opacity of the menu clip `seconds` after the screen opened.
    pub fn at(&self, seconds: f64) -> (Vec2, f32) {
        let frame = (seconds.max(0.0) * f64::from(self.fps)) as usize;
        self.keys[frame.min(self.keys.len() - 1)]
    }
}

fn translation_only(key: &PlacementKey, matrix: &Matrix) -> Result<(), UiLayoutError> {
    let moved = Matrix {
        tx: matrix.tx,
        ty: matrix.ty,
        ..Matrix::IDENTITY
    };
    if *matrix == moved {
        Ok(())
    } else {
        Err(UiLayoutError::unresolved(
            key.movie,
            key.path,
            "the clip is scaled or rotated",
        ))
    }
}

/// A pane's header resolved: its text field (which shrinks its text to fit) in menu space and
/// its arrows' clips; the right arrow follows the text by the header code's gap.
#[derive(Debug, Clone, PartialEq)]
pub struct HeaderLayout {
    pub text: FieldSpec,
    /// The text field's x in the header clip, which the code adds the text's width to.
    pub text_x: f32,
    pub header_x: f32,
    pub left_arrow: Matrix,
    pub right_arrow: Matrix,
    pub arrow_shade: Shade,
    pub arrow_gap: f32,
    /// The arrow glyph's bounds in its clip, where a click on the arrow lands.
    arrow_bounds: [f32; 4],
}

impl HeaderLayout {
    fn resolve(layout: &UiLayout, keys: &HeaderKeys) -> Result<Self, UiLayoutError> {
        let auto_size = layout.lit_string(&KEYS.header_auto_size, 0)?;
        if auto_size != SHRINK_MODE {
            return Err(UiLayoutError::unresolved(
                MOVIE,
                KEYS.header_auto_size.path,
                format!("the header sets the text auto-size '{auto_size}', not '{SHRINK_MODE}'"),
            ));
        }
        let text = layout.get(&keys.text)?;
        let arrow = layout.get(&keys.arrow)?;
        Ok(Self {
            text: FieldSpec::resolve_set_as(
                layout,
                &keys.text,
                TextAutoSize::Shrink,
                text_setting(layout, &KEYS.header_text_html)?,
            )?,
            text_x: text.placement.local.matrix.tx,
            header_x: layout.get(&keys.clip)?.world.matrix.tx,
            left_arrow: layout.get(&keys.left_arrow)?.world.matrix,
            right_arrow: layout.get(&keys.right_arrow)?.world.matrix,
            arrow_shade: glyph_shade(&keys.arrow, &arrow)?,
            arrow_gap: layout.lit_number(&KEYS.header_arrow_gap, 0)? as f32,
            arrow_bounds: arrow.bounds,
        })
    }

    /// The right arrow's clip once the header shows a text `text_width` wide.
    pub fn right_arrow_after(&self, text_width: f32) -> Matrix {
        Matrix {
            tx: self.header_x + self.text_x + text_width + self.arrow_gap,
            ..self.right_arrow
        }
    }

    /// The header's width once it shows a text `text_width` wide: up to its right arrow's far
    /// side, the arrow clip's `x + width` in the header.
    pub fn width(&self, text_width: f32) -> f32 {
        let arrow = self.right_arrow_after(text_width);
        let arrow_width = (self.arrow_bounds[2] - self.arrow_bounds[0]) * arrow.a.abs();
        arrow.tx - self.header_x + arrow_width
    }

    /// Where a click moves the filter back and on, once the header shows a text `text_width`
    /// wide: on the arrows' glyphs, as `HeaderArrow` dispatches its own mouse-up.
    pub fn arrow_hits(&self, text_width: f32) -> [(Rect, i32); 2] {
        [
            (rect_of(self.left_arrow.bounds(self.arrow_bounds)), -1),
            (
                rect_of(self.right_arrow_after(text_width).bounds(self.arrow_bounds)),
                1,
            ),
        ]
    }
}

#[cfg(test)]
impl HeaderLayout {
    /// Invented numbers: a header at x 10 showing its text in `text`, arrows 10 wide at the
    /// origin, 4 units between the text and the right arrow.
    pub(super) fn fixture(text: FieldSpec) -> Self {
        Self {
            text,
            text_x: 0.0,
            header_x: 10.0,
            left_arrow: Matrix::IDENTITY,
            right_arrow: Matrix::IDENTITY,
            arrow_shade: Shade::WHITE,
            arrow_gap: 4.0,
            arrow_bounds: [0.0, 0.0, 10.0, 10.0],
        }
    }
}

/// One pane resolved. The header and the rows show their texts as their code's
/// `GlobalFunc.SetText` calls set them, as plain text (see
/// [`crate::ui_layout::values::TextField::set_as`]); the original agrees (measured in the
/// original, job 20261214-0953-cl_xfer_keys, at 1600x900: the player's header 7 px and a row 2 px
/// narrower than drawn with their HTML run's letter spacing).
#[derive(Debug, Clone)]
pub struct PaneLayout {
    pub list: ListLayout,
    pub header: HeaderLayout,
    pub frame: PaneFrame,
    /// The entry's `border` clip in entry space: where a row's selection bar art goes.
    pub bar_clip: Matrix,
    /// The entry's text and decorations: the equipped square and the icons after the text.
    pub icons: EntryIcons,
    /// The scale each decoration clip draws its art at, by the icon it shows.
    pub icon_scales: [(Icon, Vec2); 2],
}

impl PaneLayout {
    fn resolve(layout: &UiLayout, keys: &PaneKeys) -> Result<Self, UiLayoutError> {
        let scale = |icon: Icon, clip: Option<&IconKeys>| -> Result<(Icon, Vec2), UiLayoutError> {
            let clip = clip.ok_or_else(|| {
                UiLayoutError::unresolved(MOVIE, keys.icons.text.path, "the entry lacks an icon")
            })?;
            let matrix = layout.get(&clip.clip)?.local.matrix;
            Ok((icon, Vec2::new(matrix.a, matrix.d)))
        };
        let mut list = ListLayout::resolve(layout, &keys.list)?;
        list.text = FieldSpec::resolve_set_as(
            layout,
            &keys.list.entry_text,
            list.text.auto_size,
            text_setting(layout, &KEYS.row_text_html)?,
        )?;
        Ok(Self {
            list,
            header: HeaderLayout::resolve(layout, &keys.header)?,
            frame: PaneFrame::resolve(layout, &KEYS.frame_style, &keys.frame)?,
            bar_clip: layout.get(&keys.list.entry_border_clip)?.local.matrix,
            icons: EntryIcons::resolve(layout, &keys.icons)?,
            icon_scales: [
                scale(Icon::Legendary, keys.icons.legendary.as_ref())?,
                scale(Icon::Favourite, keys.icons.favourite.as_ref())?,
            ],
        })
    }
}

/// The weight and caps fields and their boxes.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerInfoLayout {
    pub weight: FieldSpec,
    pub caps: FieldSpec,
    pub weight_box: OutlinedShape,
    pub caps_box: OutlinedShape,
    /// The weight and caps icons, drawn from the install's art of the shapes the pane places.
    pub icons: Vec<PlacedIcon>,
}

/// The icon shapes the player pane places beside its weight and caps line, and the icons whose
/// art draws them.
fn info_icons() -> [(&'static ShapeKey, Icon); 2] {
    [
        (&KEYS.info.weight_icon, Icon::Weight),
        (&KEYS.info.caps_icon, Icon::Caps),
    ]
}

/// Refuses an install whose art of the weight or caps icon is not the shape the pane places, by
/// their bounds.
pub fn check_info_icon_art(layout: &UiLayout, library: &ArtLibrary) -> Result<(), UiLayoutError> {
    for (key, icon) in info_icons() {
        let art = library.fixed(FixedArt::Icon(icon)).bounds;
        same_bounds(key, icon, art, layout.get(key)?.bounds)?;
    }
    Ok(())
}

fn same_bounds(
    key: &ShapeKey,
    icon: Icon,
    art: [f32; 4],
    shape: [f32; 4],
) -> Result<(), UiLayoutError> {
    let same = art
        .iter()
        .zip(&shape)
        .all(|(art, shape)| art.total_cmp(shape).is_eq());
    if same {
        Ok(())
    } else {
        Err(UiLayoutError::unresolved(
            key.movie,
            key.path,
            format!(
                "the install's art of the {icon:?} icon spans {art:?}, the placed shape {shape:?}"
            ),
        ))
    }
}

/// The item card's scale on both axes: the `scaleX` the constructor gives it, read from the
/// document, which sets no `scaleY`. That it applies down as well is measured in the original
/// (job 20261214-0953-cl_xfer_keys, 1600x900): the two-row card's rows stood 29.5 px apart against
/// their unscaled pitch of 42.9 px (34.35 stage units: a row's height plus
/// `Components.ItemCard.ENTRY_SPACING`, both read from the document), a ratio of about 0.69,
/// taken as the `scaleX` of 0.7, a uniform scale.
fn card_scale(layout: &UiLayout) -> Result<f32, UiLayoutError> {
    Ok(layout.lit_number(&KEYS.card_scale_x, 0)? as f32)
}

/// The whole screen resolved, in the menu clip's space.
pub struct ContainerMenuLayout {
    pub stage: Vec2,
    pub intro: MenuIntro,
    player: PaneLayout,
    container: PaneLayout,
    pub info: PlayerInfoLayout,
    pub filters: Filters,
    pub weight: WeightText,
    pub count_suffix: CountSuffix,
    pub hints: HintLayout,
    /// The interface sounds by the editor ids the movie names.
    pub sounds: ScreenSounds<String>,
    pub quantity: QuantityLayout,
    /// The item card, drawn at its authored size and then scaled about its anchor by
    /// `card_scale` on both axes (see [`card_scale`]).
    pub card: CardLayout,
    pub card_scale: f32,
}

impl ContainerMenuLayout {
    pub fn resolve(layout: &UiLayout) -> Result<Self, UiLayoutError> {
        let [xmin, ymin, xmax, ymax] = layout.get(&KEYS.stage)?.rect;
        if xmin != 0.0 || ymin != 0.0 {
            return Err(UiLayoutError::unresolved(
                MOVIE,
                "stage",
                "the stage does not start at the origin",
            ));
        }
        let player = PaneLayout::resolve(layout, &KEYS.player)?;
        let quantity = QuantityLayout::resolve(layout, &KEYS.quantity, &player.list.rules)?;
        Ok(Self {
            stage: Vec2::new(xmax, ymax),
            intro: MenuIntro::resolve(layout)?,
            player,
            container: PaneLayout::resolve(layout, &KEYS.container)?,
            info: PlayerInfoLayout {
                weight: FieldSpec::resolve(layout, &KEYS.info.weight, TextAutoSize::None)?,
                caps: FieldSpec::resolve(layout, &KEYS.info.caps, TextAutoSize::None)?,
                weight_box: OutlinedShape::resolve(layout, &KEYS.info.weight_box)?,
                caps_box: OutlinedShape::resolve(layout, &KEYS.info.caps_box)?,
                icons: info_icons()
                    .map(|(key, icon)| PlacedIcon::of_shape(layout, key, icon))
                    .into_iter()
                    .collect::<Result<Vec<_>, _>>()?,
            },
            filters: KEYS.filters.resolve(layout)?,
            weight: KEYS.weight.resolve(layout)?,
            count_suffix: KEYS.count_suffix.resolve(layout)?,
            hints: KEYS.hints.resolve(layout)?,
            sounds: KEYS.sounds.resolve(layout)?,
            quantity,
            card: CardLayout::resolve(layout, &KEYS.card)?,
            card_scale: card_scale(layout)?,
        })
    }

    pub fn pane(&self, pane: Pane) -> &PaneLayout {
        match pane {
            Pane::Player => &self.player,
            Pane::Container => &self.container,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::hints::HINT_ORDER;
    use super::*;
    use crate::assets::pipboy_art::test_support::Fixture;
    use crate::ui_layout::KeyCheck;
    use crate::ui_layout::test_support::{synthesized_documents, synthesized_layout};

    /// An install converted before the documents recorded the order `PopulateButtonBar` hands
    /// the hints over in is refused at boot with the advice to convert the interface anew.
    #[test]
    fn an_install_without_the_hint_order_is_refused_naming_the_installers_interface_step() {
        let mut documents = synthesized_documents(&[&KEYS], &[]);
        let mut movie: serde_json::Value = serde_json::from_str(&documents.movies[MOVIE]).unwrap();
        movie["referenceLists"]
            .as_object_mut()
            .and_then(|lists| lists.remove(HINT_ORDER))
            .expect("the synthesized movie holds the hint order");
        documents.movies.insert(MOVIE.to_owned(), movie.to_string());

        let error = documents
            .layout()
            .validate(&[&LAYOUT_KEYS])
            .unwrap_err()
            .to_string();

        assert!(
            error.contains("re-run the installer's interface step"),
            "{error}"
        );
        assert!(
            error.contains(&format!("no reference list '{HINT_ORDER}'")),
            "{error}"
        );
    }

    /// The bounds every synthesized shape spans.
    const SYNTHESIZED_SHAPE: [f32; 4] = [-1.0, -1.0, 11.0, 11.0];

    fn icon_layout() -> UiLayout {
        synthesized_layout(&[&KEYS.info.weight_icon, &KEYS.info.caps_icon], &[])
    }

    fn art_spanning(bounds: [f32; 4]) -> ArtLibrary {
        Fixture::with_fixed_bounds(bounds).load().unwrap()
    }

    #[test]
    fn icon_art_of_the_placed_shapes_bounds_is_accepted() {
        assert!(check_info_icon_art(&icon_layout(), &art_spanning(SYNTHESIZED_SHAPE)).is_ok());
    }

    #[test]
    fn an_icon_whose_art_spans_other_bounds_than_the_placed_shape_is_refused() {
        let error = check_info_icon_art(&icon_layout(), &art_spanning([-1.0, -1.0, 11.0, 12.0]))
            .unwrap_err();

        let message = error.to_string();
        assert!(message.contains(KEYS.info.weight_icon.path), "{message}");
        assert!(message.contains("Weight icon"), "{message}");
    }

    #[test]
    fn a_placed_icon_takes_its_shapes_world_placement() {
        let mut placed = crate::ui_layout::test_support::instance(2, "shape", 25.0, 30.0);
        placed["world"]["matrix"] = serde_json::json!([0.5, 0, 0, 0.5, 25, 30]);
        let overlay = serde_json::json!({ "instances": { (KEYS.info.weight_icon.path): placed } });
        let layout = synthesized_layout(&[&KEYS.info.weight_icon], &[(MOVIE, overlay)]);

        let icon = PlacedIcon::of_shape(&layout, &KEYS.info.weight_icon, Icon::Weight).unwrap();

        assert_eq!(icon.icon, Icon::Weight);
        assert_eq!(
            (icon.matrix.a, icon.matrix.d, icon.matrix.tx, icon.matrix.ty),
            (0.5, 0.5, 25.0, 30.0)
        );
    }

    #[test]
    fn the_intro_plays_its_keys_at_the_stage_rate_and_holds_the_last() {
        let intro = MenuIntro {
            fps: 10.0,
            keys: vec![
                (Vec2::new(0.0, 7.0), 0.0),
                (Vec2::new(0.0, 3.0), 0.5),
                (Vec2::ZERO, 1.0),
            ],
        };

        assert_eq!(intro.at(0.0), (Vec2::new(0.0, 7.0), 0.0));
        assert_eq!(intro.at(0.15), (Vec2::new(0.0, 3.0), 0.5));
        assert_eq!(intro.at(0.2), (Vec2::ZERO, 1.0));
        assert_eq!(intro.at(30.0), (Vec2::ZERO, 1.0));
        assert_eq!(intro.at(-1.0), (Vec2::new(0.0, 7.0), 0.0));
    }

    /// Every key the screen reads resolves in the installed movie, and the screen resolves.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_installed_movie_resolves_every_key_of_the_container_screen() {
        let layout = crate::ui_layout::test_support::installed_layout();
        let failures = LAYOUT_KEYS.failures(&layout);
        assert!(failures.is_empty(), "{failures:#?}");
        let screen = ContainerMenuLayout::resolve(&layout).unwrap();
        assert_eq!(screen.pane(Pane::Container).list.max_items(), 10);
        assert_eq!(screen.pane(Pane::Player).list.max_items(), 9);
        assert_eq!(screen.intro.at(60.0).1, 1.0);
    }

    /// The installed movie's frame: a top line broken for the header, a bottom line, ticks of
    /// the function's length at the four corners and no side lines.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents"]
    fn the_installed_frame_breaks_its_top_line_for_the_header_and_draws_no_side_lines() {
        let layout = crate::ui_layout::test_support::installed_layout();
        let screen = ContainerMenuLayout::resolve(&layout).unwrap();
        for pane in [Pane::Player, Pane::Container] {
            let PaneLayout { header, frame, .. } = screen.pane(pane);
            let [
                left_tick,
                left_top,
                right_top,
                right_tick,
                left_foot,
                bottom,
                right_foot,
            ] = frame.segments(header, 100.0);

            assert_eq!(left_top[1].x, header.header_x, "{pane:?}");
            assert_eq!(
                right_top[0].x,
                header.header_x + header.width(100.0),
                "{pane:?}"
            );
            assert!(right_top[0].x < right_top[1].x, "{pane:?}");
            for tick in [left_tick, right_tick, left_foot, right_foot] {
                assert_eq!(tick[0].x, tick[1].x, "{pane:?}");
                assert_eq!((tick[0].y - tick[1].y).abs(), 4.0, "{pane:?}");
            }
            assert!(bottom[0].y - left_top[0].y > 300.0, "{pane:?}");
            assert_eq!(bottom[0].y, bottom[1].y, "{pane:?}");
        }
    }
}
