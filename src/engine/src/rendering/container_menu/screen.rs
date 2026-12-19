//! The container screen without the GPU: its two lists, headers, weight and caps line and hint
//! bar painted into an egui context from a [`ContainerMenuSnapshot`], and the pointer and wheel
//! turned into [`ScreenAction`]s. The sim owns the selection; the lists follow it and keep their
//! own scroll position, which depends on the rows' geometry.

use std::sync::Arc;

use egui::emath::TSTransform;
use egui::{Color32, Id, LayerId, Order, Painter, Pos2, RawInput, Rect, Vec2};
use winit::event::{ElementState, MouseButton, WindowEvent};

use super::hints::HintInputs;
use super::input::{Hover, PointedRow, ScreenAction};
use super::layout::{ContainerMenuLayout, PaneLayout, check_info_icon_art};
use super::texts::caps_text;
use crate::assets::pipboy_art::{ArtLibrary, FixedArt, Icon};
use crate::game_flow::WheelAccumulator;
use crate::rendering::game_settings::SafeZone;
use crate::rendering::hud::warning::WARNING_RGB;
use crate::rendering::pipboy::pages::inv::card::{self, CardArt, CardCanvas};
use crate::rendering::pipboy::pages::inv::{card_model, counterpart};
use crate::rendering::pipboy::stage::StageFit;
use crate::rendering::scaleform::art::{ArtCache, ArtCanvas};
use crate::rendering::scaleform::cursor::Cursor;
use crate::rendering::scaleform::entry_text::{EntryFlags, list_entry_text};
use crate::rendering::scaleform::fonts::PipBoyFonts;
use crate::rendering::scaleform::hint_bar::HintBarLayout;
use crate::rendering::scaleform::nav_input::NavInput;
use crate::rendering::scaleform::paint::draw_sprite_affine;
use crate::rendering::scaleform::scrolling_list::{ListState, ListView};
use crate::rendering::ui_colour::{UiColourSet, UiColours};
use crate::rendering::wheel::{selection_step, wheel_lines};
use crate::sim::container_menu::{ContainerMenuRules, ContainerMenuSnapshot, Pane};
use crate::ui_layout::values::Matrix;
use crate::ui_layout::{UiLayout, UiLayoutError};

const LAYER_NAME: &str = "container-menu";
const HINT_LAYER_NAME: &str = "container-menu-hints";
const CARD_LAYER_NAME: &str = "container-menu-card";
const CURSOR_LAYER_NAME: &str = "container-menu-cursor";
const PANES: [Pane; 2] = [Pane::Player, Pane::Container];
/// The share of the window the stage is fitted to; see [`ContainerMenuScreen::fit`].
const STAGE_FRACTION: f32 = 1.0;
/// The decimals of the card's weight line, which the game's native code hands the card in place
/// of the Pip-Boy's one decimal; the screen's stand-in for that code. Measured in the original,
/// job 20261214-0953-cl_xfer_keys, at 1600x900: an aid stack of weight 0.1 showed weight 0 and a
/// weapon of weight 3 showed 3. The value lines seen (2, 25, 3 and 48) are whole, as the
/// Pip-Boy's stand-in keeps them, and are left to it.
const CARD_WEIGHT_PRECISION: u8 = 0;

fn layer() -> LayerId {
    LayerId::new(Order::Foreground, Id::new(LAYER_NAME))
}

fn hint_layer() -> LayerId {
    LayerId::new(Order::Foreground, Id::new(HINT_LAYER_NAME))
}

fn card_layer() -> LayerId {
    LayerId::new(Order::Foreground, Id::new(CARD_LAYER_NAME))
}

/// Above every other layer, which sit in the foreground order, so the cursor is drawn last.
fn cursor_layer() -> LayerId {
    LayerId::new(Order::Tooltip, Id::new(CURSOR_LAYER_NAME))
}

/// One painted frame: the egui output and the fit it was laid out for.
pub struct PaintedFrame {
    pub output: egui::FullOutput,
    pub fit: StageFit,
}

/// The art the shared widgets draw, through the screen's cache.
struct Canvas<'a> {
    painter: &'a Painter,
    art: &'a mut ArtCache,
    library: &'a ArtLibrary,
    tint: Color32,
}

impl ArtCanvas for Canvas<'_> {
    fn tint(&self) -> Color32 {
        self.tint
    }

    fn draw_fixed_affine(&mut self, art: FixedArt, frame: usize, matrix: &Matrix, colour: Color32) {
        let scale = matrix.a.hypot(matrix.b).max(matrix.c.hypot(matrix.d));
        let sprite = self
            .art
            .fixed_scaled(self.painter.ctx(), self.library, art, frame, scale);
        if let Some(sprite) = sprite {
            draw_sprite_affine(self.painter, sprite, scale, matrix, colour);
        }
    }
}

impl CardArt for Canvas<'_> {
    fn tint(&self) -> Color32 {
        self.tint
    }

    fn draw_icon(&mut self, icon: Icon, at: Pos2, colour: Color32) {
        self.draw_fixed_affine(FixedArt::Icon(icon), 0, &translation(at.to_vec2()), colour);
    }
}

