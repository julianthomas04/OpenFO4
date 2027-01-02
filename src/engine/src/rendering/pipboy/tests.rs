//! Shell tests: every screen paints with an empty and a populated model, input routes through the
//! navigation state machine, and a frame reaches pixels on a real device.

use std::sync::Arc;

use egui::emath::TSTransform;
use egui::{Pos2, Rect, Vec2};

use super::input::ShellInput;
use super::nav::{Page, Screen, SubTab, TabId};
use super::{PipBoyScreen, stage::StageFit};
use crate::assets::layout::{INTERFACE_DIR, PIPBOY_ART_MANIFEST_FILE, PIPBOY_DIR};
use crate::assets::pipboy_art::{ArtLibrary, FixedArt};
use crate::rendering::scaleform::fonts::PipBoyFonts;
use crate::rendering::scaleform::hint_bar::{ButtonHint, HintKey, ScreenFit};
use crate::rendering::scaleform::nav_input::NavInput;
use crate::rendering::scaleform::shapes::OutlinedShape;
use crate::rendering::ui_colour::{UiColourSet, UiColours, UiTint};
use crate::sim::inventory::{
    ApparelStats, ComponentAmount, DamageType, DamageValue, InventoryCategory, InventoryItem,
    ItemDetails, ItemId, SortMode, WeaponStats,
};
use crate::sim::pipboy::perks::PerkRank;
use crate::sim::pipboy::{
    PerkDefinition, PerkId, PipBoyAction, PipBoyCatalog, PipBoyModel, PipBoySnapshot, PlayerVitals,
};

const WINDOW: Vec2 = Vec2::new(1920.0, 1080.0);
const TINY_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10" viewBox="0 0 10 10"><rect width="10" height="10" fill="white"/></svg>"#;

fn art_fixture(dir: &std::path::Path) -> ArtLibrary {
    let root = dir.join(INTERFACE_DIR).join(PIPBOY_DIR);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("frame.svg"), TINY_SVG).unwrap();
    let clips: Vec<_> = FixedArt::all()
        .map(|art| {
            serde_json::json!({
                "id": art.clip_id(), "source": "Test.swf", "colour": "mask", "fps": 30.0,
                "script": [], "bounds": [-5.0, -5.0, 5.0, 5.0], "frames": ["frame.svg"],
            })
        })
        .collect();
    let manifest =
        serde_json::json!({ "format": crate::assets::pipboy_art::MANIFEST_FORMAT, "clips": clips });
    std::fs::write(root.join(PIPBOY_ART_MANIFEST_FILE), manifest.to_string()).unwrap();
    ArtLibrary::load(dir).unwrap()
}

fn fonts() -> PipBoyFonts {
    let defaults = egui::FontDefinitions::default();
    let bytes = defaults.font_data["Ubuntu-Light"].font.to_vec();
    PipBoyFonts::new(bytes.clone(), bytes)
}

fn colours() -> UiColours {
    UiColours::new(
        UiTint {
            color: [0.9, 0.2, 0.3],
            opacity: 1.0,
        },
        UiTint {
            color: [0.2, 0.9, 0.3],
            opacity: 1.0,
        },
    )
}

fn screen(dir: &std::path::Path) -> PipBoyScreen {
    PipBoyScreen::new(
        fonts(),
        Arc::new(art_fixture(dir)),
        crate::rendering::pipboy::test_layout::pipboy_layout(),
        &colours(),
        crate::rendering::game_settings::SafeZone { x: 64.0, y: 36.0 },
    )
    .expect("the test layout resolves")
}

fn item(name: &str, category: InventoryCategory, details: ItemDetails) -> InventoryItem {
    InventoryItem {
        id: ItemId(0),
        form_key: None,
        name: name.to_owned(),
        category,
        count: 2,
        weight: 3.5,
        value: 40,
        equipped: false,
        favourite: None,
        legendary: false,
        details,
    }
}

fn populated_model() -> PipBoyModel {
    let perk = PerkDefinition {
        id: PerkId("p".into()),
        name: "Iron Fist".into(),
        ranks: (1..=3)
            .map(|n| PerkRank {
                form_key: format!("p{n}"),
                description: "Punches hit harder and the description wraps over lines.".into(),
                required_level: n,
            })
            .collect(),
        vault_boy_swf: None,
        chart: None,
        sex: None,
    };
    let mut model = PipBoyModel::new(Arc::new(PipBoyCatalog {
        perks: vec![perk],
        ..PipBoyCatalog::default()
    }));
    model.perks.0.insert(PerkId("p".into()), 2);
    model.character.name = "Nate".into();
    model.character.progression.unspent_perk_points = 1;
    let damage = |kind, amount| DamageValue { kind, amount };
    let mut weapon = item(
        "10mm Pistol",
        InventoryCategory::Weapons,
        ItemDetails::Weapon(WeaponStats {
            damage: vec![
                damage(DamageType::Physical, 18.0),
                damage(DamageType::Energy, 4.0),
            ],
            fire_rate: 3.0,
            range: 120.0,
            accuracy: 70.0,
            ammo_name: Some("10mm Round".into()),
        }),
    );
    weapon.equipped = true;
    weapon.legendary = true;
    model.inventory.insert(weapon);
    model.inventory.insert(item(
        "Vault Suit",
        InventoryCategory::Apparel,
        ItemDetails::Apparel(ApparelStats {
            resistances: vec![damage(DamageType::Physical, 5.0)],
            covers: vec![crate::sim::limb::Limb::Torso, crate::sim::limb::Limb::Head],
            slot_mask: 1,
        }),
    ));
    model.inventory.insert(item(
        "Stimpak",
        InventoryCategory::Aid,
        ItemDetails::Aid(Vec::new()),
    ));
    model.inventory.insert(item(
        "Wrench",
        InventoryCategory::Junk,
        ItemDetails::Junk(vec![ComponentAmount {
            component: "Steel".into(),
            count: 2,
        }]),
    ));
    model
        .inventory
        .insert(item("Teddy", InventoryCategory::Misc, ItemDetails::Misc));
    model
        .inventory
        .insert(item("Barrel", InventoryCategory::Mods, ItemDetails::Mod));
    model
        .inventory
        .insert(item("10mm", InventoryCategory::Ammo, ItemDetails::Ammo));
    model
}

