//! The Pip-Boy screen, painted with its own egui context onto the wrist model's screen texture, or
//! over the window for the perk chart, without a wrist model and when asked for
//! (`OPENFO4_PIPBOY_OVERLAY`, the screenshot mode). The hint bar always lies over the window.
//! Reads `sim::pipboy::PipBoySnapshot`, emits `PipBoyAction`s.

pub mod bottom_bar;
pub mod grid_view;
pub mod header;
pub mod input;
pub mod nav;
pub mod notice;
pub mod pages;
pub mod perk_grid;
pub mod screen_mapping;
pub mod screen_texture;
pub mod stage;
pub mod summary;
pub mod tab;
#[cfg(test)]
pub mod test_layout;
pub mod world_map_texture;

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use egui::emath::TSTransform;
use egui::{Color32, Id, LayerId, Order, Pos2, RawInput, Rect, Vec2};
use winit::event::WindowEvent;
use winit::keyboard::KeyCode;

use self::bottom_bar::{BarInputs, BottomBarLayout};
use self::grid_view::GridViewHint;
use self::header::{Chrome, ChromeHit, HeaderLayout};
use self::input::{InputTranslator, ShellInput};
use self::nav::{Nav, Screen, Step};
use self::notice::{NoticeLine, PERK_CHART_LINE_TOP, SHELL_LINE_TOP};
use self::pages::Pages;
use self::perk_grid::{PerkGridError, PerkGridTextures};
use self::screen_mapping::{ProjectedScreen, ScreenMapping};
use self::screen_texture::{ScreenTexture, ScreenTextureError};
use self::stage::{StageFit, Stages};
use self::tab::{InputResult, ShellRequest, Tab, TabContext};
use self::world_map_texture::{WorldMapImage, WorldMapTextureError};
use crate::assets::layout;
use crate::assets::pipboy_art::{ArtLibrary, ArtManifestError};
use crate::diag::events::{CloseSource, pipboy_close_line};
use crate::diag::{Channel, emit_event};
use crate::rendering::egui_pass::{EguiPass, EguiTarget};
use crate::rendering::game_settings::SafeZone;
use crate::rendering::gpu_profiler::{GpuPass, GpuProfiler};
use crate::rendering::hud::DisplayView;
use crate::rendering::scaleform::art::ArtCache;
use crate::rendering::scaleform::fonts::PipBoyFonts;
use crate::rendering::scaleform::hint_bar::{self, ButtonHint, HintBarLayout, HintKey, ScreenFit};
use crate::rendering::scaleform::nav_input::NavInput;
use crate::rendering::skinning::materials::CharacterGpuContext;
use crate::rendering::texture_streaming::residency::TextureResidency;
use crate::rendering::ui_colour::{UiColourSet, UiColours};
use crate::sim::pipboy::{MarkerDiscoveryStart, PipBoyAction, PipBoyActionError, PipBoySnapshot};
use crate::ui_layout::set_text::SetTextKeys;
use crate::ui_layout::{KeyGroup, TranslateKey, UiLayout, UiLayoutError};

const OPEN_ENV: &str = "OPENFO4_PIPBOY_OPEN";
const SELECT_ENV: &str = "OPENFO4_PIPBOY_SELECT";
const MARKER_DISCOVERY_ENV: &str = "OPENFO4_MAP_MARKERS";
const PLAYER_MARKER_ENV: &str = "OPENFO4_PLAYER_MARKER";
const OVERLAY_ENV: &str = "OPENFO4_PIPBOY_OVERLAY";
const LAYER_NAME: &str = "pipboy";
const HINT_LAYER_NAME: &str = "pipboy-hints";

/// The capture hooks: open a screen as soon as the player has spawned, with a list row selected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PipBoyEnv {
    pub open: Option<Screen>,
    pub select_row: Option<usize>,
}

impl PipBoyEnv {
    pub fn from_env() -> anyhow::Result<Self> {
        let open = crate::utils::optional_env_var(OPEN_ENV)
            .map(|text| nav::parse_screen(&text))
            .transpose()
            .map_err(|error| anyhow::anyhow!("{OPEN_ENV}: {error}"))?;
        let select_row = crate::utils::optional_env_var(SELECT_ENV)
            .map(|text| text.trim().parse::<usize>())
            .transpose()
            .map_err(|error| anyhow::anyhow!("{SELECT_ENV}: not a row number ({error})"))?;
        Ok(Self { open, select_row })
    }
}

/// Which map markers are known at the start: `OPENFO4_MAP_MARKERS=all` (the default) or
/// `authored`, the markers the data authors as visible.
pub fn marker_discovery_from_env() -> anyhow::Result<MarkerDiscoveryStart> {
    crate::utils::optional_env_var(MARKER_DISCOVERY_ENV)
        .map_or(Ok(MarkerDiscoveryStart::default()), |text| {
            parse_marker_discovery(&text)
        })
}

