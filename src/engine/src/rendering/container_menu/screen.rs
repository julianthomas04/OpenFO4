//! The container screen without the GPU: its two lists, headers, weight and caps line and hint
//! bar painted into an egui context from a [`ContainerMenuSnapshot`], and the pointer and wheel
//! turned into [`ScreenAction`]s. The sim owns the selection; the lists follow it and keep their
//! own scroll position, which depends on the rows' geometry.

use std::sync::Arc;

use egui::emath::TSTransform;
use egui::{Color32, Id, LayerId, Order, Painter, Pos2, RawInput, Rect, Vec2};
use winit::event::{ElementState, MouseButton, WindowEvent};

use super::hints::HintInputs;
use super::input::{ScreenAction, wheel_step};
use super::layout::{ContainerMenuLayout, PaneLayout};
use super::texts::caps_text;
use crate::assets::pipboy_art::{ArtLibrary, FixedArt};
use crate::game_flow::WheelAccumulator;
use crate::rendering::game_settings::SafeZone;
use crate::rendering::pipboy::input::wheel_notches;
use crate::rendering::pipboy::pages::inv::entry_text::list_entry_text;
use crate::rendering::pipboy::stage::StageFit;
use crate::rendering::scaleform::art::{ArtCache, ArtCanvas};
use crate::rendering::scaleform::fonts::PipBoyFonts;
use crate::rendering::scaleform::hint_bar::HintBarLayout;
use crate::rendering::scaleform::nav_input::NavInput;
use crate::rendering::scaleform::paint::draw_sprite_affine;
use crate::rendering::scaleform::scrolling_list::{ListState, ListView};
use crate::rendering::ui_colour::{UiColourSet, UiColours};
use crate::sim::container_menu::{ContainerMenuSnapshot, Pane};
use crate::ui_layout::values::Matrix;
use crate::ui_layout::{UiLayout, UiLayoutError};

const LAYER_NAME: &str = "container-menu";
const HINT_LAYER_NAME: &str = "container-menu-hints";
const PANES: [Pane; 2] = [Pane::Player, Pane::Container];

fn layer() -> LayerId {
    LayerId::new(Order::Foreground, Id::new(LAYER_NAME))
}