fn vitals() -> PlayerVitals {
    PlayerVitals {
        hp: 80.0,
        hp_max: 100.0,
        ap: 0.0,
        ap_max: 0.0,
        position: None,
        heading_yaw: 0.0,
    }
}

/// Paints without a renderer: the texture deltas have nowhere to go, so they are discarded.
fn paint(
    screen: &mut PipBoyScreen,
    snapshot: &PipBoySnapshot<'_>,
    seconds: f64,
) -> super::PaintedFrame {
    let mut frame = screen.paint_frame(WINDOW, snapshot, seconds);
    frame.output.textures_delta.clear();
    if let Some(hints) = &mut frame.hints {
        hints.output.textures_delta.clear();
    }
    frame
}

fn all_screens() -> Vec<Screen> {
    let mut screens = vec![
        Screen::PerkChart,
        Screen::Shell(TabId::Map),
        Screen::Shell(TabId::Radio),
    ];
    for page in [Page::Stat, Page::Inv, Page::Data] {
        screens.extend(
            page.sub_tabs()
                .iter()
                .map(|sub| Screen::Shell(TabId::Sub(*sub))),
        );
    }
    screens
}

#[test]
fn every_screen_paints_something_with_an_empty_and_a_populated_model() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    for model in [PipBoyModel::new(Arc::default()), populated_model()] {
        let snapshot = PipBoySnapshot {
            model: &model,
            clock: crate::sim::WorldClock::fixture().date(),
            vitals: vitals(),
        };
        for target in all_screens() {
            screen.show(target, Some(1));
            let frame = paint(&mut screen, &snapshot, 0.5);
            if matches!(target, Screen::Shell(_)) {
                assert!(
                    !frame.output.shapes.is_empty(),
                    "{target:?} painted nothing"
                );
            }
        }
    }
}

#[test]
fn the_painted_frame_is_laid_out_for_the_stage_of_the_screen() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let model = PipBoyModel::new(Arc::default());
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };

    let shell = paint(&mut screen, &snapshot, 0.0);
    screen.show(Screen::PerkChart, None);
    let chart = paint(&mut screen, &snapshot, 0.0);

    for (frame, screen_shown) in [
        (&shell, Screen::Shell(TabId::Map)),
        (&chart, Screen::PerkChart),
    ] {
        let (stage, fraction) = screen.stages.of(screen_shown);
        let expected = StageFit::new(stage, WINDOW, fraction);
        assert!((frame.fit.scale - expected.scale).abs() < 1e-4);
    }
    assert!((shell.fit.scale - chart.fit.scale).abs() > 1e-4);
}

const HINT_WINDOWS: [Vec2; 4] = [
    Vec2::new(1280.0, 720.0),
    Vec2::new(1920.0, 1080.0),
    Vec2::new(2560.0, 1440.0),
    Vec2::new(2560.0, 1080.0),
];
const HINT_MOVIE: Vec2 = Vec2::new(1280.0, 720.0);

fn bar_hints() -> Vec<ButtonHint> {
    vec![
        ButtonHint::new(HintKey::Enter, "Select"),
        ButtonHint::new(HintKey::Tab, "Back").flashing(true),
        ButtonHint::new(HintKey::T, "Perks").enabled(false),
    ]
}

fn hint_frame_at(screen: &mut PipBoyScreen, window: Vec2) -> super::HintFrame {
    screen.window_px = window;
    screen.hints = bar_hints();
    let mut frame = screen.paint_hint_frame().expect("hints were asked for");
    frame.output.textures_delta.clear();
    frame
}

/// Where each shape of the hint bar starts, in window pixels: a text at its position, any other
/// shape at the corner of its bounds.
fn window_anchors(shapes: &[egui::epaint::ClippedShape], pixels_per_point: f32) -> Vec<Pos2> {
    shapes
        .iter()
        .map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => text.pos * pixels_per_point,
            other => other.visual_bounding_rect().min * pixels_per_point,
        })
        .collect()
}

/// The bar as it was drawn before it was rasterised at its own density: in a context at the shell's
/// density, the layer scaling it up to the screen. Also the window pixels one pixel of that coarse
/// grid spans (the layer's zoom): text metrics snap to it, so positions agree within it and no
/// closer.
fn magnified_hint_anchors(screen: &PipBoyScreen, window: Vec2) -> (Vec<Pos2>, f32) {
    let (stage, fraction) = screen.stages.of(screen.nav.screen());
    let shell_density = StageFit::new(stage, window, fraction).scale;
    let points = window / shell_density;
    let zoom = (points.x / HINT_MOVIE.x).min(points.y / HINT_MOVIE.y);
    let visible = Rect::from_center_size(
        Rect::from_min_size(Pos2::ZERO, HINT_MOVIE).center(),
        points / zoom,
    );
    let transform = TSTransform::new(-visible.min.to_vec2() * zoom, zoom);
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts().definitions());
    ctx.set_pixels_per_point(shell_density);
    let raw_input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, points)),
        ..egui::RawInput::default()
    };
    let mut output = ctx.run_ui(raw_input, |_ui| {
        ctx.set_transform_layer(super::hint_layer(), transform);
        let painter = ctx
            .layer_painter(super::hint_layer())
            .with_clip_rect(visible);
        let fit = ScreenFit {
            transform,
            visible,
            pixels_per_point: shell_density,
        };
        screen.hint_bar.paint(
            &painter,
            &screen.layout,
            &fit,
            screen.safe_zone,
            screen.hud_tint,
            &bar_hints(),
            0.0,
        );
    });
    output.textures_delta.clear();
    (window_anchors(&output.shapes, shell_density), zoom)
}

