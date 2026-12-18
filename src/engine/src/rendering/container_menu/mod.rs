//! The container transfer screen (`ContainerMenu` in its loot mode): a full-screen 2D overlay
//! painted with its own egui context over the world, the player's stacks on the left and the
//! container's on the right. Reads `sim::container_menu::ContainerMenuSnapshot`; what its keys,
//! pointer and wheel ask for comes out as `input::ScreenAction`s, which `controller` applies to
//! the sim, the container's lid and the sounds.
//!
//! Drawn from `ContainerMenu`'s layout document: both lists with their entry decorations
//! (`layout`), the panes' frames from `RepositionUpperBracketBars` (`frame`), the headers and
//! filters from `FilterInfoA` and `UpdateHeaderText` (`filters`), the weight and caps line from
//! `UpdateEncumbranceAndCaps` (`texts`) after the icons the pane places, drawn from the install's
//! art of the same shapes (`layout::check_info_icon_art`), the hint bar from the constructor's
//! `BSButtonHintData` and the getters' labels in the order `PopulateButtonBar` hands the hints
//! over (`hints`), the quantity menu from the `Shared.AS3.QuantityMenu` symbol (`quantity`), the
//! item card from the `Components.ItemCard` symbols scaled across by the constructor's
//! `ItemCard_mc.scaleX` (`screen`), the opening fade from the menu clip's track, and the
//! interface sounds the script plays by name (`sounds`).
//!
//! What the original was seen to do where the document is silent is a named default marked
//! "measured in the original" with its job (20261214-0953-cl_xfer_keys or
//! 20261214-1809-cl_xfer_click): the selection, filter and item press keys, the accept key in the
//! quantity menu and the equip hint's key doing nothing (`input`), the panes' quantity rule
//! (`sim::container_menu::WHOLE_STACK_PANE`), the hints that show (`hints::hint_shown`), the
//! card's `scaleX` applied down as well (`layout::card_scale`), its weight's decimals
//! (`screen::CARD_WEIGHT_PRECISION`) and the frame's computed ends (`frame`). What is neither in
//! the document nor measured is read in one named place each, marked "Assumption, unmeasured":
//! the quantity keys
//! (`input::QUANTITY_KEYS`, `hint_actions`, `quantity::wheel_step`), the lists' wheel
//! (`crate::rendering::wheel::selection_step`), the filter sounds' directions
//! (`sounds::SoundKeys::resolve`), the headers (`filters::FilterKeys::resolve`,
//! `filters::Filters::header`), the quantity menu's thumb and brackets
//! (`quantity::QuantityLayout`), the card's contents (`screen::ContainerMenuScreen::paint_card`),
//! a click on a row (`screen::ContainerMenuScreen::click_lists`), the pointer's hover
//! (`input::Hover`), the stage fit (`screen::STAGE_FRACTION`), the lid (`controller::move_lid`)
//! and the sim's own (`sim::container_menu`).
//!
//! Not drawn: the inspect hint's 3D item view (the hint shows and its key does nothing), the
//! tagged-for-search, best and barter row markers, the pickpocket line and the other modes of
//! the movie (stealing, pickpocket, companion, power armour, workbench).

mod controller;
mod filters;
mod frame;
mod hints;
pub mod input;
mod layout;
mod quantity;
mod screen;
mod sounds;
mod texts;

use std::path::Path;
use std::sync::Arc;

use egui::Vec2;
use winit::event::WindowEvent;

use controller::LidsOnFrameTime;
pub use controller::{LidClock, ScreenFeedback, ScreenNotices, ScreenWorld};
use input::{BindingError, KeyBindings, KeyEvent, ScreenKeys};
pub use layout::LAYOUT_KEYS;
use screen::ContainerMenuScreen;
pub use sounds::{ScreenSounds, SoundRecords, load_screen_sounds};