fn parse_marker_discovery(text: &str) -> anyhow::Result<MarkerDiscoveryStart> {
    MarkerDiscoveryStart::parse(text).ok_or_else(|| {
        anyhow::anyhow!("{MARKER_DISCOVERY_ENV}: '{text}' is neither 'all' nor 'authored'")
    })
}

/// Where the player-set map marker starts: `OPENFO4_PLAYER_MARKER=x,y`, Bethesda world units in the
/// starting exterior worldspace; unset places none. The marker is placed once the player has
/// spawned, through the action the map places one with, so the map and the compass show it. Like
/// the map's placement it takes the player's height, so there is no z to give.
pub fn player_marker_from_env() -> anyhow::Result<Option<(f32, f32)>> {
    crate::utils::optional_env_var(PLAYER_MARKER_ENV)
        .map(|text| parse_player_marker(&text))
        .transpose()
}

fn parse_player_marker(text: &str) -> anyhow::Result<(f32, f32)> {
    let invalid = || anyhow::anyhow!("{PLAYER_MARKER_ENV}: '{text}' is not 'x,y' in game units");
    let (x, y) = text.split_once(',').ok_or_else(invalid)?;
    let parse = |part: &str| {
        part.trim()
            .parse::<f32>()
            .ok()
            .filter(|value| value.is_finite())
            .ok_or_else(invalid)
    };
    Ok((parse(x)?, parse(y)?))
}

/// Whether `OPENFO4_PIPBOY_OVERLAY` asks for the shell over the window instead of on the wrist.
fn overlay_from_env() -> anyhow::Result<bool> {
    crate::utils::optional_env_var(OVERLAY_ENV)
        .map_or(Ok(false), |text| parse_switch(&text))
        .map_err(|error| anyhow::anyhow!("{OVERLAY_ENV}: {error}"))
}

fn parse_switch(text: &str) -> anyhow::Result<bool> {
    match text.trim() {
        "1" | "true" => Ok(true),
        "0" | "false" => Ok(false),
        other => Err(anyhow::anyhow!("'{other}' is not 1, 0, true or false")),
    }
}

pub(crate) static SET_TEXT: SetTextKeys = SetTextKeys::new("PipboyMenu");

/// Every layout key the Pip-Boy reads; `UiLayout::validate` resolves them all at boot.
pub static LAYOUT_KEYS: KeyGroup = KeyGroup(&[
    &bottom_bar::LAYOUT_KEYS,
    &SET_TEXT,
    &pages::LAYOUT_KEYS,
    &pages::PERK_CHART_KEYS,
    &hint_bar::LAYOUT_KEYS,
    &grid_view::LAYOUT_KEYS,
    &header::LAYOUT_KEYS,
    &stage::LAYOUT_KEYS,
]);

fn layer() -> LayerId {
    LayerId::new(Order::Foreground, Id::new(LAYER_NAME))
}

fn hint_layer() -> LayerId {
    LayerId::new(Order::Foreground, Id::new(HINT_LAYER_NAME))
}

/// Builds a [`TabContext`] over the screen's disjoint fields, so the active tab can be borrowed
/// from `pages` at the same time.
macro_rules! tab_context {
    ($screen:ident, $painter:expr, $snapshot:expr, $tint:expr) => {
        TabContext {
            painter: $painter,
            snapshot: $snapshot,
            art_library: &$screen.art_library,
            layout: &$screen.layout,
            art: &mut $screen.art,
            world_map_texture: $screen.world_map_texture,
            perk_grid: $screen.perk_grid,
            tint: $tint,
            seconds_open: $screen.seconds_open,
            actions: &mut $screen.actions,
            requests: &mut $screen.requests,
        }
    };
}

/// One painted frame: the egui output and the fit it was laid out for.
pub struct PaintedFrame {
    pub output: egui::FullOutput,
    pub fit: StageFit,
    /// The stage was laid out on the wrist screen's texture rather than the window.
    pub on_wrist: bool,
    /// The screen-space hint bar; `None` when no hint shows.
    pub hints: Option<HintFrame>,
}

/// The hint bar's frame, painted with a context of its own so it stays on the window while the
/// stage is on the wrist.
pub struct HintFrame {
    pub output: egui::FullOutput,
    pub pixels_per_point: f32,
}

/// The shell's drawn extent on its stage, from the `PipboyMenu` layout: across, the header's borders
/// and the bottom bar's boxes (38.1 to 837.8); down, the capitals of the page titles (36 px bold
/// at y 15) to the bottom of the bottom bar's boxes (675). The same on every shell page.
const SHELL_CONTENT: Rect = Rect {
    min: Pos2::new(38.1, 25.0),
    max: Pos2::new(837.8, 675.0),
};

/// Fractions of the glass between its edges and the shell's drawn extent.
struct Margins {
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
}

/// The original's margins, measured on its screenshots (1920 x 1080, STAT > STATUS, the Pip-Boy
/// raised): the shell sits centred in the glass. Measured, not read from the game's data.
const GLASS_MARGINS: Margins = Margins {
    left: 0.056,
    right: 0.056,
    top: 0.048,
    bottom: 0.044,
};