#[test]
fn the_hint_bar_is_rasterised_at_the_density_it_is_shown_at() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    for window in HINT_WINDOWS {
        let frame = hint_frame_at(&mut screen, window);
        let shown_at = (window.x / HINT_MOVIE.x).min(window.y / HINT_MOVIE.y);
        assert!(
            (frame.pixels_per_point - shown_at).abs() < 1e-4,
            "{window:?}"
        );
        assert!((screen.hint_ctx.pixels_per_point() - shown_at).abs() < 1e-4);
    }
}

#[test]
fn the_hint_bar_keeps_every_shape_on_the_window_pixel_it_had_when_it_was_magnified() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    for window in HINT_WINDOWS {
        let (before, coarse_pixel) = magnified_hint_anchors(&screen, window);
        let frame = hint_frame_at(&mut screen, window);
        let after = window_anchors(&frame.output.shapes, frame.pixels_per_point);
        assert!(before.len() > 6, "{window:?}: the bar painted {before:?}");
        assert_eq!(before.len(), after.len(), "{window:?}");
        for (before, after) in before.iter().zip(&after) {
            assert!(
                (*before - *after).length() <= coarse_pixel,
                "{window:?}: {before:?} became {after:?}"
            );
        }
    }
}

#[test]
fn closing_from_a_page_asks_the_sim_to_close_and_from_the_perk_chart_returns_to_the_shell() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let model = populated_model();
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };

    screen.show(Screen::PerkChart, None);
    screen.dispatch(ShellInput::Close, &snapshot);
    assert_eq!(screen.take_actions(), []);
    assert!(matches!(screen.nav().screen(), Screen::Shell(_)));

    screen.dispatch(ShellInput::Close, &snapshot);
    assert_eq!(screen.take_actions(), vec![PipBoyAction::Close]);
}

#[test]
fn page_and_sub_tab_keys_move_through_the_navigation_and_stop_at_the_ends() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let model = populated_model();
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };

    screen.dispatch(ShellInput::NextPage, &snapshot);
    assert_eq!(screen.nav().page(), Page::Inv);
    screen.dispatch(ShellInput::Nav(NavInput::NextSubTab), &snapshot);
    assert_eq!(screen.nav().tab(), TabId::Sub(SubTab::Apparel));
    screen.dispatch(ShellInput::PrevPage, &snapshot);
    screen.dispatch(ShellInput::PrevPage, &snapshot);
    assert_eq!(screen.nav().page(), Page::Stat);
}

fn text_colours(frame: &super::PaintedFrame) -> Vec<egui::Color32> {
    let mut colours = Vec::new();
    for clipped in &frame.output.shapes {
        if let egui::Shape::Text(text) = &clipped.shape {
            colours.extend(
                text.galley
                    .job
                    .sections
                    .iter()
                    .map(|section| section.format.color),
            );
        }
    }
    colours
}

/// Whether `colour` is `tint` scaled by one positive fraction (to the 8-bit rounding), so black
/// and any other hue fail.
fn is_shade_of(colour: egui::Color32, tint: egui::Color32) -> bool {
    let channels = [
        (colour.r(), tint.r()),
        (colour.g(), tint.g()),
        (colour.b(), tint.b()),
    ];
    let Some(&(strongest, full)) = channels.iter().max_by_key(|(_, full)| *full) else {
        return false;
    };
    if strongest == 0 || full == 0 {
        return false;
    }
    let fraction = f32::from(strongest) / f32::from(full);
    channels
        .iter()
        .all(|&(value, full)| (f32::from(value) - f32::from(full) * fraction).abs() <= 1.5)
}

fn filled_colours(frame: &super::PaintedFrame) -> Vec<egui::Color32> {
    fn collect(shape: &egui::Shape, out: &mut Vec<egui::Color32>) {
        match shape {
            egui::Shape::Rect(rect) => out.push(rect.fill),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, out)),
            _ => {}
        }
    }
    let mut colours = Vec::new();
    for clipped in &frame.output.shapes {
        collect(&clipped.shape, &mut colours);
    }
    colours
}

#[test]
fn the_perk_chart_uses_the_hud_colour_and_the_pages_the_pipboy_colour() {
    let colours = colours();
    let hud = colours.tint_for(UiColourSet::Hud).srgb_color32();
    let pipboy = colours.tint_for(UiColourSet::Pipboy).srgb_color32();
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let model = populated_model();
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };

    screen.show(Screen::PerkChart, None);
    let chart_frame = paint(&mut screen, &snapshot, 0.5);
    let chart = filled_colours(&chart_frame);
    let chart_text = text_colours(&chart_frame);
    screen.show(Screen::Shell(TabId::Sub(SubTab::Perks)), None);
    let shell = filled_colours(&paint(&mut screen, &snapshot, 0.5));

    assert!(
        chart.contains(&hud),
        "the level box is drawn in the HUD colour"
    );
    assert!(
        !chart_text.is_empty()
            && chart_text
                .iter()
                .filter(|colour| **colour != egui::Color32::BLACK)
                .all(|colour| is_shade_of(*colour, hud)),
        "every chart text but its black drop shadow is a visible shade of the HUD colour"
    );
    assert!(
        !chart.contains(&pipboy),
        "nothing on the chart is Pip-Boy coloured"
    );
    assert!(
        shell.contains(&pipboy),
        "the page is drawn in the Pip-Boy colour"
    );
}