use crate::assets::layout as asset_layout;
use crate::assets::pipboy_art::ArtLibrary;
use crate::rendering::animated_objects::AnimatedObjects;
use crate::rendering::egui_pass::{EguiPass, EguiTarget};
use crate::rendering::game_settings::SafeZone;
use crate::rendering::gpu_profiler::{GpuPass, GpuProfiler};
use crate::rendering::hud::DisplayView;
use crate::rendering::scaleform::fonts::{FontError, PipBoyFonts};
use crate::rendering::scaleform::vignette::VignetteLayer;
use crate::rendering::ui_colour::UiColours;
use crate::sim::container_menu::{ContainerMenuRules, ContainerMenuSnapshot};
use crate::sim::quick_loot::{AimedContainer, LidMotion};
use crate::sim::{EntityId, SimWorld};
use crate::ui_layout::{UiLayout, UiLayoutError};

#[derive(Debug, thiserror::Error)]
pub enum ContainerMenuError {
    #[error(transparent)]
    Layout(#[from] UiLayoutError),
    #[error(transparent)]
    Fonts(#[from] FontError),
    #[error("container screen keys: {0}")]
    Keys(#[from] BindingError),
}

/// The screen as the frame loop sees it: the CPU screen, its keys, its egui renderer and the
/// interface sounds it plays.
pub struct ContainerMenuOverlay {
    screen: ContainerMenuScreen,
    keys: ScreenKeys,
    pass: EguiPass,
    /// The dim of the world behind the screen, which fades on its own clock and outlives the
    /// screen by its fade out.
    vignette: VignetteLayer,
    /// The frame time since the screen opened, which plays its intro; `None` while it is closed.
    seconds_open: Option<f64>,
    /// The interface sounds by record; each `None` while it is off.
    sound_records: SoundRecords,
    notices: ScreenNotices,
    lids: LidsOnFrameTime,
}

impl ContainerMenuOverlay {
    pub fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        asset_root: &str,
        art_library: Arc<ArtLibrary>,
        layout: Arc<UiLayout>,
        colours: &UiColours,
        safe_zone: SafeZone,
        notices: ScreenNotices,
    ) -> Result<Self, ContainerMenuError> {
        let fonts = PipBoyFonts::load(Path::new(&asset_layout::fonts_dir(asset_root)))?;
        let vignette = VignetteLayer::new(device, surface_format, &layout)?;
        let screen = ContainerMenuScreen::new(fonts, art_library, layout, colours, safe_zone)?;
        Ok(Self {
            keys: ScreenKeys::new(KeyBindings::resolve(screen.hints())?),
            screen,
            pass: EguiPass::in_display_space(device, surface_format),
            vignette,
            seconds_open: None,
            sound_records: SoundRecords::default(),
            notices,
            lids: LidsOnFrameTime::default(),
        })
    }

    /// Follows whether the screen is open: starts its clock and forgets the last session's list
    /// positions on opening.
    pub fn sync_open(&mut self, open: bool) {
        self.vignette.sync_open(open);
        match (open, self.seconds_open) {
            (true, None) => {
                self.seconds_open = Some(0.0);
                self.screen.begin_session();
            }
            (false, Some(_)) => self.seconds_open = None,
            _ => {}
        }
    }

    /// Advances the open screen's clock by the frame's own time, so its intro follows the frames
    /// a replay steps and not the wall clock.
    pub fn advance(&mut self, frame_dt: f32) {
        self.vignette.advance(frame_dt);
        if let Some(seconds) = &mut self.seconds_open {
            *seconds += f64::from(frame_dt.max(0.0));
        }
    }

    /// What the movie decides about the screen's lists, for the sim.
    pub fn rules(&self) -> ContainerMenuRules {
        self.screen.rules()
    }

    /// The interface sounds by the editor ids the movie names.
    pub fn sounds(&self) -> &ScreenSounds<String> {
        self.screen.sounds()
    }

    /// Lets the screen play its interface sounds, found by their records.
    pub fn set_sound_records(&mut self, records: SoundRecords) {
        self.sound_records = records;
    }

    /// Opens the screen on the container the quick-loot list looks into; the keys pressed before
    /// are not the screen's.
    pub fn open(&mut self, world: &mut ScreenWorld<'_>) -> ScreenFeedback {
        self.keys.forget_presses();
        let mut feedback = ScreenFeedback::default();
        controller::open(world, &mut feedback);
        self.follow_lids(&feedback);
        feedback
    }

    /// Runs the lids `feedback` set moving on the frame's own time.
    pub fn follow_lids(&mut self, feedback: &ScreenFeedback) {
        self.lids.follow_screen(feedback);
    }

    /// Has the lid of the container a quick-loot take just took from move as the sim asked, once
    /// the measured lag has passed.
    pub fn schedule_quick_loot_lid(&mut self, ref_key: &str, motion: LidMotion) {
        self.lids.schedule_quick_loot_take(ref_key, motion);
    }

    /// See [`LidsOnFrameTime::follow_aim`].
    pub fn follow_aim(&mut self, sim: &mut SimWorld, aimed: Option<AimedContainer>) {
        self.lids.follow_aim(sim, aimed);
    }

    /// Lets the frame's own time pass for the lids waiting to start, and starts those that are due.
    pub fn release_due_lids(&mut self, frame_dt: f32, lids: &mut AnimatedObjects) {
        self.lids.release_due(frame_dt, lids);
    }

    /// How far each clip advances this frame (see [`LidClock`]); `playing` tells whether a clip
    /// still plays.
    pub fn lid_clock(&mut self, playing: impl Fn(EntityId) -> bool) -> LidClock<'_> {
        self.lids.clock(playing)
    }

    /// Carries out what a key event asks of the open screen.
    pub fn handle_key(&mut self, event: KeyEvent, world: &mut ScreenWorld<'_>) -> ScreenFeedback {
        let mut feedback = ScreenFeedback::default();
        let quantity_open = world
            .sim
            .container_menu()
            .is_some_and(|menu| menu.quantity.is_some());
        if let Some(action) = self.keys.action(event, quantity_open) {
            controller::apply(
                action,
                world,
                &self.sound_records,
                &self.notices,
                &mut feedback,
            );
        }
        self.follow_lids(&feedback);
        feedback
    }

    /// Takes a pointer or wheel event and carries out what it asks; returns whether it was the
    /// screen's.
    pub fn handle_window_event(
        &mut self,
        event: &WindowEvent,
        world: &mut ScreenWorld<'_>,
    ) -> (bool, ScreenFeedback) {
        let (consumed, feedback) = act_on_window_event(
            &mut self.screen,
            event,
            world,
            &self.sound_records,
            &self.notices,
        );
        self.follow_lids(&feedback);
        (consumed, feedback)
    }

    pub fn set_window_size(&mut self, width: u32, height: u32) {
        self.screen
            .set_window_size(Vec2::new(width as f32, height as f32));
    }

    /// Draws the dim of the world, which goes under the screen and shows while the screen is open
    /// and for the vignette's fade out after it.
    pub fn render_vignette(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: DisplayView<'_>,
        size_in_pixels: [u32; 2],
        profiler: &GpuProfiler,
    ) {
        self.vignette
            .render(device, queue, encoder, view, size_in_pixels, profiler);
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "one call per frame, as the Pip-Boy's"
    )]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: DisplayView<'_>,
        size_in_pixels: [u32; 2],
        profiler: &GpuProfiler,
        snapshot: &ContainerMenuSnapshot<'_>,
    ) {
        let seconds_open = self.seconds_open.unwrap_or(0.0);
        let window_px = Vec2::new(size_in_pixels[0] as f32, size_in_pixels[1] as f32);
        let frame = self.screen.paint_frame(window_px, snapshot, seconds_open);
        let target = EguiTarget {
            label: "Container Menu Pass",
            view: view.0,
            size_in_pixels,
            pixels_per_point: frame.fit.scale,
            profiled_as: GpuPass::Hud,
            clear: None,
        };
        self.pass.draw(
            device,
            queue,
            encoder,
            profiler,
            &target,
            self.screen.context(),
            frame.output,
        );
    }
}