/// The tint of a list drawn in the warning colour: the warning colour at the screen tint's alpha,
/// so the screen's fade still shows on it.
fn warning_tint(tint: Color32) -> Color32 {
    let [r, g, b] = WARNING_RGB;
    Color32::from_rgba_unmultiplied(r, g, b, tint.a())
}

fn translation(offset: Vec2) -> Matrix {
    Matrix {
        tx: offset.x,
        ty: offset.y,
        ..Matrix::IDENTITY
    }
}

pub struct ContainerMenuScreen {
    ctx: egui::Context,
    /// Full white in the HUD colour, which the container screen and the hint bar are drawn in.
    tint: Color32,
    layout: Arc<UiLayout>,
    screen: ContainerMenuLayout,
    hint_bar: HintBarLayout,
    safe_zone: SafeZone,
    art: ArtCache,
    art_library: Arc<ArtLibrary>,
    /// Scroll position and shown selection of the player's and the container's list.
    lists: [ListState; 2],
    /// The width of the text each pane's header showed last, which places its right arrow.
    header_widths: [f32; 2],
    /// The pointer in window pixels while it is over the window and has moved in this session.
    cursor_px: Option<Pos2>,
    cursor: Cursor,
    hover: Hover,
    wheel: WheelAccumulator,
    window_px: Vec2,
    seconds_open: f64,
}

fn index(pane: Pane) -> usize {
    match pane {
        Pane::Player => 0,
        Pane::Container => 1,
    }
}