#[test]
fn the_perk_chart_key_on_perks_opens_the_chart() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let model = populated_model();
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };

    screen.show(Screen::Shell(TabId::Sub(SubTab::Perks)), None);
    screen.dispatch(ShellInput::Nav(NavInput::Hint(HintKey::T)), &snapshot);

    assert_eq!(screen.nav().screen(), Screen::PerkChart);
}

#[test]
fn inventory_keys_emit_the_matching_actions() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let model = populated_model();
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };
    let weapon = model
        .inventory
        .listed(InventoryCategory::Weapons, SortMode::Alphabetical)[0]
        .id;

    screen.show(Screen::Shell(TabId::Sub(SubTab::Weapons)), None);
    screen.dispatch(ShellInput::Nav(NavInput::Hint(HintKey::E)), &snapshot);
    screen.dispatch(ShellInput::Nav(NavInput::Hint(HintKey::R)), &snapshot);
    screen.dispatch(ShellInput::Nav(NavInput::Hint(HintKey::Tab)), &snapshot);
    screen.dispatch(ShellInput::Nav(NavInput::Hint(HintKey::C)), &snapshot);

    let actions = screen.take_actions();
    assert_eq!(actions[0], PipBoyAction::Unequip(weapon));
    assert!(matches!(
        actions.last(),
        Some(PipBoyAction::SetSortMode {
            category: InventoryCategory::Weapons,
            ..
        })
    ));
    assert!(!actions.iter().any(|a| matches!(a, PipBoyAction::Close)));
}

/// A point inside the INV title of the test layout.
fn inv_title() -> Pos2 {
    let x = crate::rendering::pipboy::test_layout::TITLE_PITCH as f32 + 50.0;
    Pos2::new(x, 10.0)
}

#[test]
fn a_click_on_a_page_title_selects_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let model = populated_model();
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };
    paint(&mut screen, &snapshot, 0.0);
    let before = screen.nav().sub_index();

    // The page title row is hit-tested before the sub-tab strip: STAT is already selected.
    screen.dispatch(ShellInput::Nav(NavInput::Clicked(inv_title())), &snapshot);

    assert_eq!(before, 0);
    assert_eq!(screen.nav().page(), Page::Inv);
}

#[test]
fn a_notify_request_shows_on_the_message_line_and_fades_after_three_seconds() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let model = populated_model();
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };

    screen
        .requests
        .push(super::tab::ShellRequest::Notify("Nothing to show".into()));
    screen.apply_requests();
    assert_eq!(screen.notice.text(), Some("Nothing to show"));

    paint(&mut screen, &snapshot, 1.0);
    assert_eq!(screen.notice.text(), Some("Nothing to show"));
    paint(&mut screen, &snapshot, 3.5);
    assert_eq!(screen.notice.text(), None);
}

#[test]
fn a_new_sim_rejection_is_shown_as_the_games_text_once_per_change() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let mut model = populated_model();
    model.reject(crate::sim::pipboy::PipBoyActionError::PerkSpecialTooLow {
        perk: crate::sim::pipboy::PerkId("perk".to_owned()),
    });
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };

    paint(&mut screen, &snapshot, 0.0);
    assert_eq!(screen.notice.text(), Some("Notice refused"));

    screen.notice.clear();
    paint(&mut screen, &snapshot, 0.1);
    assert_eq!(screen.notice.text(), None);
}

#[test]
fn a_refusal_with_a_game_setting_is_left_to_the_hud_message_list() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    for error in [
        crate::sim::pipboy::PipBoyActionError::Airborne,
        crate::sim::pipboy::PipBoyActionError::KeyNotDroppable(ItemId(4)),
    ] {
        let mut model = populated_model();
        model.reject(error);
        let snapshot = PipBoySnapshot {
            model: &model,
            clock: crate::sim::WorldClock::fixture().date(),
            vitals: vitals(),
        };
        paint(&mut screen, &snapshot, 0.0);
        assert_eq!(screen.notice.text(), None);
    }
}

#[test]
fn a_rejection_the_game_has_no_text_for_is_not_shown_to_the_player() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let mut model = populated_model();
    model.reject(crate::sim::pipboy::PipBoyActionError::UnknownItem(ItemId(
        9,
    )));
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };

    paint(&mut screen, &snapshot, 0.0);
    assert_eq!(screen.notice.text(), None);
}

#[test]
fn page_and_chrome_input_is_swallowed_while_the_tab_is_modal() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let model = populated_model();
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };
    screen.show(Screen::Shell(TabId::Sub(SubTab::Weapons)), None);
    paint(&mut screen, &snapshot, 0.0);
    screen.dispatch(ShellInput::Nav(NavInput::Hint(HintKey::Q)), &snapshot);
    assert!(screen.active_tab_is_modal());

    screen.dispatch(ShellInput::NextPage, &snapshot);
    screen.dispatch(ShellInput::PrevPage, &snapshot);
    screen.dispatch(ShellInput::Nav(NavInput::Clicked(inv_title())), &snapshot);
    screen.dispatch(ShellInput::Nav(NavInput::NextSubTab), &snapshot);

    assert_eq!(screen.nav().tab(), TabId::Sub(SubTab::Weapons));
    assert!(screen.active_tab_is_modal());

    screen.dispatch(ShellInput::Close, &snapshot);
    assert!(!screen.active_tab_is_modal());
    assert_eq!(screen.take_actions(), []);
}

#[test]
fn opening_the_pip_boy_drops_a_prompt_left_open() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let model = populated_model();
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };
    screen.show(Screen::Shell(TabId::Sub(SubTab::Weapons)), None);
    screen.dispatch(ShellInput::Nav(NavInput::Hint(HintKey::Q)), &snapshot);
    assert!(screen.active_tab_is_modal());

    screen.reset_session();

    assert!(!screen.active_tab_is_modal());
}