/// Carries out what a pointer or wheel event asks of the open screen; returns whether the event
/// was the screen's.
fn act_on_window_event(
    screen: &mut ContainerMenuScreen,
    event: &WindowEvent,
    world: &mut ScreenWorld<'_>,
    sounds: &SoundRecords,
    notices: &ScreenNotices,
) -> (bool, ScreenFeedback) {
    let mut feedback = ScreenFeedback::default();
    let Some(snapshot) = world.sim.container_menu() else {
        return (false, feedback);
    };
    let mut actions = Vec::new();
    let consumed = screen.handle_window_event(event, &snapshot, &mut actions);
    for action in actions {
        controller::apply(action, world, sounds, notices, &mut feedback);
    }
    (consumed, feedback)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::platform::window_routing::InputTarget;
    use crate::rendering::animated_objects::AnimatedObjects;
    use crate::rendering::quick_loot_input::{LIVE, ListWheel, feed_wheel};
    use crate::rendering::shot::replay::{MouseAction, inject_mouse};
    use crate::sim::SimWorld;
    use crate::sim::container_menu::Pane;
    use crate::sim::container_menu::tests::{
        GIZMO, PISTOL, SPROCKET, entry, world_looking_into_with,
    };
    use crate::sim::menu::Menu;

    const WINDOW_PX: Vec2 = Vec2::new(1600.0, 900.0);

    /// The game with the transfer screen as the menu it routes window events to, and the
    /// quick-loot list's wheel behind it; the menu list's scroll is recorded.
    struct OpenScreen {
        screen: ContainerMenuScreen,
        sim: SimWorld,
        lids: AnimatedObjects,
        quick_loot_wheel: ListWheel,
        menu_scrolled: Vec<f32>,
    }

    impl OpenScreen {
        fn new(screen: ContainerMenuScreen, sim: SimWorld) -> Self {
            Self {
                screen,
                sim,
                lids: AnimatedObjects::default(),
                quick_loot_wheel: ListWheel::default(),
                menu_scrolled: Vec::new(),
            }
        }
    }

    impl InputTarget for OpenScreen {
        fn open_menu(&self) -> Option<Menu> {
            self.sim.open_menu()
        }

        fn handle_menu_event(&mut self, menu: Menu, event: &WindowEvent) -> bool {
            assert_eq!(menu, Menu::Container);
            let mut world = ScreenWorld {
                sim: &mut self.sim,
                lids: &mut self.lids,
            };
            let notices = ScreenNotices {
                cant_store: Arc::from(""),
            };
            act_on_window_event(
                &mut self.screen,
                event,
                &mut world,
                &SoundRecords::default(),
                &notices,
            )
            .0
        }

        fn observe_pipboy_event(&mut self, _event: &WindowEvent) {}

        fn handle_pointer_moved(&mut self, _x: f64, _y: f64) {}

        fn handle_wheel(&mut self, lines: f32) {
            feed_wheel(
                &mut self.quick_loot_wheel,
                lines,
                LIVE,
                &mut self.sim,
                |lines| self.menu_scrolled.push(lines),
            );
        }
    }

    /// The transfer screen on a bin of 2 gizmos opens on the container's pane; a replayed pointer
    /// on the player's only row gives that pane the focus.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents, art and fonts"]
    fn a_replayed_pointer_over_the_players_list_gives_the_container_screen_focus_to_it() {
        let mut sim = world_looking_into_with(vec![entry(GIZMO, 2)], None);
        sim.open_container_menu().unwrap();
        let mut screen = screen::tests::installed_screen();
        let snapshot = sim.container_menu().unwrap();
        assert_eq!(snapshot.focus, Pane::Container);
        let mut frame = screen.paint_frame(WINDOW_PX, &snapshot, 10.0);
        frame.output.textures_delta.clear();
        let at = screen.row_window_px(Pane::Player, 0, &snapshot).unwrap();
        let mut game = OpenScreen::new(screen, sim);

        inject_mouse(
            &mut game,
            MouseAction::Pointer {
                x: f64::from(at.x),
                y: f64::from(at.y),
            },
        );

        assert_eq!(game.sim.container_menu().unwrap().focus, Pane::Player);
    }

    fn point(game: &mut OpenScreen, at: egui::Pos2) {
        inject_mouse(
            game,
            MouseAction::Pointer {
                x: f64::from(at.x),
                y: f64::from(at.y),
            },
        );
    }

    fn selection(game: &OpenScreen) -> (Pane, Option<usize>) {
        let menu = game.sim.container_menu().unwrap();
        (menu.focus, menu.selected(menu.focus))
    }

    /// A pointer resting on the bin's first row leaves the selection the keys moved to the second
    /// row when it moves within the row or off both lists, and selects the row it enters.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents, art and fonts"]
    fn the_pointer_selects_a_row_only_when_it_enters_it() {
        let mut sim = world_looking_into_with(vec![entry(GIZMO, 1), entry(SPROCKET, 1)], None);
        sim.open_container_menu().unwrap();
        let mut screen = screen::tests::installed_screen();
        let snapshot = sim.container_menu().unwrap();
        let mut frame = screen.paint_frame(WINDOW_PX, &snapshot, 10.0);
        frame.output.textures_delta.clear();
        let first = screen.row_window_px(Pane::Container, 0, &snapshot).unwrap();
        let player_row = screen.row_window_px(Pane::Player, 0, &snapshot).unwrap();
        let mut game = OpenScreen::new(screen, sim);
        point(&mut game, first);
        assert!(game.sim.move_container_menu_selection(1));

        point(&mut game, first + egui::Vec2::new(1.0, 0.0));
        assert_eq!(selection(&game), (Pane::Container, Some(1)), "a nudge");
        point(&mut game, egui::Pos2::new(1.0, 1.0));
        assert_eq!(
            selection(&game),
            (Pane::Container, Some(1)),
            "off the lists"
        );

        point(&mut game, player_row);
        assert_eq!(selection(&game), (Pane::Player, Some(0)));
    }

    /// A pointer resting on the bin's second row while the keys select the first row and move its
    /// stack out, which brings the third stack under the pointer, leaves the selection on the
    /// first row when it moves within the row.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents, art and fonts"]
    fn a_stack_the_keys_brought_under_the_resting_pointer_is_not_entered() {
        let mut sim = world_looking_into_with(
            vec![entry(GIZMO, 1), entry(SPROCKET, 1), entry(PISTOL, 1)],
            None,
        );
        sim.open_container_menu().unwrap();
        let mut screen = screen::tests::installed_screen();
        let snapshot = sim.container_menu().unwrap();
        let mut frame = screen.paint_frame(WINDOW_PX, &snapshot, 10.0);
        frame.output.textures_delta.clear();
        let second = screen.row_window_px(Pane::Container, 1, &snapshot).unwrap();
        let mut game = OpenScreen::new(screen, sim);
        point(&mut game, second);
        assert_eq!(selection(&game), (Pane::Container, Some(1)));
        assert!(game.sim.move_container_menu_selection(-1));
        game.sim.transfer_container_menu_selection().unwrap();

        point(&mut game, second + egui::Vec2::new(1.0, 0.0));

        assert_eq!(selection(&game), (Pane::Container, Some(0)));
    }

    /// With the transfer screen open on a bin of a gizmo and a sprocket, a replayed wheel notch
    /// towards the user is the screen's: it moves the bin's selection down, and the game's own
    /// wheel handler behind the screen never sees it, which would scroll the menu list, as the
    /// quick-loot list takes no input under an open menu.
    #[test]
    #[ignore = "needs OPENFO4_INSTALL_DIR with the installer's layout documents, art and fonts"]
    fn the_open_transfer_screen_takes_the_wheel_from_the_games_own_wheel_handler() {
        let mut sim = world_looking_into_with(vec![entry(GIZMO, 1), entry(SPROCKET, 1)], None);
        sim.open_container_menu().unwrap();
        let mut game = OpenScreen::new(screen::tests::installed_screen(), sim);

        inject_mouse(&mut game, MouseAction::Wheel { lines: -1.0 });

        assert_eq!(selection(&game), (Pane::Container, Some(1)));
        assert_eq!(game.menu_scrolled, [] as [f32; 0]);
    }
}