/// The wrist model's screen as this frame shows it.
#[derive(Clone, Debug)]
pub struct WristScreen {
    pub texture_px: Vec2,
    pub projected: ProjectedScreen,
}

impl WristScreen {
    /// Where the shell's drawn extent belongs, in texture pixels: the part of the texture in sight
    /// on the model, less the original's margins.
    fn content_px(&self) -> Rect {
        let glass = self.projected.glass();
        let content = Rect::from_min_max(
            glass.min + glass.size() * Vec2::new(GLASS_MARGINS.left, GLASS_MARGINS.top),
            glass.max - glass.size() * Vec2::new(GLASS_MARGINS.right, GLASS_MARGINS.bottom),
        );
        Rect::from_min_max(
            (content.min.to_vec2() * self.texture_px).to_pos2(),
            (content.max.to_vec2() * self.texture_px).to_pos2(),
        )
    }

    fn mapping(&self, texture_fit: StageFit) -> ScreenMapping<'_> {
        ScreenMapping {
            projected: &self.projected,
            texture_fit,
            texture_px: self.texture_px,
        }
    }
}

/// Everything about the Pip-Boy that needs no GPU: navigation, pages, input, painting into an
/// egui context.
pub struct PipBoyScreen {
    ctx: egui::Context,
    /// The hint bar's context.
    hint_ctx: egui::Context,
    /// The hints the shell asked for this frame, painted after it.
    hints: Vec<ButtonHint>,
    /// Where the wrist screen is; `None` shows the stage over the window.
    wrist: Option<WristScreen>,
    /// Full white in the Pip-Boy colour: the pages, header, bottom bar and message line.
    tint: Color32,
    /// Full white in the HUD colour: the perk chart and the screen-space hint bar.
    hud_tint: Color32,
    nav: Nav,
    chrome: Chrome,
    bottom_bar: BottomBarLayout,
    hint_bar: HintBarLayout,
    grid_view: GridViewHint,
    safe_zone: SafeZone,
    stages: Stages,
    pages: Pages,
    art: ArtCache,
    art_library: Arc<ArtLibrary>,
    layout: Arc<UiLayout>,
    world_map_texture: Option<WorldMapImage>,
    perk_grid: Option<PerkGridTextures>,
    input: InputTranslator,
    actions: Vec<PipBoyAction>,
    requests: Vec<ShellRequest>,
    notice: NoticeLine,
    /// `PipBoyModel::rejection_count` as of the last rejection shown.
    shown_rejection_count: u64,
    pointer_sync_pending: bool,
    window_px: Vec2,
    seconds_open: f64,
}

impl PipBoyScreen {
    pub fn new(
        fonts: PipBoyFonts,
        art_library: Arc<ArtLibrary>,
        layout: Arc<UiLayout>,
        colours: &UiColours,
        safe_zone: SafeZone,
    ) -> Result<Self, UiLayoutError> {
        let definitions = fonts.definitions();
        let ctx = egui::Context::default();
        ctx.set_fonts(definitions.clone());
        let hint_ctx = egui::Context::default();
        hint_ctx.set_fonts(definitions);
        let stages = Stages::resolve(&layout)?;
        let pages = Pages::new(&layout)?;
        Ok(Self {
            ctx,
            hint_ctx,
            hints: Vec::new(),
            wrist: None,
            tint: colours.tint_for(UiColourSet::Pipboy).srgb_color32(),
            hud_tint: colours.tint_for(UiColourSet::Hud).srgb_color32(),
            nav: Nav::default(),
            chrome: Chrome::new(HeaderLayout::resolve(&layout)?),
            bottom_bar: BottomBarLayout::resolve(&layout)?,
            hint_bar: HintBarLayout::resolve(&layout)?,
            grid_view: GridViewHint::resolve(&layout)?,
            safe_zone,
            stages,
            pages,
            art: ArtCache::default(),
            art_library,
            layout,
            world_map_texture: None,
            perk_grid: None,
            input: InputTranslator::default(),
            actions: Vec::new(),
            requests: Vec::new(),
            notice: NoticeLine::default(),
            shown_rejection_count: 0,
            pointer_sync_pending: false,
            window_px: stages.shell(),
            seconds_open: 0.0,
        })
    }

    pub fn nav(&self) -> &Nav {
        &self.nav
    }

    /// The stage's fit onto the wrist screen's texture or onto the window.
    pub fn fit(&self) -> StageFit {
        let (stage, window_fraction) = self.stages.of(self.nav.screen());
        match self.wrist_of_screen() {
            Some(wrist) => StageFit::content_within(SHELL_CONTENT, wrist.content_px()),
            None => StageFit::new(stage, self.window_px, window_fraction),
        }
    }

    pub fn set_window_size(&mut self, window_px: Vec2) {
        self.window_px = window_px;
    }