impl ContainerMenuScreen {
    pub fn new(
        fonts: PipBoyFonts,
        art_library: Arc<ArtLibrary>,
        layout: Arc<UiLayout>,
        colours: &UiColours,
        safe_zone: SafeZone,
    ) -> Result<Self, UiLayoutError> {
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts.definitions());
        let screen = ContainerMenuLayout::resolve(&layout)?;
        check_info_icon_art(&layout, &art_library)?;
        let cursor = Cursor::resolve(&layout)?;
        Ok(Self {
            ctx,
            tint: colours.tint_for(UiColourSet::Hud).srgb_color32(),
            window_px: screen.stage,
            screen,
            hint_bar: HintBarLayout::resolve(&layout)?,
            safe_zone,
            art: ArtCache::default(),
            art_library,
            layout,
            lists: [ListState::default(); 2],
            header_widths: [0.0; 2],
            cursor_px: None,
            cursor,
            hover: Hover::default(),
            wheel: WheelAccumulator::default(),
            seconds_open: 0.0,
        })
    }

    pub fn hints(&self) -> &super::hints::HintLayout {
        &self.screen.hints
    }

    pub fn rules(&self) -> ContainerMenuRules {
        self.screen.filters.rules.clone()
    }

    pub fn sounds(&self) -> &super::sounds::ScreenSounds<String> {
        &self.screen.sounds
    }

    pub fn context(&self) -> &egui::Context {
        &self.ctx
    }

    /// Called when the screen opens: the lists start at their top, the wheel without a remainder
    /// and the pointer on no row, and the arrow at its rest position.
    pub fn begin_session(&mut self) {
        self.cursor_px = None;
        self.lists = [ListState::default(); 2];
        self.hover.forget();
        self.wheel.reset();
        self.seconds_open = 0.0;
    }

    pub fn set_window_size(&mut self, window_px: Vec2) {
        self.window_px = window_px;
    }

    /// The stage fitted to the window. Assumption, unmeasured, pending vanilla capture: the
    /// whole stage fills the window's height, as the Pip-Boy's stage does (a fraction of 1.0).
    fn fit(&self) -> StageFit {
        StageFit::new(self.screen.stage, self.window_px, STAGE_FRACTION)
    }

    /// The menu clip's space for a stage position: the stage less the intro's offset.
    fn menu_point(&self, stage: Pos2) -> Pos2 {
        stage - self.screen.intro.at(self.seconds_open).0
    }

    fn view<'a>(&'a self, pane: Pane, snapshot: &ContainerMenuSnapshot<'_>) -> ListView<'a> {
        ListView::new(&self.screen.pane(pane).list, snapshot.stacks(pane).len())
            .bar_painted_by_rows()
    }

    /// Brings each list's shown selection and scroll position to the sim's selection; a pane
    /// without one shows none and keeps its scroll position.
    fn follow_selection(&mut self, snapshot: &ContainerMenuSnapshot<'_>) {
        for pane in PANES {
            let mut state = self.lists[index(pane)];
            let view = self.view(pane, snapshot);
            state.invalidate(&view);
            match snapshot.selected(pane) {
                Some(row) => {
                    state.select(&view, row);
                }
                None => state.deselect(),
            }
            self.lists[index(pane)] = state;
        }
    }

    /// Turns a window event into the screen's actions: the pointer entering a row points the
    /// screen at it, a click on a row transfers it, a click on a header arrow of the focused pane
    /// cycles its filter, a click on a scroll arrow scrolls, the wheel moves the selection or,
    /// while the quantity menu is open, the count, which then takes no pointer input of the
    /// lists. Keys are not handled here. Returns whether the event was the screen's.
    pub fn handle_window_event(
        &mut self,
        event: &WindowEvent,
        snapshot: &ContainerMenuSnapshot<'_>,
        actions: &mut Vec<ScreenAction>,
    ) -> bool {
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                self.follow_selection(snapshot);
                self.hover.resample(self.row_under_pointer(snapshot));
                let at = Pos2::new(position.x as f32, position.y as f32);
                self.cursor_px = Some(at);
                let under = self.row_under_pointer(snapshot);
                if snapshot.quantity.is_some() {
                    self.hover.rest_on_unseen(under);
                } else {
                    actions.extend(self.hover.rest_on(under).map(PointedRow::point_at));
                }
                true
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                match (self.pointer(), snapshot.quantity) {
                    (Some(at), Some(_)) => {
                        actions.extend(self.screen.quantity.click(at).map(ScreenAction::Quantity));
                    }
                    (Some(at), None) => {
                        self.offer_to_headers(at, snapshot, actions);
                        self.click_lists(at, snapshot, actions);
                    }
                    (None, _) => {}
                }
                true
            }
            WindowEvent::MouseInput { .. } | WindowEvent::CursorEntered { .. } => true,
            WindowEvent::CursorLeft { .. } => {
                self.cursor_px = None;
                self.hover.forget();
                true
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if let Some(steps) = self.wheel.push(wheel_lines(*delta)) {
                    actions.push(if snapshot.quantity.is_some() {
                        ScreenAction::Quantity(self.screen.quantity.wheel(steps))
                    } else {
                        ScreenAction::Move(selection_step(steps))
                    });
                }
                true
            }
            _ => false,
        }
    }

    /// The window pixel at the centre of `row` of `pane`, where the list shows it.
    #[cfg(test)]
    pub fn row_window_px(
        &self,
        pane: Pane,
        row: usize,
        snapshot: &ContainerMenuSnapshot<'_>,
    ) -> Option<Pos2> {
        let view = self.view(pane, snapshot);
        let menu = self.lists[index(pane)].row_rect(&view, row)?.center();
        let stage = menu + self.screen.intro.at(self.seconds_open).0;
        let fit = self.fit();
        Some(fit.origin_px + stage.to_vec2() * fit.scale)
    }

    /// The cursor in the menu clip's space.
    fn pointer(&self) -> Option<Pos2> {
        let stage = self.fit().window_to_stage(self.cursor_px?);
        Some(self.menu_point(stage))
    }

    /// Where the arrow's tip is drawn, in stage pixels: the pointer, mapped at the window's current
    /// size, or the cursor's rest position while there is no pointer.
    fn arrow_stage(&self) -> Pos2 {
        match self.cursor_px {
            Some(at) => self.fit().window_to_stage(at),
            None => self.cursor.rest(),
        }
    }

    /// A click at `at` on an arrow of the focused pane's header moves its filter.
    fn offer_to_headers(
        &self,
        at: Pos2,
        snapshot: &ContainerMenuSnapshot<'_>,
        actions: &mut Vec<ScreenAction>,
    ) {
        let header = &self.screen.pane(snapshot.focus).header;
        let width = self.header_widths[index(snapshot.focus)];
        actions.extend(
            header
                .arrow_hits(width)
                .into_iter()
                .filter(|(hit, _)| hit.contains(at))
                .map(|(_, step)| ScreenAction::CycleFilter(step)),
        );
    }

    /// The row under the cursor as the lists lie now, in either pane.
    fn row_under_pointer(&self, snapshot: &ContainerMenuSnapshot<'_>) -> Option<PointedRow> {
        self.row_under(self.pointer()?, snapshot)
    }

    fn row_under(&self, at: Pos2, snapshot: &ContainerMenuSnapshot<'_>) -> Option<PointedRow> {
        PANES.into_iter().find_map(|pane| {
            let row = self.lists[index(pane)].row_at(&self.view(pane, snapshot), at)?;
            let stack = snapshot.stacks(pane).get(row)?;
            Some(PointedRow {
                pane,
                row,
                stack: stack.id,
            })
        })
    }

    /// A click at `at` over the lists: on a row it points the screen at the row (whichever pane
    /// has the focus) and transfers it, elsewhere it reaches the lists' scroll arrows.
    /// Assumption, unmeasured, pending vanilla capture: a click on a row transfers its stack as
    /// the accept key does, the movie's `itemPress` on a list entry.
    fn click_lists(
        &mut self,
        at: Pos2,
        snapshot: &ContainerMenuSnapshot<'_>,
        actions: &mut Vec<ScreenAction>,
    ) {
        self.follow_selection(snapshot);
        let under = self.row_under(at, snapshot);
        self.hover.resample(under);
        if let Some(row) = under {
            actions.extend([row.point_at(), ScreenAction::Transfer]);
            return;
        }
        for pane in PANES {
            let mut state = self.lists[index(pane)];
            state.handle(NavInput::Clicked(at), &self.view(pane, snapshot));
            self.lists[index(pane)] = state;
        }
    }

    /// Lays out and paints one frame into the egui context, `seconds_open` after the screen
    /// opened.
    pub fn paint_frame(
        &mut self,
        window_px: Vec2,
        snapshot: &ContainerMenuSnapshot<'_>,
        seconds_open: f64,
    ) -> PaintedFrame {
        self.window_px = window_px;
        self.seconds_open = seconds_open;
        self.follow_selection(snapshot);
        self.screen.filters.set_container_name(snapshot.name);
        let fit = self.fit();
        let (offset, alpha) = self.screen.intro.at(seconds_open);
        self.art.set_scale(fit.scale);
        self.ctx.set_pixels_per_point(fit.scale);
        let menu_transform = TSTransform::from_translation(fit.origin_points() + offset);
        let card_transform =
            card_scaling(self.screen.card.anchor.to_pos2(), self.screen.card_scale);
        self.ctx.set_transform_layer(layer(), menu_transform);
        self.ctx
            .set_transform_layer(card_layer(), menu_transform * card_transform);
        let screen_rect = fit.screen_rect_points(window_px);
        let cursor_transform = TSTransform::from_translation(fit.origin_points());
        self.ctx
            .set_transform_layer(cursor_layer(), cursor_transform);
        let raw_input = RawInput {
            screen_rect: Some(screen_rect),
            ..RawInput::default()
        };
        let arrow = self.arrow_stage();
        let ctx = self.ctx.clone();
        let output = ctx.run_ui(raw_input, |_ui| {
            let clip = Rect::from_min_size(Pos2::ZERO - offset, self.screen.stage);
            let mut painter = ctx.layer_painter(layer()).with_clip_rect(clip);
            painter.multiply_opacity(alpha);
            self.draw(&painter, snapshot);
            let card_clip = card_transform.inverse() * clip;
            let mut card_painter = ctx.layer_painter(card_layer()).with_clip_rect(card_clip);
            card_painter.multiply_opacity(alpha);
            self.paint_card(&card_painter, snapshot);
            self.paint_hints(&ctx, snapshot);
            let cursor_painter = ctx
                .layer_painter(cursor_layer())
                .with_clip_rect(cursor_transform.inverse() * screen_rect);
            self.cursor.paint(&cursor_painter, self.tint, arrow);
        });
        PaintedFrame { output, fit }
    }

    fn draw(&mut self, painter: &Painter, snapshot: &ContainerMenuSnapshot<'_>) {
        // Measured in the original (see `frame`): the weight and caps boxes show through the
        // player pane's dim, so they go under it; their icons and texts stay over it.
        self.screen.info.weight_box.paint(painter, self.tint);
        self.screen.info.caps_box.paint(painter, self.tint);
        for pane in PANES {
            self.draw_pane(painter, snapshot, pane);
        }
        let info = &self.screen.info;
        let mut canvas = Canvas {
            painter,
            art: &mut self.art,
            library: &self.art_library,
            tint: self.tint,
        };
        for placed in &info.icons {
            canvas.draw_fixed_affine(
                FixedArt::Icon(placed.icon),
                0,
                &placed.matrix,
                placed.shade.colour(self.tint),
            );
        }
        let weight = self
            .screen
            .weight
            .text(snapshot.carried_weight, snapshot.carry_capacity);
        info.weight.paint(painter, &weight, self.tint);
        info.caps
            .paint(painter, &caps_text(snapshot.caps), self.tint);
        if let Some(prompt) = snapshot.quantity {
            let mut canvas = Canvas {
                painter,
                art: &mut self.art,
                library: &self.art_library,
                tint: self.tint,
            };
            self.screen
                .quantity
                .draw(painter, &mut canvas, &prompt.quantity, self.tint);
        }
    }

    /// Paints the item card of the focused pane's selected stack into the card's own layer,
    /// which [`card_scaling`] scales. The card hides while the quantity menu is open, as
    /// `OpenQuantityMenu` hides it. Assumption, unmeasured, pending vanilla capture: the card
    /// shows the focused pane's selection, the direct reading of `UpdateItemDisplay`, and
    /// compares it with what the player has equipped, as the Pip-Boy's card does.
    fn paint_card(&mut self, painter: &Painter, snapshot: &ContainerMenuSnapshot<'_>) {
        if snapshot.quantity.is_some() {
            return;
        }
        let Some(stack) = snapshot.selected_stack(snapshot.focus) else {
            return;
        };
        let inventory = snapshot.player_inventory;
        let mut entries = card_model::entries(
            stack,
            counterpart(inventory, stack),
            inventory,
            snapshot.tagged_components,
        );
        card_model::set_weight_precision(&mut entries, CARD_WEIGHT_PRECISION);
        let card = &self.screen.card;
        let rules = &self.screen.pane(snapshot.focus).list.rules;
        let placed = card::plan(painter, &self.layout, card, rules, &entries);
        let mut canvas = Canvas {
            painter,
            art: &mut self.art,
            library: &self.art_library,
            tint: self.tint,
        };
        card::draw(
            &mut CardCanvas {
                painter,
                layout: &self.layout,
                art: &mut canvas,
            },
            card,
            rules,
            &entries,
            &placed,
        );
    }

    fn draw_pane(&mut self, painter: &Painter, snapshot: &ContainerMenuSnapshot<'_>, pane: Pane) {
        let tint = self.tint;
        let layout = &self.layout;
        let screen = &self.screen;
        let PaneLayout {
            list,
            header,
            frame,
            bar_clip,
            icons,
            icon_scales,
        } = screen.pane(pane);
        let title = screen.filters.header(pane, snapshot.filter(pane));
        let text_width = frame.paint_chrome(painter, header, title, tint);
        self.header_widths[index(pane)] = text_width;
        let mut canvas = Canvas {
            painter,
            art: &mut self.art,
            library: &self.art_library,
            tint,
        };
        if snapshot.focus == pane {
            let colour = header.arrow_shade.colour(tint);
            canvas.draw_fixed_affine(
                FixedArt::ContainerHeaderArrow,
                0,
                &header.left_arrow,
                colour,
            );
            canvas.draw_fixed_affine(
                FixedArt::ContainerHeaderArrow,
                0,
                &header.right_arrow_after(text_width),
                colour,
            );
        }
        let stacks = snapshot.stacks(pane);
        let view = ListView::new(list, stacks.len()).bar_painted_by_rows();
        let state = self.lists[index(pane)];
        let mut markers = Vec::new();
        let list_tint = if snapshot.stealing && pane == Pane::Container {
            warning_tint(tint)
        } else {
            tint
        };
        state.paint(painter, list_tint, &view, |painter, row| {
            if let Some(colour) = list.bar_colour(row.selected, row.alpha, list_tint) {
                let bar = translation(row.origin).then(bar_clip);
                canvas.draw_fixed_affine(FixedArt::ContainerEntryBorder, 0, &bar, colour);
            }
            let stack = &stacks[row.index];
            let shown = list_entry_text(
                &list.rules,
                layout,
                &screen.count_suffix,
                &stack.name,
                stack.count,
            );
            let flags = EntryFlags {
                legendary: stack.legendary,
                favourite: stack.favourite.is_some(),
                search: false,
                equipped: stack.equipped,
            };
            markers.extend(icons.paint_row(painter, list, row, &shown, flags));
        });
        for (icon, at, colour) in markers {
            let Some(art) = marker_art(icon) else {
                tracing::error!("the container screen has no art for the row marker {icon:?}");
                continue;
            };
            let scale = icon_scales
                .iter()
                .find_map(|(scaled, scale)| (*scaled == icon).then_some(*scale))
                .unwrap_or(Vec2::splat(1.0));
            let matrix = Matrix {
                a: scale.x,
                d: scale.y,
                tx: at.x,
                ty: at.y,
                ..Matrix::IDENTITY
            };
            canvas.draw_fixed_affine(art, 0, &matrix, colour);
        }
        state.paint_arrows(&mut canvas, &view);
    }

    /// Paints the hints in the screen-space hint bar, over everything else.
    fn paint_hints(&self, ctx: &egui::Context, snapshot: &ContainerMenuSnapshot<'_>) {
        let hints = self.screen.hints.shown(HintInputs {
            focus: snapshot.focus,
            sort: snapshot.sort(snapshot.focus),
            quantity_open: snapshot.quantity.is_some(),
            stealing: snapshot.stealing,
        });
        let screen_points = self.window_px / ctx.pixels_per_point();
        let fit = self.hint_bar.fit(screen_points);
        ctx.set_transform_layer(hint_layer(), fit.transform);
        let painter = ctx.layer_painter(hint_layer()).with_clip_rect(fit.visible);
        self.hint_bar.paint(
            &painter,
            &self.layout,
            &fit,
            self.safe_zone,
            self.tint,
            &hints,
            self.seconds_open,
        );
    }
}