fn hint_layer() -> LayerId {
    LayerId::new(Order::Foreground, Id::new(HINT_LAYER_NAME))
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
    /// The cursor in window pixels, once it moved over the window.
    cursor_px: Option<Pos2>,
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
            cursor_px: None,
            wheel: WheelAccumulator::default(),
            seconds_open: 0.0,
        })
    }

    pub fn hints(&self) -> &super::hints::HintLayout {
        &self.screen.hints
    }

    pub fn sounds(&self) -> &super::sounds::ScreenSounds {
        &self.screen.sounds
    }

    pub fn context(&self) -> &egui::Context {
        &self.ctx
    }

    /// Called when the screen opens: the lists start at their top, the wheel without a remainder.
    pub fn begin_session(&mut self) {
        self.lists = [ListState::default(); 2];
        self.wheel.reset();
        self.seconds_open = 0.0;
    }

    pub fn set_window_size(&mut self, window_px: Vec2) {
        self.window_px = window_px;
    }

    fn fit(&self) -> StageFit {
        StageFit::new(self.screen.stage, self.window_px, 1.0)
    }

    /// The menu clip's space for a stage position: the stage less the intro's offset.
    fn menu_point(&self, stage: Pos2) -> Pos2 {
        stage - self.screen.intro.at(self.seconds_open).0
    }

    fn view<'a>(&'a self, pane: Pane, snapshot: &ContainerMenuSnapshot<'_>) -> ListView<'a> {
        ListView::new(&self.screen.pane(pane).list, snapshot.stacks(pane).len())
            .bar_painted_by_rows()
    }

    /// Brings each list's shown selection and scroll position to the sim's selection.
    fn follow_selection(&mut self, snapshot: &ContainerMenuSnapshot<'_>) {
        for pane in PANES {
            let mut state = self.lists[index(pane)];
            let view = self.view(pane, snapshot);
            state.invalidate(&view);
            if !snapshot.stacks(pane).is_empty() {
                state.select(&view, snapshot.selected(pane));
            }
            self.lists[index(pane)] = state;
        }
    }

    /// Turns a window event into the screen's actions: the pointer resting on a row points the
    /// screen at it, a click on a row transfers it, a click on a scroll arrow scrolls, the wheel
    /// moves the selection. Keys are not handled here. Returns whether the event was the screen's.
    pub fn handle_window_event(
        &mut self,
        event: &WindowEvent,
        snapshot: &ContainerMenuSnapshot<'_>,
        actions: &mut Vec<ScreenAction>,
    ) -> bool {
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_px = Some(Pos2::new(position.x as f32, position.y as f32));
                if let Some(at) = self.pointer() {
                    self.offer_to_lists(at, false, snapshot, actions);
                }
                true
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                if let Some(at) = self.pointer() {
                    self.offer_to_lists(at, true, snapshot, actions);
                }
                true
            }
            WindowEvent::MouseInput { .. } | WindowEvent::CursorEntered { .. } => true,
            WindowEvent::CursorLeft { .. } => {
                self.cursor_px = None;
                true
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if let Some(steps) = self.wheel.push(wheel_notches(*delta)) {
                    actions.push(ScreenAction::Move(wheel_step(steps)));
                }
                true
            }
            _ => false,
        }
    }

    /// The cursor in the menu clip's space.
    fn pointer(&self) -> Option<Pos2> {
        let stage = self.fit().window_to_stage(self.cursor_px?);
        Some(self.menu_point(stage))
    }

    /// The pointer at `at` over the lists: resting on a row points the screen at it (whichever
    /// pane has the focus), a click on a row transfers it, and a click elsewhere reaches the
    /// list's scroll arrows.
    fn offer_to_lists(
        &mut self,
        at: Pos2,
        clicked: bool,
        snapshot: &ContainerMenuSnapshot<'_>,
        actions: &mut Vec<ScreenAction>,
    ) {
        self.follow_selection(snapshot);
        for pane in PANES {
            let mut state = self.lists[index(pane)];
            let view = self.view(pane, snapshot);
            match state.row_at(&view, at) {
                Some(row) => {
                    actions.push(ScreenAction::PointAt(pane, row));
                    if clicked {
                        actions.push(ScreenAction::Transfer);
                    }
                }
                None if clicked => {
                    state.handle(NavInput::Clicked(at), &view);
                }
                None => {}
            }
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
        let fit = self.fit();
        let (offset, alpha) = self.screen.intro.at(seconds_open);
        self.art.set_scale(fit.scale);
        self.ctx.set_pixels_per_point(fit.scale);
        self.ctx.set_transform_layer(
            layer(),
            TSTransform::from_translation(fit.origin_points() + offset),
        );
        let raw_input = RawInput {
            screen_rect: Some(fit.screen_rect_points(window_px)),
            ..RawInput::default()
        };
        let ctx = self.ctx.clone();
        let output = ctx.run_ui(raw_input, |_ui| {
            let mut painter = ctx
                .layer_painter(layer())
                .with_clip_rect(Rect::from_min_size(Pos2::ZERO - offset, self.screen.stage));
            painter.multiply_opacity(alpha);
            self.draw(&painter, snapshot);
            self.paint_hints(&ctx, snapshot);
        });
        PaintedFrame { output, fit }
    }

    fn draw(&mut self, painter: &Painter, snapshot: &ContainerMenuSnapshot<'_>) {
        for pane in PANES {
            self.draw_pane(painter, snapshot, pane);
        }
        let info = &self.screen.info;
        info.weight_box.paint(painter, self.tint);
        info.caps_box.paint(painter, self.tint);
        let weight = self
            .screen
            .weight
            .text(snapshot.carried_weight, snapshot.carry_capacity);
        info.weight.paint(painter, &weight, self.tint);
        info.caps
            .paint(painter, &caps_text(snapshot.caps), self.tint);
    }

    fn draw_pane(&mut self, painter: &Painter, snapshot: &ContainerMenuSnapshot<'_>, pane: Pane) {
        let tint = self.tint;
        let layout = &self.layout;
        let screen = &self.screen;
        let PaneLayout {
            list,
            header,
            bracket,
            bar_clip,
        } = screen.pane(pane);
        bracket.paint(painter, tint);
        let title = match pane {
            Pane::Player => screen.headers.player.clone(),
            Pane::Container => screen.headers.container(snapshot.name),
        };
        let painted = header.text.paint(painter, &title, tint);
        let mut canvas = Canvas {
            painter,
            art: &mut self.art,
            library: &self.art_library,
            tint,
        };
        if snapshot.focus == pane {
            let colour = header.arrow_shade.colour(tint);
            let width = painted.run.1 - painted.run.0;
            canvas.draw_fixed_affine(
                FixedArt::ContainerHeaderArrow,
                0,
                &header.left_arrow,
                colour,
            );
            canvas.draw_fixed_affine(
                FixedArt::ContainerHeaderArrow,
                0,
                &header.right_arrow_after(width),
                colour,
            );
        }
        let stacks = snapshot.stacks(pane);
        let view = ListView::new(list, stacks.len()).bar_painted_by_rows();
        let state = self.lists[index(pane)];
        state.paint(painter, tint, &view, |painter, row| {
            if let Some(colour) = list.bar_colour(row.selected, row.alpha, tint) {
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
            list.paint_text(painter, row, &shown);
        });
        state.paint_arrows(&mut canvas, &view);
    }

    /// Paints the hints in the screen-space hint bar, over everything else.
    fn paint_hints(&self, ctx: &egui::Context, snapshot: &ContainerMenuSnapshot<'_>) {
        let hints = self.screen.hints.shown(HintInputs {
            focus: snapshot.focus,
            player_has_stacks: !snapshot.player.is_empty(),
            container_has_stacks: !snapshot.container.is_empty(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::inventory::{
        Inventory, InventoryCategory, InventoryItem, ItemDefinition, ItemDetails, ItemKind,
    };

    fn stacks(names: &[(&str, u32)]) -> Vec<InventoryItem> {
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
        inventory.items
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

    /// The installed movie, art and fonts paint both panes, the headers, the weight and caps line
    /// and the hint bar.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents, art and fonts"]
    fn the_installed_screen_paints_both_panes_their_headers_and_the_hints() {
        let install = std::env::var(crate::assets::INSTALL_DIR_VAR).expect("OPENFO4_INSTALL_DIR");
        let assets = std::path::PathBuf::from(&install).join(crate::assets::layout::ASSETS_DIR);
        let layout = Arc::new(crate::ui_layout::test_support::installed_layout());
        let art = Arc::new(ArtLibrary::load(&assets).unwrap());
        let fonts = PipBoyFonts::load(std::path::Path::new(&crate::assets::layout::fonts_dir(
            &assets.to_string_lossy(),
        )))
        .unwrap();
        let colours = crate::rendering::ui_colour::UiColours::new(
            crate::rendering::ui_colour::UiTint {
                color: [0.1, 1.0, 0.2],
                opacity: 1.0,
            },
            crate::rendering::ui_colour::UiTint {
                color: [0.1, 1.0, 0.2],
                opacity: 1.0,
            },
        );
        let mut screen =
            ContainerMenuScreen::new(fonts, art, layout, &colours, SafeZone { x: 0.0, y: 0.0 })
                .unwrap();
        let player = stacks(&[("Flux Gizmo", 3)]);
        let container = stacks(&[("Quill Sprocket", 1), ("Zeta Coil", 12)]);
        let snapshot =
            ContainerMenuSnapshot::fixture("Test Bin", Pane::Container, &player, &container);

        let mut frame = screen.paint_frame(Vec2::new(1280.0, 720.0), &snapshot, 10.0);
        frame.output.textures_delta.clear();

        let shown = texts(&frame.output);
        for expected in [
            "MY INVENTORY",
            "Test Bin",
            "Flux Gizmo (3)",
            "Quill Sprocket",
            "Zeta Coil (12)",
            "37/210",
            "120",
            "TAKE",
            "EXIT",
        ] {
            assert!(
                shown.iter().any(|text| text == expected),
                "{expected} in {shown:?}"
            );
        }
    }
}