    /// Shows the shell on the wrist screen from now on, or over the window with `None`.
    pub fn set_wrist_screen(&mut self, wrist: Option<WristScreen>) {
        self.wrist = wrist;
    }

    /// The wrist screen while the current screen shows on it; the perk chart fills the window.
    fn wrist_of_screen(&self) -> Option<&WristScreen> {
        self.wrist
            .as_ref()
            .filter(|_| matches!(self.nav.screen(), Screen::Shell(_)))
    }

    /// The pointer in stage pixels, while the cursor is on the stage.
    fn pointer(&self) -> Option<Pos2> {
        let fit = self.fit();
        match self.wrist_of_screen() {
            Some(wrist) => self.input.pointer(&wrist.mapping(fit)),
            None => self.input.pointer(&fit),
        }
    }

    /// Shows `screen`, optionally with list row `select_row` selected on it.
    pub fn show(&mut self, screen: Screen, select_row: Option<usize>) {
        self.nav.open(screen);
        if let (Some(row), Screen::Shell(tab)) = (select_row, screen) {
            self.pages.tab_mut(tab).select_row(row);
        }
    }

    /// Shows `page` with its remembered sub-tab (the open-key shortcuts).
    pub fn show_page(&mut self, page: nav::Page) {
        self.nav.close_perk_chart();
        self.nav.select_page(page);
    }

    /// Called when the Pip-Boy opens: forgets button, slide, message and prompt state of the last
    /// session. The cursor position stays so hover and the first click work at once.
    pub fn reset_session(&mut self) {
        self.input.begin_session();
        self.chrome.reset();
        self.notice.clear();
        self.pages.on_open();
        self.seconds_open = 0.0;
        self.pointer_sync_pending = true;
    }

    /// Tracks the cursor while the Pip-Boy is closed.
    pub fn observe_window_event(&mut self, event: &WindowEvent) {
        self.input.observe(event);
    }

    pub fn set_world_map_texture(&mut self, texture: Option<WorldMapImage>) {
        self.world_map_texture = texture;
    }

    pub fn set_perk_grid(&mut self, textures: PerkGridTextures) {
        self.perk_grid = Some(textures);
    }

    pub fn take_actions(&mut self) -> Vec<PipBoyAction> {
        std::mem::take(&mut self.actions)
    }

    /// Routes one window event. Returns whether the Pip-Boy consumed it.
    pub fn handle_window_event(
        &mut self,
        event: &WindowEvent,
        snapshot: &PipBoySnapshot<'_>,
    ) -> bool {
        let fit = self.fit();
        let wrist = self
            .wrist
            .as_ref()
            .filter(|_| matches!(self.nav.screen(), Screen::Shell(_)));
        let translated = match wrist {
            Some(wrist) => self.input.translate(event, &wrist.mapping(fit)),
            None => self.input.translate(event, &fit),
        };
        for input in translated.inputs {
            self.dispatch_from(input, CloseSource::KeyTable, snapshot);
        }
        translated.consumed
    }

    pub fn handle_key(&mut self, code: KeyCode, pressed: bool, snapshot: &PipBoySnapshot<'_>) {
        if let Some(input) = input::translate_key(code, pressed, false) {
            self.dispatch_from(input, CloseSource::KeyTable, snapshot);
        }
    }

    fn active_tab_is_modal(&mut self) -> bool {
        match self.nav.screen() {
            Screen::PerkChart => self.pages.perk_chart_mut().is_modal(),
            Screen::Shell(tab) => self.pages.tab_mut(tab).is_modal(),
        }
    }

    /// Dispatches an input the key table made, which is what drivers and tests replay.
    pub fn dispatch(&mut self, input: ShellInput, snapshot: &PipBoySnapshot<'_>) {
        self.dispatch_from(input, CloseSource::KeyTable, snapshot);
    }

    /// The Pip-Boy key was released with the menu open: a close the tab may take first.
    pub fn request_close(&mut self, snapshot: &PipBoySnapshot<'_>) {
        self.dispatch_from(ShellInput::Close, CloseSource::TabRelease, snapshot);
    }

    /// `source` names what a `Close` came from, for the diagnostics.
    fn dispatch_from(
        &mut self,
        input: ShellInput,
        source: CloseSource,
        snapshot: &PipBoySnapshot<'_>,
    ) {
        let modal = self.active_tab_is_modal();
        match input {
            ShellInput::Nav(nav_input) => self.dispatch_nav(nav_input, modal, snapshot),
            ShellInput::PrevPage | ShellInput::NextPage if modal => {}
            ShellInput::PrevPage => self.step_page(Step::Previous),
            ShellInput::NextPage => self.step_page(Step::Next),
            ShellInput::Close => {
                if self.offer_to_tab(NavInput::Hint(HintKey::Tab), snapshot) == InputResult::Ignored
                {
                    if self.nav.screen() == Screen::PerkChart {
                        self.nav.close_perk_chart();
                    } else {
                        self.actions.push(PipBoyAction::Close);
                        emit_event(Channel::PipboyClose, &pipboy_close_line(source));
                    }
                }
            }
        }
    }