/// The card layer's scaling about the card's anchor, by `scale` on both axes.
fn card_scaling(anchor: Pos2, scale: f32) -> TSTransform {
    TSTransform::new(anchor.to_vec2() * (1.0 - scale), scale)
}

/// The container art of a row marker the entry decorations place. The tagged-for-search marker
/// has no state behind it on this screen and is never asked for.
fn marker_art(icon: Icon) -> Option<FixedArt> {
    match icon {
        Icon::Legendary => Some(FixedArt::ContainerLegendary),
        Icon::Favourite => Some(FixedArt::ContainerFavourite),
        _ => None,
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::sim::inventory::{
        Inventory, InventoryCategory, ItemDefinition, ItemDetails, ItemKind,
    };

    fn stacks(names: &[(&str, u32)]) -> Inventory {
        let mut inventory = Inventory::default();
        for (index, (name, count)) in names.iter().enumerate() {
            let definition = ItemDefinition {
                form_key: format!("0AE{index:03X}:Test.esm"),
                kind: ItemKind::Misc,
                editor_id: None,
                name: (*name).to_owned(),
                category: InventoryCategory::Misc,
                weight: 1.0,
                value: 1,
                details: ItemDetails::Misc,
            };
            inventory.add_units(&definition, *count).unwrap();
        }
        inventory
    }

    #[test]
    fn the_card_scales_alike_across_and_down_about_its_anchor() {
        let scaling = card_scaling(Pos2::new(700.0, 480.0), 0.7);

        assert_eq!(scaling * Pos2::new(700.0, 480.0), Pos2::new(700.0, 480.0));
        let corner = scaling * Pos2::new(600.0, 380.0);
        assert!((corner.x - 630.0).abs() < 1e-3, "{corner:?}");
        assert!((corner.y - 410.0).abs() < 1e-3, "{corner:?}");
    }

    fn texts(output: &egui::FullOutput) -> Vec<String> {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }

    /// The screen built from the install's movie, art and fonts.
    pub(in crate::rendering::container_menu) fn installed_screen() -> ContainerMenuScreen {
        let install = std::env::var(crate::assets::INSTALL_DIR_VAR).expect("OPENFO4_INSTALL_DIR");
        let assets = std::path::PathBuf::from(&install).join(crate::assets::layout::ASSETS_DIR);
        let layout = Arc::new(crate::ui_layout::test_support::installed_layout());
        let art = Arc::new(ArtLibrary::load(&assets).unwrap());
        let fonts = PipBoyFonts::load(std::path::Path::new(&crate::assets::layout::fonts_dir(
            &assets.to_string_lossy(),
        )))
        .unwrap();
        let tint = crate::rendering::ui_colour::UiTint {
            color: [0.1, 1.0, 0.2],
            opacity: 1.0,
        };
        let colours = crate::rendering::ui_colour::UiColours::new(tint, tint);
        ContainerMenuScreen::new(fonts, art, layout, &colours, SafeZone { x: 0.0, y: 0.0 }).unwrap()
    }

    /// The installed movie, art and fonts paint both panes, the headers, the weight and caps line
    /// and the hint bar.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents, art and fonts"]
    fn the_installed_screen_paints_both_panes_their_headers_and_the_hints() {
        let mut screen = installed_screen();
        let layout = Arc::clone(&screen.layout);
        let translated = |key: &str| layout.translate_text(key).unwrap();
        let hint = |key: &str| translated(key).to_uppercase();
        let player = stacks(&[("Flux Gizmo", 3)]);
        let container = stacks(&[("Quill Sprocket", 1), ("Zeta Coil", 12)]);
        let snapshot =
            ContainerMenuSnapshot::fixture("Test Bin", Pane::Container, &player, &container.items);

        let mut frame = screen.paint_frame(Vec2::new(1280.0, 720.0), &snapshot, 10.0);
        frame.output.textures_delta.clear();

        let shown = texts(&frame.output);
        for expected in [
            translated("$INVENTORYMine"),
            "TEST BIN".to_owned(),
            "Flux Gizmo (3)".to_owned(),
            "Quill Sprocket".to_owned(),
            "Zeta Coil (12)".to_owned(),
            "37/210".to_owned(),
            "120".to_owned(),
            hint("$TAKE"),
            hint("$TAKE ALL"),
            hint("$EXIT"),
        ] {
            assert!(shown.contains(&expected), "{expected} in {shown:?}");
        }

        let weight = translated("$wt");
        assert!(
            shown.contains(&weight),
            "the card shows its rows: {shown:?}"
        );

        let mut asking = snapshot.clone();
        let mut quantity = crate::sim::quantity::Quantity::new(container.items[1].id, 12, 1);
        quantity.set(7);
        asking.quantity = Some(crate::sim::container_menu::QuantityPrompt {
            pane: Pane::Container,
            quantity,
        });
        let mut frame = screen.paint_frame(Vec2::new(1280.0, 720.0), &asking, 10.0);
        frame.output.textures_delta.clear();

        let shown = texts(&frame.output);
        for expected in [
            translated("$QUANTITY"),
            "7".to_owned(),
            "37/210".to_owned(),
            hint("$ACCEPT"),
            hint("$CANCEL"),
        ] {
            assert!(shown.contains(&expected), "{expected} in {shown:?}");
        }
        assert!(
            !shown.iter().any(|text| *text == hint("$TAKE ALL")),
            "{shown:?}"
        );
        assert!(!shown.contains(&weight), "the card hides: {shown:?}");
    }

    /// The weight and caps boxes are in the document's display list over the pane's bracket
    /// background (depths 16 and 18 against 1), but the original draws the pane's dim over them.
    /// Measured at 1600x900 over the same world: the bar's green is 56 in the original, the box
    /// then the dim, and 84 when the box is painted over the dim.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents, art and fonts"]
    fn the_installed_screen_paints_the_weight_and_caps_boxes_before_the_player_panel_fill() {
        let mut screen = installed_screen();
        let player = stacks(&[("Flux Gizmo", 3)]);
        let container = stacks(&[("Quill Sprocket", 1)]);
        let snapshot =
            ContainerMenuSnapshot::fixture("Test Bin", Pane::Container, &player, &container.items);
        let boxes = [&screen.screen.info.weight_box, &screen.screen.info.caps_box]
            .map(|shape| shape.fill_bounds().expect("the box has a fill"));
        let panel_fill = crate::rendering::scaleform::paint::panel_fill(screen.tint);

        let mut frame = screen.paint_frame(WINDOW_PX, &snapshot, 10.0);
        frame.output.textures_delta.clear();

        let rects: Vec<(Rect, Color32)> = frame
            .output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) => Some((rect.rect, rect.fill)),
                _ => None,
            })
            .collect();
        for shown in boxes {
            let panel = rects
                .iter()
                .position(|(rect, fill)| *fill == panel_fill && rect.contains_rect(shown))
                .expect("the player's panel is filled under the box");
            let at = rects
                .iter()
                .position(|(rect, _)| *rect == shown)
                .expect("the box is painted");
            assert!(at < panel, "box at {at}, panel fill at {panel}");
        }
    }

    const WINDOW_PX: Vec2 = Vec2::new(1280.0, 720.0);

    /// The stage position of the arrow's tip in `frame`: the arrow is the last shape painted, its
    /// white fill the last path, whose bounds start at the tip (read from the movie's shape).
    fn cursor_tip(frame: &PaintedFrame) -> Pos2 {
        let last = frame.output.shapes.last().expect("the frame paints shapes");
        let egui::Shape::Path(path) = &last.shape else {
            panic!("the last shape is not the arrow's fill: {:?}", last.shape);
        };
        Rect::from_points(&path.points).min - frame.fit.origin_points()
    }

    fn moved_to(x: f64, y: f64) -> WindowEvent {
        WindowEvent::CursorMoved {
            device_id: winit::event::DeviceId::dummy(),
            position: winit::dpi::PhysicalPosition::new(x, y),
        }
    }

    fn assert_near(actual: Pos2, expected: Pos2) {
        assert!(
            (actual - expected).length() < 1e-2,
            "{actual:?} is not {expected:?}"
        );
    }

    fn pressed_left() -> WindowEvent {
        WindowEvent::MouseInput {
            device_id: winit::event::DeviceId::dummy(),
            state: ElementState::Pressed,
            button: MouseButton::Left,
        }
    }

    /// A click without a move after the screen reopens hits nothing: the arrow is at rest and the
    /// pointer is on no row, though the last pointer of the previous session stood on one.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents, art and fonts"]
    fn the_installed_screen_hits_nothing_on_a_click_after_reopening_until_the_pointer_moves() {
        let mut screen = installed_screen();
        let player = stacks(&[("Flux Gizmo", 3)]);
        let container = stacks(&[("Quill Sprocket", 1), ("Zeta Coil", 12)]);
        let snapshot =
            ContainerMenuSnapshot::fixture("Test Bin", Pane::Container, &player, &container.items);
        screen.begin_session();
        let on_row = screen
            .row_window_px(Pane::Container, 0, &snapshot)
            .expect("the first row is shown");
        let mut actions = Vec::new();
        screen.handle_window_event(
            &moved_to(f64::from(on_row.x), f64::from(on_row.y)),
            &snapshot,
            &mut actions,
        );

        screen.begin_session();
        actions.clear();
        screen.handle_window_event(&pressed_left(), &snapshot, &mut actions);

        assert_eq!(actions.len(), 0);
    }

    /// The arrow is drawn on top at the movie's rest position when the screen opens, follows the
    /// pointer once it moves, stays through the wheel and returns to rest when the screen opens
    /// again.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents, art and fonts"]
    fn the_installed_screen_draws_the_arrow_at_rest_then_at_the_pointer() {
        let mut screen = installed_screen();
        let rest = screen.cursor.rest();
        let player = stacks(&[("Flux Gizmo", 3)]);
        let container = stacks(&[("Quill Sprocket", 1)]);
        let snapshot =
            ContainerMenuSnapshot::fixture("Test Bin", Pane::Container, &player, &container.items);
        let paint = |screen: &mut ContainerMenuScreen| {
            let mut frame = screen.paint_frame(WINDOW_PX, &snapshot, 10.0);
            frame.output.textures_delta.clear();
            frame
        };
        screen.begin_session();
        assert_near(cursor_tip(&paint(&mut screen)), rest);

        let mut actions = Vec::new();
        screen.handle_window_event(&moved_to(800.0, 450.0), &snapshot, &mut actions);
        assert_near(
            cursor_tip(&paint(&mut screen)),
            screen.fit().window_to_stage(Pos2::new(800.0, 450.0)),
        );

        let wheel = WindowEvent::MouseWheel {
            device_id: winit::event::DeviceId::dummy(),
            delta: winit::event::MouseScrollDelta::LineDelta(0.0, 1.0),
            phase: winit::event::TouchPhase::Moved,
        };
        screen.handle_window_event(&wheel, &snapshot, &mut actions);
        assert_near(
            cursor_tip(&paint(&mut screen)),
            screen.fit().window_to_stage(Pos2::new(800.0, 450.0)),
        );

        screen.begin_session();
        assert_near(cursor_tip(&paint(&mut screen)), rest);
    }

    /// The arrow stays on the pointer's place in the stage when the window is resized with the
    /// pointer still, and returns to rest when the pointer leaves the window.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents, art and fonts"]
    fn the_installed_arrow_follows_the_pointer_through_a_resized_window() {
        let mut screen = installed_screen();
        let player = stacks(&[("Flux Gizmo", 3)]);
        let container = stacks(&[("Quill Sprocket", 1)]);
        let snapshot =
            ContainerMenuSnapshot::fixture("Test Bin", Pane::Container, &player, &container.items);
        screen.begin_session();
        let mut actions = Vec::new();
        screen.handle_window_event(&moved_to(800.0, 450.0), &snapshot, &mut actions);

        let resized = Vec2::new(1600.0, 900.0);
        let mut frame = screen.paint_frame(resized, &snapshot, 10.0);
        frame.output.textures_delta.clear();
        assert_near(
            cursor_tip(&frame),
            frame.fit.window_to_stage(Pos2::new(800.0, 450.0)),
        );

        screen.handle_window_event(
            &WindowEvent::CursorLeft {
                device_id: winit::event::DeviceId::dummy(),
            },
            &snapshot,
            &mut actions,
        );
        let mut frame = screen.paint_frame(resized, &snapshot, 10.0);
        frame.output.textures_delta.clear();
        assert_near(cursor_tip(&frame), screen.cursor.rest());
    }

    /// The arrow's white fill is the menu's tint and its outline is black, as the movie's fills
    /// are white and black.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents, art and fonts"]
    fn the_installed_arrow_is_the_tint_with_a_black_outline() {
        let mut screen = installed_screen();
        let player = stacks(&[("Flux Gizmo", 3)]);
        let container = stacks(&[("Quill Sprocket", 1)]);
        let snapshot =
            ContainerMenuSnapshot::fixture("Test Bin", Pane::Container, &player, &container.items);

        let mut frame = screen.paint_frame(WINDOW_PX, &snapshot, 10.0);
        frame.output.textures_delta.clear();

        let fills: Vec<Color32> = frame
            .output
            .shapes
            .iter()
            .rev()
            .take(2)
            .map(|clipped| match &clipped.shape {
                egui::Shape::Path(path) => path.fill,
                other => panic!("not an arrow fill: {other:?}"),
            })
            .collect();
        assert_eq!(fills, [screen.tint, Color32::BLACK]);
    }

    /// The fallback colour each text of `output` is painted with, by its text.
    fn text_colours(output: &egui::FullOutput) -> Vec<(String, Color32)> {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => {
                    Some((text.galley.text().to_owned(), text.fallback_color))
                }
                _ => None,
            })
            .collect()
    }

    /// A container not the player's has its accept hint read the steal text and its pane drawn in
    /// the warning colour, the player's pane and the hints other than accept as ever.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents, art and fonts"]
    fn the_installed_screen_draws_a_stolen_from_container_in_the_warning_colour_with_the_steal_hint()
     {
        let mut screen = installed_screen();
        let layout = Arc::clone(&screen.layout);
        let hint = |key: &str| layout.translate_text(key).unwrap().to_uppercase();
        let player = stacks(&[("Flux Gizmo", 3)]);
        let container = stacks(&[("Quill Sprocket", 1), ("Zeta Coil", 12)]);
        let mut snapshot =
            ContainerMenuSnapshot::fixture("Test Bin", Pane::Container, &player, &container.items);
        snapshot.stealing = true;

        let mut frame = screen.paint_frame(Vec2::new(1280.0, 720.0), &snapshot, 10.0);
        frame.output.textures_delta.clear();

        let shown = texts(&frame.output);
        assert!(shown.contains(&hint("$STEAL")), "{shown:?}");
        assert!(!shown.contains(&hint("$TAKE")), "{shown:?}");
        assert!(shown.contains(&hint("$TAKE ALL")), "{shown:?}");
        let colours = text_colours(&frame.output);
        let colour_of = |text: &str| {
            colours
                .iter()
                .find_map(|(shown, colour)| (shown == text).then_some(*colour))
                .unwrap_or_else(|| panic!("{text} in {colours:?}"))
        };
        assert_eq!(colour_of("Zeta Coil (12)"), warning_tint(screen.tint));
        assert_ne!(colour_of("Flux Gizmo (3)"), warning_tint(screen.tint));
        assert_ne!(colour_of("TEST BIN"), warning_tint(screen.tint));
    }

    #[test]
    fn the_warning_tint_is_the_warning_colour_at_the_screen_tints_alpha() {
        let [r, g, b] = WARNING_RGB;

        assert_eq!(
            warning_tint(Color32::from_rgba_unmultiplied(10, 20, 30, 128)),
            Color32::from_rgba_unmultiplied(r, g, b, 128)
        );
        assert_eq!(warning_tint(Color32::WHITE), Color32::from_rgb(r, g, b));
    }
}