#[test]
fn the_cursor_seen_while_closed_hovers_and_clicks_on_the_first_open_frame() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let model = populated_model();
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };
    let (stage, fraction) = screen.stages.of(Screen::Shell(TabId::Map));
    let fit = StageFit::new(stage, WINDOW, fraction);
    let title = inv_title();
    let window = fit.origin_px + title.to_vec2() * fit.scale;
    let moved = winit::event::WindowEvent::CursorMoved {
        device_id: winit::event::DeviceId::dummy(),
        position: winit::dpi::PhysicalPosition::new(f64::from(window.x), f64::from(window.y)),
    };

    screen.observe_window_event(&moved);
    screen.reset_session();
    paint(&mut screen, &snapshot, 0.0);
    let press = winit::event::WindowEvent::MouseInput {
        device_id: winit::event::DeviceId::dummy(),
        state: winit::event::ElementState::Pressed,
        button: winit::event::MouseButton::Left,
    };
    screen.handle_window_event(&press, &snapshot);

    assert_eq!(screen.nav().page(), Page::Inv);
}

#[test]
fn rank_keys_on_a_perk_without_rank_data_do_not_panic() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let mut model = populated_model();
    let rankless = PerkDefinition {
        id: PerkId("empty".into()),
        name: "Rankless".into(),
        ranks: Vec::new(),
        vault_boy_swf: None,
        chart: None,
        sex: None,
    };
    let mut catalog = (*model.catalog).clone();
    catalog.perks = vec![rankless];
    model.catalog = Arc::new(catalog);
    model.perks.0.clear();
    model.perks.0.insert(PerkId("empty".into()), 1);
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };

    screen.show(Screen::Shell(TabId::Sub(SubTab::Perks)), None);
    screen.dispatch(ShellInput::Nav(NavInput::Hint(HintKey::Ctrl)), &snapshot);
    screen.dispatch(ShellInput::Nav(NavInput::Hint(HintKey::Alt)), &snapshot);
    paint(&mut screen, &snapshot, 0.0);
}

#[test]
fn stimpak_and_radaway_keys_do_nothing_without_the_item() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let model = PipBoyModel::new(Arc::default());
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };

    screen.show(Screen::Shell(TabId::Sub(SubTab::Status)), None);
    screen.dispatch(ShellInput::Nav(NavInput::Hint(HintKey::E)), &snapshot);
    screen.dispatch(ShellInput::Nav(NavInput::Hint(HintKey::R)), &snapshot);

    assert_eq!(screen.take_actions(), []);
}

fn read_pixels(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    size: [u32; 2],
) -> Vec<u8> {
    let padded = (size[0] * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("pipboy readback"),
        size: u64::from(padded * size[1]),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(size[1]),
            },
        },
        wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
    );
    queue.submit(std::iter::once(encoder.finish()));
    let (sender, receiver) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            sender
                .send(result)
                .expect("the test outlives its map callback");
        });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("readback poll");
    receiver.recv().unwrap().expect("readback map");
    let data = buffer
        .slice(..)
        .get_mapped_range()
        .expect("mapped")
        .to_vec();
    buffer.unmap();
    let row_bytes = (size[0] * 4) as usize;
    (0..size[1] as usize)
        .flat_map(|row| data[row * padded as usize..][..row_bytes].to_vec())
        .collect()
}

#[test]
fn a_frame_reaches_the_target_inside_the_stage_and_leaves_the_bars_untouched() {
    use crate::rendering::egui_pass::{EguiPass, EguiTarget};
    use crate::rendering::gpu_profiler::{GpuPass, GpuProfiler};

    let Some((device, queue)) = crate::rendering::gpu_test::test_device("pipboy frame") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let model = populated_model();
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };
    let size = [1920_u32, 1080];
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pipboy target"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut pass = EguiPass::new(&device, wgpu::TextureFormat::Rgba8Unorm);
    let mut profiler = GpuProfiler::new(&device, &queue);

    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    screen.show(Screen::Shell(TabId::Sub(SubTab::Weapons)), None);
    profiler.begin_frame();
    let mut frame = screen.paint_frame(Vec2::new(size[0] as f32, size[1] as f32), &snapshot, 0.5);
    if let Some(hints) = &mut frame.hints {
        hints.output.textures_delta.clear();
    }
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let target = EguiTarget {
        label: "pipboy test",
        view: &view,
        size_in_pixels: size,
        pixels_per_point: frame.fit.scale,
        profiled_as: GpuPass::Hud,
        clear: None,
    };
    pass.draw(
        &device,
        &queue,
        &mut encoder,
        &profiler,
        &target,
        &screen.ctx,
        frame.output,
    );
    queue.submit(std::iter::once(encoder.finish()));
    let error = pollster::block_on(scope.pop());
    assert!(error.is_none(), "{error:?}");

    let pixels = read_pixels(&device, &queue, &texture, size);
    let lit = |x0: u32, x1: u32, y0: u32, y1: u32| {
        (y0..y1).any(|y| {
            (x0..x1).any(|x| {
                let at = ((y * size[0] + x) * 4) as usize;
                pixels[at..at + 3].iter().any(|channel| *channel != 0)
            })
        })
    };
    let (stage, fraction) = screen.stages.of(Screen::Shell(TabId::Map));
    let fit = StageFit::new(stage, Vec2::new(size[0] as f32, size[1] as f32), fraction);
    let header_x = (fit.origin_px.x + 33.0 * fit.scale) as u32;
    let header_end = (fit.origin_px.x + 862.0 * fit.scale) as u32;
    assert!(lit(
        header_x,
        header_end,
        (fit.origin_px.y + 15.0 * fit.scale) as u32,
        (fit.origin_px.y + 60.0 * fit.scale) as u32
    ));
    assert!(
        !lit(0, fit.origin_px.x as u32 - 2, 0, size[1] / 2),
        "the left bar holds nothing above the screen-space hint bar"
    );

    let stage_pixel = |x: f32, y: f32| {
        let px = (fit.origin_px.x + x * fit.scale) as u32;
        let py = (fit.origin_px.y + y * fit.scale) as u32;
        let at = ((py * size[0] + px) * 4) as usize;
        [pixels[at], pixels[at + 1], pixels[at + 2]]
    };
    let installed = crate::rendering::pipboy::test_layout::pipboy_layout();
    let list = &crate::rendering::pipboy::pages::inv::LIST;
    let origin = installed.get(&list.list).unwrap().world.matrix;
    let border = installed.get(&list.border).unwrap().local.matrix;
    let bar = OutlinedShape::resolve(&installed, &list.entry_border)
        .unwrap()
        .bounds()
        .translate(Vec2::new(origin.tx, origin.ty + border.ty));
    let selection_bar = stage_pixel(bar.max.x - 1.0, bar.max.y - 1.0);
    assert!(
        selection_bar[1] > 150,
        "the first list row is selected: {selection_bar:?}"
    );
    assert_eq!(
        stage_pixel(bar.min.x - 5.0, bar.center().y),
        [0, 0, 0],
        "nothing lies left of the list bar"
    );
}