    fn dispatch_nav(&mut self, input: NavInput, modal: bool, snapshot: &PipBoySnapshot<'_>) {
        if !modal
            && let (NavInput::Clicked(pos), Screen::Shell(_)) = (input, self.nav.screen())
            && let Some(hit) = self.chrome.hit_test(pos)
        {
            self.apply_chrome_hit(hit);
            return;
        }
        if self.offer_to_tab(input, snapshot) == InputResult::Consumed || modal {
            return;
        }
        match input {
            NavInput::PrevSubTab => self.step_sub(Step::Previous),
            NavInput::NextSubTab => self.step_sub(Step::Next),
            NavInput::Hint(HintKey::T) => {
                if let Screen::Shell(tab) = self.nav.screen()
                    && self.pages.tab_mut(tab).can_lower_pipboy()
                {
                    self.open_perk_chart();
                }
            }
            _ => {}
        }
    }

    fn open_perk_chart(&mut self) {
        self.nav.open_perk_chart();
        self.pages.perk_chart_mut().resume();
    }

    /// The full-white colour of the colour set `screen` is drawn in.
    fn tint_of(&self, screen: Screen) -> Color32 {
        match screen {
            Screen::PerkChart => self.hud_tint,
            Screen::Shell(_) => self.tint,
        }
    }

    fn offer_to_tab(&mut self, input: NavInput, snapshot: &PipBoySnapshot<'_>) -> InputResult {
        let painter = self.ctx.layer_painter(layer());
        let screen = self.nav.screen();
        let tint = self.tint_of(screen);
        let mut cx = tab_context!(self, &painter, snapshot, tint);
        let result = match screen {
            Screen::PerkChart => {
                let chart = self.pages.perk_chart_mut();
                if let NavInput::Dragged { delta, button } = input {
                    chart.dragged(button, delta, &mut cx);
                    InputResult::Consumed
                } else {
                    chart.handle_input(input, &mut cx)
                }
            }
            Screen::Shell(tab) => self.pages.tab_mut(tab).handle_input(input, &mut cx),
        };
        self.apply_requests();
        result
    }

    fn apply_requests(&mut self) {
        for request in std::mem::take(&mut self.requests) {
            match request {
                ShellRequest::OpenPerkChart => self.open_perk_chart(),
                ShellRequest::ClosePerkChart => self.nav.close_perk_chart(),
                ShellRequest::ShowOnMap(position) => {
                    self.nav.select_page(nav::Page::Map);
                    self.pages.focus_map(position);
                }
                ShellRequest::Notify(text) => self.notice.show(text, self.seconds_open),
            }
        }
    }

    fn apply_chrome_hit(&mut self, hit: ChromeHit) {
        match hit {
            ChromeHit::Page(page) => {
                self.nav.select_page(page);
            }
            ChromeHit::SubTab(index) => {
                let step = if index < self.nav.sub_index() {
                    Step::Previous
                } else {
                    Step::Next
                };
                if self.nav.select_sub(index) {
                    self.chrome.start_slide(step, self.seconds_open);
                }
            }
        }
    }

    fn step_sub(&mut self, step: Step) {
        if let Some(step) = self.nav.step_sub(step) {
            self.chrome.start_slide(step, self.seconds_open);
        }
    }

    fn step_page(&mut self, step: Step) {
        if matches!(self.nav.screen(), Screen::Shell(_)) {
            self.nav.step_page(step);
        }
    }

    /// Lays out and paints one frame into the egui context.
    pub fn paint_frame(
        &mut self,
        window_px: Vec2,
        snapshot: &PipBoySnapshot<'_>,
        seconds_open: f64,
    ) -> PaintedFrame {
        self.window_px = window_px;
        self.seconds_open = seconds_open;
        self.show_new_rejection(snapshot);
        let screen = self.nav.screen();
        let fit = self.fit();
        if std::mem::take(&mut self.pointer_sync_pending)
            && let Some(pointer) = self.pointer()
        {
            self.dispatch_nav(NavInput::PointerMoved(pointer), false, snapshot);
        }
        let canvas_px = self
            .wrist_of_screen()
            .map_or(window_px, |wrist| wrist.texture_px);
        self.art.set_scale(fit.scale);
        self.ctx.set_pixels_per_point(fit.scale);
        self.ctx
            .set_transform_layer(layer(), TSTransform::from_translation(fit.origin_points()));
        let raw_input = RawInput {
            screen_rect: Some(fit.screen_rect_points(canvas_px)),
            ..RawInput::default()
        };
        self.hints.clear();
        let ctx = self.ctx.clone();
        let output = ctx.run_ui(raw_input, |_ui| {
            self.draw(&ctx, screen, snapshot);
        });
        PaintedFrame {
            output,
            fit,
            on_wrist: self.wrist_of_screen().is_some(),
            hints: self.paint_hint_frame(),
        }
    }

    /// Paints the hints the shell asked for into the hint bar's context, which rasterises at the
    /// density the bar is shown at.
    fn paint_hint_frame(&mut self) -> Option<HintFrame> {
        if self.hints.is_empty() {
            return None;
        }
        let hints = std::mem::take(&mut self.hints);
        let fit = self.hint_bar.fit(self.window_px);
        self.hint_ctx.set_pixels_per_point(fit.pixels_per_point);
        let raw_input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, fit.visible.size())),
            ..RawInput::default()
        };
        let ctx = self.hint_ctx.clone();
        let output = ctx.run_ui(raw_input, |_ui| self.paint_hints(&ctx, &fit, &hints));
        Some(HintFrame {
            output,
            pixels_per_point: fit.pixels_per_point,
        })
    }

    /// Puts a rejection the sim reports onto the message line once per rejection, so a repeated
    /// identical refusal shows its text again.
    fn show_new_rejection(&mut self, snapshot: &PipBoySnapshot<'_>) {
        let count = snapshot.model.rejection_count;
        if count == self.shown_rejection_count {
            return;
        }
        self.shown_rejection_count = count;
        if let Some(error) = &snapshot.model.last_rejection {
            self.show_rejection_text(error);
        }
    }

    /// Shows the game's own refusal text for `error` by its translation. A refusal that has a game
    /// setting is shown by the HUD message list, not here; a rejection the game has no text for
    /// only reaches the log.
    fn show_rejection_text(&mut self, error: &PipBoyActionError) {
        if let Some(key) = error.translation_key() {
            match self.layout.get(&TranslateKey::text(key)) {
                Ok(text) => self.notice.show(text, self.seconds_open),
                Err(error) => tracing::error!("Pip-Boy refusal text '{key}': {error}"),
            }
        } else if error.refusal_setting().is_none() {
            tracing::warn!("Pip-Boy action rejected: {error}");
        }
    }

    fn draw(&mut self, ctx: &egui::Context, screen: Screen, snapshot: &PipBoySnapshot<'_>) {
        let stage = Rect::from_min_size(Pos2::ZERO, self.stages.of(screen).0);
        let painter = ctx.layer_painter(layer()).with_clip_rect(stage);
        let tint = self.tint_of(screen);
        let mut cx = tab_context!(self, &painter, snapshot, tint);
        match screen {
            Screen::PerkChart => {
                self.pages.perk_chart_mut().draw(&mut cx);
                self.notice.draw(&cx, stage.center().x, PERK_CHART_LINE_TOP);
            }
            Screen::Shell(tab_id) => {
                self.chrome.draw(&cx, &self.nav);
                let tab = self.pages.tab_mut(tab_id);
                let inputs = BarInputs {
                    selected_hp_gain: tab.selected_hp_gain(snapshot),
                };
                self.bottom_bar.draw(&mut cx, tab.bottom_bar(), inputs);
                tab.draw(&mut cx);
                tab.draw_overlay(&mut cx);
                self.notice.draw(&cx, stage.center().x, SHELL_LINE_TOP);
                let mut hints = tab.hints(snapshot);
                if tab.can_lower_pipboy() {
                    let points = snapshot.model.character.progression.unspent_perk_points;
                    hints.push(self.grid_view.hint(points));
                }
                self.hints = hints;
            }
        }
        self.apply_requests();
    }

    /// Paints `hints` in the screen-space hint bar, over everything else.
    fn paint_hints(&self, ctx: &egui::Context, fit: &ScreenFit, hints: &[ButtonHint]) {
        ctx.set_transform_layer(hint_layer(), fit.transform);
        let painter = ctx.layer_painter(hint_layer()).with_clip_rect(fit.visible);
        self.hint_bar.paint(
            &painter,
            &self.layout,
            fit,
            self.safe_zone,
            self.hud_tint,
            hints,
            self.seconds_open,
        );
    }
}

/// The texture uploads of the parts of a frame drawn over the window, taken out to be applied at
/// once: those parts may never be drawn (no interface shown that frame), and an upload must neither
/// be lost nor dropped unapplied.
struct WindowUploads {
    stage: Option<egui::TexturesDelta>,
    hints: Option<egui::TexturesDelta>,
}

fn take_window_uploads(frame: &mut PaintedFrame) -> WindowUploads {
    WindowUploads {
        stage: (!frame.on_wrist).then(|| std::mem::take(&mut frame.output.textures_delta)),
        hints: frame
            .hints
            .as_mut()
            .map(|hints| std::mem::take(&mut hints.output.textures_delta)),
    }
}

/// What is left to draw over the window of a painted frame.
struct WindowFrame {
    stage: Option<(egui::FullOutput, f32)>,
    hints: Option<HintFrame>,
}

impl WindowFrame {
    /// Draws nothing over the window, as while the closed Pip-Boy lowers.
    fn hide_shapes(&mut self) {
        if let Some((output, _)) = &mut self.stage {
            output.shapes.clear();
        }
        if let Some(hints) = &mut self.hints {
            hints.output.shapes.clear();
        }
    }
}