#[test]
fn the_pipboys_declared_layout_keys_resolve_against_a_complete_layout() {
    let layout = crate::rendering::pipboy::test_layout::pipboy_layout();
    layout.validate(&[&super::LAYOUT_KEYS]).unwrap();
}

#[test]
fn a_layout_missing_the_hp_text_aborts_with_its_key() {
    let layout = crate::ui_layout::test_support::layout_with_movie(
        "PipboyMenu",
        &crate::ui_layout::test_support::set_text_movie(),
    );
    let error = layout.validate(&[&super::LAYOUT_KEYS]).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Menu_mc/BottomBar_mc/Info_mc:StatsPage/HP_tf")
    );
}

#[test]
fn a_player_marker_start_value_is_two_numbers_or_an_error_naming_the_switch() {
    assert_eq!(
        super::parse_player_marker("-72379, 80148.5").unwrap(),
        (-72379.0, 80148.5)
    );
    for bad in ["", "5", "1,2,3", "a,b", "1,", "nan,1", "1,inf"] {
        let message = super::parse_player_marker(bad).unwrap_err().to_string();
        assert!(
            message.contains("OPENFO4_PLAYER_MARKER"),
            "{bad}: {message}"
        );
    }
}

#[test]
fn an_unknown_marker_start_value_is_an_error_naming_the_switch() {
    use crate::sim::pipboy::MarkerDiscoveryStart;
    assert_eq!(
        super::parse_marker_discovery("authored").unwrap(),
        MarkerDiscoveryStart::Authored
    );
    let message = super::parse_marker_discovery("some")
        .unwrap_err()
        .to_string();
    assert!(
        message.contains("OPENFO4_MAP_MARKERS") && message.contains("'some'"),
        "{message}"
    );
}

const WRIST_TEXTURE: Vec2 = Vec2::new(1280.0, 1024.0);

fn on_wrist(screen: &mut PipBoyScreen) {
    screen.set_wrist_screen(Some(super::WristScreen {
        texture_px: WRIST_TEXTURE,
        projected: super::screen_mapping::ProjectedScreen::default(),
    }));
}

#[test]
fn on_the_wrist_the_shell_fills_the_screen_texture_and_the_perk_chart_stays_on_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let model = populated_model();
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };
    on_wrist(&mut screen);

    screen.show(Screen::Shell(TabId::Map), None);
    let shell = paint(&mut screen, &snapshot, 0.5);
    assert!(shell.on_wrist);
    let in_texture = egui::Rect::from_min_size(Pos2::ZERO, WRIST_TEXTURE);
    let to_texture = |stage: Pos2| shell.fit.origin_px + stage.to_vec2() * shell.fit.scale;
    assert!(in_texture.contains(to_texture(super::SHELL_CONTENT.min)));
    assert!(in_texture.contains(to_texture(super::SHELL_CONTENT.max)));

    screen.show(Screen::PerkChart, None);
    let chart = paint(&mut screen, &snapshot, 0.5);
    let (chart_stage, fraction) = screen.stages.of(Screen::PerkChart);
    assert!(!chart.on_wrist);
    assert_eq!(chart.fit, StageFit::new(chart_stage, WINDOW, fraction));
}

#[test]
fn the_shells_hints_come_in_a_frame_of_their_own_at_the_density_of_the_hint_movie_on_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let model = populated_model();
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };
    on_wrist(&mut screen);
    let shell = Screen::Shell(TabId::Sub(SubTab::Weapons));
    screen.show(shell, Some(0));

    let frame = paint(&mut screen, &snapshot, 0.5);

    let hints = frame.hints.expect("the inventory shows hints");
    assert_ne!(hints.output.shapes.len(), 0, "the hint bar paints");
    assert_eq!(
        hints.pixels_per_point,
        (WINDOW.x / HINT_MOVIE.x).min(WINDOW.y / HINT_MOVIE.y)
    );
}

#[test]
fn the_overlay_switch_reads_one_zero_true_and_false_only() {
    assert!(super::parse_switch(" 1 ").unwrap());
    assert!(super::parse_switch("true").unwrap());
    assert!(!super::parse_switch("0").unwrap());
    assert!(!super::parse_switch("false").unwrap());
    assert!(super::parse_switch("yes").is_err());
}