/// The Pip-Boy as the frame loop sees it: the CPU screen, the wrist screen's texture and an egui
/// renderer for each of its two contexts.
pub struct PipBoy {
    screen: PipBoyScreen,
    pass: EguiPass,
    hint_pass: EguiPass,
    screen_texture: ScreenTexture,
    /// The shell shows over the window even with a wrist model.
    overlay_only: bool,
    /// The texture holds more than the bare glass (a painted frame, or nothing yet), to be cleared
    /// once the Pip-Boy is down.
    screen_lit: bool,
    /// The model's open flag as of the last `sync_open`.
    open: bool,
    window_frame: Option<WindowFrame>,
    asset_root: String,
    opened_at: Option<Instant>,
}

/// The renderer of the stage and the wrist screen it draws into when the Pip-Boy is on the wrist.
fn stage_pass_and_wrist_screen(
    device: &wgpu::Device,
    surface_format: wgpu::TextureFormat,
) -> (EguiPass, ScreenTexture) {
    let pass = EguiPass::in_display_space(device, surface_format);
    // The wrist and the window share the display-space pass, so both blend on encoded values.
    let screen_texture = ScreenTexture::new(device, pass.target_format());
    (pass, screen_texture)
}

impl PipBoy {
    pub fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        asset_root: &str,
        art_library: Arc<ArtLibrary>,
        layout: Arc<UiLayout>,
        colours: &UiColours,
        safe_zone: SafeZone,
    ) -> anyhow::Result<Self> {
        let fonts = PipBoyFonts::load(Path::new(&layout::fonts_dir(asset_root)))?;
        let (pass, screen_texture) = stage_pass_and_wrist_screen(device, surface_format);
        Ok(Self {
            screen: PipBoyScreen::new(fonts, art_library, layout, colours, safe_zone)?,
            pass,
            hint_pass: EguiPass::in_display_space(device, surface_format),
            screen_texture,
            overlay_only: overlay_from_env()?,
            screen_lit: true,
            open: false,
            window_frame: None,
            asset_root: asset_root.to_owned(),
            opened_at: None,
        })
    }

    /// Shows the shell over the window from now on, also with a wrist model (the screenshot
    /// mode photographs the window).
    pub fn force_overlay(&mut self) {
        self.overlay_only = true;
    }

    /// Puts the screen texture into the bindless array and returns the id of the material the
    /// wrist model's screen draws with; run once at startup.
    pub fn register_screen_material(
        &mut self,
        gpu: &mut CharacterGpuContext,
    ) -> Result<u32, ScreenTextureError> {
        self.screen_texture.register_material(gpu)
    }

    /// Keeps the screen material's own textures loading; call every frame.
    pub fn note_texture_demand(&self, residency: &mut TextureResidency) {
        self.screen_texture.note_texture_demand(residency);
    }

    /// Where the wrist model's screen is in the window this frame; `None` without a shown wrist
    /// model, which puts the shell over the window.
    pub fn set_wrist_screen(&mut self, projected: Option<ProjectedScreen>) {
        let wrist = projected
            .filter(|_| !self.overlay_only)
            .map(|projected| WristScreen {
                texture_px: self.screen_texture.size_px(),
                projected,
            });
        self.screen.set_wrist_screen(wrist);
    }

    pub fn screen_mut(&mut self) -> &mut PipBoyScreen {
        &mut self.screen
    }

    /// Loads and registers the world-map image the MAP page draws; run once at startup when the
    /// catalog has a map.
    pub fn load_world_map(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture_key: &str,
    ) -> Result<(), WorldMapTextureError> {
        let texture =
            world_map_texture::load(device, queue, &mut self.pass, &self.asset_root, texture_key)?;
        self.screen.set_world_map_texture(Some(texture));
        Ok(())
    }

    /// Fails when the art lacks the clip of any of `marker_types`; run once at startup so a map
    /// marker without art stops the load.
    pub fn require_marker_art(
        &self,
        marker_types: impl IntoIterator<Item = u16>,
    ) -> Result<(), ArtManifestError> {
        self.screen.art_library.require_marker_clips(marker_types)
    }

    /// Loads the perk chart's poster textures and installs the overlay's multiply pipeline, which
    /// renders in the format the pass draws in; run once at startup.
    pub fn load_perk_grid(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<(), PerkGridError> {
        let textures = perk_grid::load(device, queue, &mut self.pass, &self.asset_root)?;
        self.screen.set_perk_grid(textures);
        Ok(())
    }

    /// Follows the model's open flag and whether the Pip-Boy is still shown (open, or on its way
    /// down): opening starts the clock and clears stale input state; the clock stops only once
    /// the Pip-Boy is down, so the shell keeps its time while the arm lowers it.
    pub fn sync_open(&mut self, open: bool, shown: bool) {
        self.open = open;
        match (open, self.opened_at) {
            (true, None) => {
                self.opened_at = Some(Instant::now());
                self.screen.reset_session();
            }
            (false, Some(_)) if !shown => self.opened_at = None,
            _ => {}
        }
    }

    pub fn handle_window_event(
        &mut self,
        event: &WindowEvent,
        snapshot: &PipBoySnapshot<'_>,
    ) -> bool {
        self.screen.handle_window_event(event, snapshot)
    }

    /// A key the Pip-Boy takes as if its window event had arrived: the replay of recorded input
    /// has the key code without the event.
    pub fn handle_key(&mut self, code: KeyCode, pressed: bool, snapshot: &PipBoySnapshot<'_>) {
        self.screen.handle_key(code, pressed, snapshot);
    }

    /// The Pip-Boy key was released with the menu open: offers it to the tab as its cancel key,
    /// and closes the menu when the tab ignores it.
    pub fn request_close(&mut self, snapshot: &PipBoySnapshot<'_>) {
        self.screen.request_close(snapshot);
    }

    /// Lets the Pip-Boy track window events it does not own while closed (the cursor).
    pub fn observe_window_event(&mut self, event: &WindowEvent) {
        self.screen.observe_window_event(event);
    }

    pub fn take_actions(&mut self) -> Vec<PipBoyAction> {
        self.screen.take_actions()
    }

    pub fn set_window_size(&mut self, width: u32, height: u32) {
        self.screen
            .set_window_size(Vec2::new(width as f32, height as f32));
    }

    /// Paints this frame. A stage on the wrist is drawn into the screen texture at once, so call
    /// it before the world is drawn; the rest waits for [`render_window`](Self::render_window).
    pub fn paint(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        size_in_pixels: [u32; 2],
        profiler: &GpuProfiler,
        snapshot: &PipBoySnapshot<'_>,
    ) {
        let seconds_open = self
            .opened_at
            .map_or(0.0, |opened| opened.elapsed().as_secs_f64());
        let window_px = Vec2::new(size_in_pixels[0] as f32, size_in_pixels[1] as f32);
        let mut frame = self.screen.paint_frame(window_px, snapshot, seconds_open);
        let uploads = take_window_uploads(&mut frame);
        if let Some(mut stage) = uploads.stage {
            self.pass.apply_textures(device, queue, &mut stage);
        }
        if let Some(mut hints) = uploads.hints {
            self.hint_pass.apply_textures(device, queue, &mut hints);
        }
        let stage = if frame.on_wrist {
            let target = EguiTarget {
                label: "Pip-Boy Screen Pass",
                view: self.screen_texture.render_view(),
                size_in_pixels: self.screen_texture.size(),
                pixels_per_point: frame.fit.scale,
                profiled_as: GpuPass::Hud,
                clear: Some(self.screen_texture.clear_color()),
            };
            self.pass.draw(
                device,
                queue,
                encoder,
                profiler,
                &target,
                &self.screen.ctx,
                frame.output,
            );
            self.screen_lit = true;
            None
        } else {
            Some((frame.output, frame.fit.scale))
        };
        let mut window_frame = WindowFrame {
            stage,
            hints: frame.hints,
        };
        if !self.open {
            window_frame.hide_shapes();
        }
        self.window_frame = Some(window_frame);
    }

    /// Clears the interface off the wrist screen once nothing paints it any more (the Pip-Boy is
    /// down), leaving the glass and its own emission.
    pub fn darken_screen(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if !std::mem::take(&mut self.screen_lit) {
            return;
        }
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Pip-Boy Screen Clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: self.screen_texture.render_view(),
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(self.screen_texture.clear_color()),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
            multiview_mask: None,
        });
    }

    /// Draws over the window what the last [`paint`](Self::paint) left for it: the stage unless it
    /// went to the wrist, and the hint bar.
    pub fn render_window(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: DisplayView<'_>,
        size_in_pixels: [u32; 2],
        profiler: &GpuProfiler,
    ) {
        let Some(frame) = self.window_frame.take() else {
            return;
        };
        if let Some((output, pixels_per_point)) = frame.stage {
            let target = EguiTarget {
                label: "Pip-Boy Pass",
                view: view.0,
                size_in_pixels,
                pixels_per_point,
                profiled_as: GpuPass::Hud,
                clear: None,
            };
            self.pass.draw(
                device,
                queue,
                encoder,
                profiler,
                &target,
                &self.screen.ctx,
                output,
            );
        }
        if let Some(hints) = frame.hints {
            let target = EguiTarget {
                label: "Pip-Boy Hint Pass",
                view: view.0,
                size_in_pixels,
                pixels_per_point: hints.pixels_per_point,
                profiled_as: GpuPass::Hud,
                clear: None,
            };
            self.hint_pass.draw(
                device,
                queue,
                encoder,
                profiler,
                &target,
                &self.screen.hint_ctx,
                hints.output,
            );
        }
    }
}

#[cfg(test)]
mod tests;