#[test]
fn the_uploads_of_what_goes_over_the_window_are_taken_out_and_the_wrist_stage_keeps_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let model = populated_model();
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };
    screen.show(Screen::Shell(TabId::Sub(SubTab::Weapons)), Some(0));

    let mut window = screen.paint_frame(WINDOW, &snapshot, 0.5);
    let mut uploads = super::take_window_uploads(&mut window);
    assert!(window.output.textures_delta.is_empty());
    assert!(
        window
            .hints
            .as_ref()
            .is_some_and(|hints| hints.output.textures_delta.is_empty())
    );
    let mut stage = uploads
        .stage
        .take()
        .expect("the stage goes over the window");
    let mut hints = uploads.hints.take().expect("the hint bar shows");
    assert!(!stage.is_empty(), "the first frame uploads the font atlas");
    assert!(!hints.is_empty(), "the hint bar's context uploads its own");
    stage.clear();
    hints.clear();

    on_wrist(&mut screen);
    let mut wrist = screen.paint_frame(WINDOW, &snapshot, 0.5);
    let uploads = super::take_window_uploads(&mut wrist);
    assert!(uploads.stage.is_none(), "drawn into the texture at once");
    wrist.output.textures_delta.clear();
    uploads
        .hints
        .into_iter()
        .for_each(|mut hints| hints.clear());
}

#[test]
fn on_the_wrist_the_shell_sits_centred_in_the_glass_with_the_originals_margins() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = screen(dir.path());
    let model = populated_model();
    let snapshot = PipBoySnapshot {
        model: &model,
        clock: crate::sim::WorldClock::fixture().date(),
        vitals: vitals(),
    };
    let glass = egui::Rect::from_min_max(Pos2::new(0.1, 0.2), Pos2::new(0.9, 0.8));
    let no_geometry = crate::assets::types::skinned_mesh::SkinnedPart {
        vertices: Vec::new(),
        skin_vertices: Vec::new(),
        indices: Vec::new(),
        material_name: None,
        skin: 0,
        node: String::new(),
    };
    let projected = super::screen_mapping::ScreenSurface::from_part(&no_geometry, glass).project(
        glam::Mat4::IDENTITY,
        glam::Mat4::IDENTITY,
        WINDOW,
    );
    screen.set_wrist_screen(Some(super::WristScreen {
        texture_px: WRIST_TEXTURE,
        projected,
    }));
    screen.show(Screen::Shell(TabId::Map), None);

    let fit = paint(&mut screen, &snapshot, 0.5).fit;

    let to_texture = |stage: Pos2| fit.origin_px + stage.to_vec2() * fit.scale;
    let drawn = egui::Rect::from_min_max(
        to_texture(super::SHELL_CONTENT.min),
        to_texture(super::SHELL_CONTENT.max),
    );
    let glass_px = egui::Rect::from_min_max(
        Pos2::new(0.1 * WRIST_TEXTURE.x, 0.2 * WRIST_TEXTURE.y),
        Pos2::new(0.9 * WRIST_TEXTURE.x, 0.8 * WRIST_TEXTURE.y),
    );
    let margins = [
        (drawn.min.x - glass_px.min.x) / glass_px.width(),
        (glass_px.max.x - drawn.max.x) / glass_px.width(),
        (drawn.min.y - glass_px.min.y) / glass_px.height(),
        (glass_px.max.y - drawn.max.y) / glass_px.height(),
    ];
    let wanted = [
        super::GLASS_MARGINS.left,
        super::GLASS_MARGINS.right,
        super::GLASS_MARGINS.top,
        super::GLASS_MARGINS.bottom,
    ];
    assert!(
        margins
            .iter()
            .zip(wanted)
            .all(|(got, want)| *got >= want - 1e-4),
        "inside the original's margins: {margins:?}"
    );
    assert!(
        margins
            .iter()
            .zip(wanted)
            .any(|(got, want)| (got - want).abs() < 1e-4),
        "as large as they allow: {margins:?}"
    );
    let content_centre = glass_px.min
        + glass_px.size()
            * Vec2::new(
                (1.0 + super::GLASS_MARGINS.left - super::GLASS_MARGINS.right) / 2.0,
                (1.0 + super::GLASS_MARGINS.top - super::GLASS_MARGINS.bottom) / 2.0,
            );
    assert!((drawn.center() - content_centre).length() < 1e-2);
}

const WRIST_BACKGROUND: u8 = 100;
/// Premultiplied: the colour (0, 60, 0) at alpha 128 of 255.
const WRIST_FILL: egui::Color32 = egui::Color32::from_rgba_premultiplied(0, 60, 0, 128);
const WRIST_FILL_PIXEL: [u32; 2] = [320, 512];
/// The pixel whose centre the white shape's right edge runs through.
const WRIST_EDGE_PIXEL: [u32; 2] = [900, 512];

/// The RGBA bytes of a wrist screen pixel after the stage pass painted, over an opaque grey, a
/// translucent fill on the left half and a white shape whose edge covers half of
/// `WRIST_EDGE_PIXEL`.
fn wrist_screen_pixel(test: &str, pixel: [u32; 2]) -> Option<[u8; 4]> {
    use crate::rendering::egui_pass::EguiTarget;
    use crate::rendering::gpu_profiler::{GpuPass, GpuProfiler};
    use crate::rendering::gpu_test::{read_mip, test_device};

    let (device, queue) = test_device(test)?;
    let (mut pass, screen_texture) =
        super::stage_pass_and_wrist_screen(&device, wgpu::TextureFormat::Rgba8UnormSrgb);
    let size = screen_texture.size_px();
    let edge_x = WRIST_EDGE_PIXEL[0] as f32 + 0.5;
    let ctx = egui::Context::default();
    let output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            ..Default::default()
        },
        |_ui| {
            let painter = ctx.layer_painter(egui::LayerId::background());
            painter.rect_filled(
                Rect::from_min_size(Pos2::ZERO, size),
                0.0,
                egui::Color32::from_gray(WRIST_BACKGROUND),
            );
            painter.rect_filled(
                Rect::from_min_max(Pos2::ZERO, Pos2::new(size.x / 2.0, size.y)),
                0.0,
                WRIST_FILL,
            );
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(edge_x - 100.0, 0.0),
                    Pos2::new(edge_x, 0.0),
                    Pos2::new(edge_x, size.y),
                    Pos2::new(edge_x - 100.0, size.y),
                ],
                egui::Color32::WHITE,
                egui::Stroke::NONE,
            ));
        },
    );
    let mut profiler = GpuProfiler::new(&device, &queue);
    profiler.begin_frame();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let target = EguiTarget {
        label: "wrist screen test",
        view: screen_texture.render_view(),
        size_in_pixels: screen_texture.size(),
        pixels_per_point: 1.0,
        profiled_as: GpuPass::Hud,
        clear: Some(screen_texture.clear_color()),
    };
    pass.draw(
        &device,
        &queue,
        &mut encoder,
        &profiler,
        &target,
        &ctx,
        output,
    );
    queue.submit(std::iter::once(encoder.finish()));

    let [width, height] = screen_texture.size();
    let pixels = read_mip(
        &device,
        &queue,
        screen_texture.texture(),
        0,
        glam::UVec2::new(width, height),
        4,
    );
    let start = ((pixel[1] * width + pixel[0]) * 4) as usize;
    Some(pixels[start..start + 4].try_into().unwrap())
}

/// `over` (premultiplied by its `coverage`) over `under`, blended on the stored sRGB-encoded
/// bytes as Flash composites them.
fn encoded_blend(over: f32, coverage: f32, under: u8) -> f32 {
    over + (1.0 - coverage) * f32::from(under)
}

#[test]
fn a_translucent_fill_on_the_wrist_screen_blends_on_the_encoded_values() {
    let Some([_, green, _, _]) = wrist_screen_pixel("wrist translucent fill", WRIST_FILL_PIXEL)
    else {
        return;
    };

    let coverage = f32::from(WRIST_FILL.a()) / 255.0;
    let expected = encoded_blend(f32::from(WRIST_FILL.g()), coverage, WRIST_BACKGROUND);
    assert!(
        (f32::from(green) - expected).abs() <= 1.5,
        "{green} against {expected}"
    );
}

#[test]
fn an_anti_aliased_edge_on_the_wrist_screen_blends_on_the_encoded_values() {
    let Some([red, _, _, _]) = wrist_screen_pixel("wrist anti-aliased edge", WRIST_EDGE_PIXEL)
    else {
        return;
    };

    let half_coverage = 0.5;
    let expected = encoded_blend(255.0 * half_coverage, half_coverage, WRIST_BACKGROUND);
    assert!(
        (f32::from(red) - expected).abs() <= 3.0,
        "{red} against {expected}"
    );
}

mod close_log {
    use winit::keyboard::KeyCode;

    use super::*;
    use crate::diag::Channel;
    use crate::diag::test_support::{infos, only, with_config};

    fn closing(
        act: impl FnOnce(&mut PipBoyScreen, &PipBoySnapshot<'_>),
    ) -> (Vec<String>, Vec<PipBoyAction>) {
        let dir = tempfile::tempdir().unwrap();
        let mut screen = screen(dir.path());
        let model = populated_model();
        let snapshot = PipBoySnapshot {
            model: &model,
            clock: crate::sim::WorldClock::fixture().date(),
            vitals: vitals(),
        };
        let logged = infos(|| act(&mut screen, &snapshot));
        (logged, screen.take_actions())
    }

    #[test]
    fn a_dispatched_close_logs_the_key_table_source() {
        let _guard = with_config(only(Channel::PipboyClose));

        let (logged, actions) =
            closing(|screen, snapshot| screen.dispatch(ShellInput::Close, snapshot));

        assert_eq!(logged, ["pipboy-close: source=key-table"]);
        assert_eq!(actions, [PipBoyAction::Close]);
    }

    #[test]
    fn request_close_logs_the_tab_release_source() {
        let _guard = with_config(only(Channel::PipboyClose));

        let (logged, actions) = closing(PipBoyScreen::request_close);

        assert_eq!(logged, ["pipboy-close: source=tab-release"]);
        assert_eq!(actions, [PipBoyAction::Close]);
    }

    #[test]
    fn the_escape_key_logs_the_key_table_source() {
        let _guard = with_config(only(Channel::PipboyClose));

        let (logged, actions) =
            closing(|screen, snapshot| screen.handle_key(KeyCode::Escape, true, snapshot));

        assert_eq!(logged, ["pipboy-close: source=key-table"]);
        assert_eq!(actions, [PipBoyAction::Close]);
    }

    #[test]
    fn a_key_that_is_not_a_close_logs_nothing() {
        let _guard = with_config(only(Channel::PipboyClose));

        let (logged, actions) =
            closing(|screen, snapshot| screen.handle_key(KeyCode::KeyA, true, snapshot));

        assert_eq!(logged, Vec::<String>::new());
        assert_eq!(actions, []);
    }

    #[test]
    fn a_close_the_screen_takes_for_itself_logs_nothing_and_pushes_no_action() {
        let _guard = with_config(only(Channel::PipboyClose));

        let (logged, actions) = closing(|screen, snapshot| {
            screen.show(Screen::PerkChart, None);
            screen.dispatch(ShellInput::Close, snapshot);
        });

        assert_eq!(logged, Vec::<String>::new());
        assert_eq!(actions, []);
    }

    #[test]
    fn with_the_channel_off_the_close_still_happens_silently() {
        let _guard = with_config(crate::diag::DiagnosticsConfig::default());

        let (logged, actions) = closing(PipBoyScreen::request_close);

        assert_eq!(logged, Vec::<String>::new());
        assert_eq!(actions, [PipBoyAction::Close]);
    }
}
