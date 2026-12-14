//! Every game INI setting the renderer and the streamer read, gathered and validated once
//! before the window opens, so a missing or invalid setting stops the engine at startup.

use std::path::Path;
use std::time::Duration;

use crate::assets::ini::{GameIni, IniError, IniKey};
use crate::assets::layout;
use crate::assets::types::grass_placement::GrassSettings;
use crate::assets::world_settings::LoadedGrid;
use crate::audio::MenuMusicSettings;
use crate::rendering::grass::FadeLimits;
use crate::rendering::hud::CompassMarkerSettings;
use crate::rendering::loading_screen::{LoadScreenLut, ModelControls, SceneLights};
use crate::rendering::local_lights::LightFade;
use crate::rendering::pick_settings::PickSettings;
use crate::rendering::pipboy_key::PipboyKeySettings;
use crate::rendering::post::depth_of_field::BokehGate;
use crate::rendering::post::night_sky::SunSizes;
use crate::rendering::script_link::update_budget;
use crate::rendering::shadows::lamps::LampShadowConfig;
use crate::rendering::shadows::settings::ShadowConfig;
use crate::rendering::texture_streaming::TextureStreamingConfig;
use crate::rendering::ui_colour::UiColours;
use crate::rendering::water::WaterConfig;
use crate::rendering::world_streamer::MAX_GRIDS_TO_LOAD;
use crate::sim::MouseLookSettings;
use crate::video::MenuVideoSettings;

/// The key the world is drawn with in first person: vanilla ignores `fDefaultWorldFOV` there.
/// Measured for first person only; despite the name this is not a general world angle. A
/// third-person camera needs its own source (`fDefaultWorldFOV` is the candidate, uncaptured).
const WORLD_FOV: IniKey = IniKey::new("Interface", "fDefault1stPersonFOV");
const SHOW_COMPASS: IniKey = IniKey::new("Interface", "bShowCompass");
const SAFE_ZONE_X: IniKey = IniKey::new("Interface", "fSafeZoneXWide");
/// The vertical safe-zone margin the game uses: its INI key is misspelled in every shipped INI
/// ("fSafeZoneYWid"), so the game's built-in value applies.
const SAFE_ZONE_Y: f32 = 36.0;

/// The margins interface movies keep from the screen edges, in pixels of a 1280 x 720 movie.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SafeZone {
    pub x: f32,
    pub y: f32,
}

impl SafeZone {
    fn from_ini(ini: &GameIni) -> Result<Self, IniError> {
        Ok(Self {
            x: ini.require_non_negative(SAFE_ZONE_X)?,
            y: SAFE_ZONE_Y,
        })
    }
}

#[derive(Debug, Clone)]
pub struct GameSettings {
    /// The first-person field of view in Bethesda degrees, horizontal at 16:9 (`fDefault1stPersonFOV`).
    /// Captures show vanilla draws the world with it in first person and ignores `fDefaultWorldFOV`
    /// there. The first-person meshes do not follow it: they keep their size when it is 30
    /// (`pipboy_frame::FIRST_PERSON_MESH_FOV_BASE`).
    pub first_person_fov_beth: f32,
    pub ui_colours: UiColours,
    pub safe_zone: SafeZone,
    /// Whether the HUD draws the compass.
    pub show_compass: bool,
    /// Where and how large the compass draws its marker icons.
    pub compass_markers: CompassMarkerSettings,
    pub shadows: ShadowConfig,
    pub lamp_shadows: LampShadowConfig,
    pub light_fade: LightFade,
    pub texture_streaming: TextureStreamingConfig,
    pub loaded_grid: LoadedGrid,
    pub grass_fade_limits: FadeLimits,
    pub grass_placement: GrassSettings,
    pub water: WaterConfig,
    /// The depth of field gate in normal gameplay.
    pub bokeh_gate: BokehGate,
    pub sun: SunSizes,
    /// The lights of the loading screens' 3D scene.
    pub loading_lights: SceneLights,
    /// The colour LUT the loading screens' 3D scene is graded with.
    pub loading_screen_lut: LoadScreenLut,
    /// How the loading screens' 3D model answers the viewer.
    pub loading_model: ModelControls,
    pub menu_music: MenuMusicSettings,
    pub menu_video: MenuVideoSettings,
    /// What E reaches and how long a hold grabs.
    pub pick: PickSettings,
    /// How the view's turns reach the player's graph as mouse input.
    pub mouse_look: MouseLookSettings,
    /// How long Tab may stay down and still open the Pip-Boy.
    pub pipboy_key: PipboyKeySettings,
    /// How long the scripts may run per frame.
    pub script_budget: Duration,
}

impl GameSettings {
    /// The base field of view of the first-person world camera (walk and fly), in the convention
    /// of [`Self::first_person_fov_beth`]: `override_beth` when a dev override is given. Not for a
    /// third-person camera, which has no measured source yet.
    pub fn world_fov_beth(&self, override_beth: Option<f32>) -> f32 {
        override_beth.unwrap_or(self.first_person_fov_beth)
    }

    /// Reads the INI cascade the installer copied into `<asset_root>/data`.
    pub fn load(asset_root: &Path) -> Result<Self, IniError> {
        Self::from_ini(&GameIni::load(&asset_root.join(layout::DATA_DIR))?)
    }

    pub fn from_ini(ini: &GameIni) -> Result<Self, IniError> {
        let shadows = ShadowConfig::from_ini(ini)?;
        let loaded_grid = LoadedGrid::from_ini(ini, MAX_GRIDS_TO_LOAD)?;
        Ok(Self {
            first_person_fov_beth: ini.require_valid::<f32>(
                WORLD_FOV,
                "a number above 0 and below 180",
                |fov| *fov > 0.0 && *fov < 180.0,
            )?,
            ui_colours: UiColours::from_ini(ini)?,
            safe_zone: SafeZone::from_ini(ini)?,
            show_compass: ini.require_flag(SHOW_COMPASS)?,
            compass_markers: CompassMarkerSettings::from_ini(ini)?,
            lamp_shadows: LampShadowConfig::from_ini(ini, &shadows)?,
            shadows,
            light_fade: LightFade::from_ini(ini)?,
            texture_streaming: TextureStreamingConfig::from_ini(ini)?,
            loaded_grid,
            grass_fade_limits: FadeLimits::from_ini(ini, loaded_grid)?,
            grass_placement: GrassSettings::from_ini(ini)?,
            water: WaterConfig::from_ini(ini)?,
            bokeh_gate: BokehGate::gameplay_from_ini(ini)?,
            sun: SunSizes::from_ini(ini)?,
            loading_lights: SceneLights::from_ini(ini)?,
            loading_screen_lut: LoadScreenLut::from_ini(ini)?,
            loading_model: ModelControls::from_ini(ini)?,
            menu_music: MenuMusicSettings::from_ini(ini)?,
            menu_video: MenuVideoSettings::from_ini(ini)?,
            pick: PickSettings::from_ini(ini)?,
            mouse_look: MouseLookSettings::from_ini(ini)?,
            pipboy_key: PipboyKeySettings::from_ini(ini)?,
            script_budget: update_budget(ini)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rendering::test_support::{FULL_INI, ini_with};

    fn without(key: &str) -> GameIni {
        let kept: Vec<_> = FULL_INI
            .lines()
            .filter(|line| line.split_once('=').is_none_or(|(name, _)| name != key))
            .collect();
        GameIni::from_texts([kept.join("\n").as_str()])
    }

    fn fixture_keys() -> Vec<&'static str> {
        FULL_INI
            .lines()
            .filter_map(|line| line.split_once('=').map(|(key, _)| key))
            .collect()
    }

    #[test]
    fn a_complete_ini_gives_the_settings() {
        let settings = GameSettings::from_ini(&ini_with("")).unwrap();
        assert!((settings.first_person_fov_beth - 85.0).abs() < 1e-6);
        assert_eq!(settings.loaded_grid.radius(), 3);
        assert_eq!(settings.grass_placement.min_grass_size, 30);
        assert_eq!(settings.texture_streaming.max_anisotropy, 8);
        assert!((settings.grass_fade_limits.configured_start_game_units - 3000.0).abs() < 1e-3);
        assert!(!settings.water.reflections);
        assert!((settings.water.lod_range_game_units - 120_000.0).abs() < 1e-3);
        assert!(!settings.bokeh_gate.setting_enabled);
        assert!(settings.menu_music.enabled);
        assert!(settings.menu_video.enabled);
        assert_eq!(settings.safe_zone, SafeZone { x: 50.0, y: 36.0 });
        assert!(!settings.show_compass);
        assert_eq!(settings.compass_markers, CompassMarkerSettings::original());
        assert_eq!(
            settings.pick,
            crate::rendering::pick_settings::ORIGINAL_PICK_DEFAULTS
        );
    }

    #[test]
    fn the_pick_settings_an_ini_sets_reach_the_game_settings() {
        let settings = GameSettings::from_ini(&ini_with(
            "[Interface]\nfActivatePickLength=300\nfActivatePickRadius=40\n[Controls]\nfZKeyDelay=1.0\n",
        ))
        .unwrap();
        assert!((settings.pick.reach() - 30.0).abs() < 1e-5);
        assert!((settings.pick.radius() - 4.0).abs() < 1e-5);
        assert_eq!(settings.pick.grab_hold(), std::time::Duration::from_secs(1));
    }

    #[test]
    fn the_mouse_look_settings_of_the_ini_reach_the_game_settings() {
        let settings = GameSettings::from_ini(&ini_with("")).unwrap();
        let controls = GameIni::from_texts([
            "[Controls]\nfMouseHeadingXScale=.03\nfMouseHeadingYScale=.025\nfMouseHeadingSensitivity=0.05\n",
        ]);
        assert_eq!(
            settings.mouse_look,
            MouseLookSettings::from_ini(&controls).unwrap()
        );
    }

    #[test]
    fn the_pipboy_light_delay_of_the_ini_reaches_the_game_settings() {
        let default = GameSettings::from_ini(&ini_with("")).unwrap();
        assert_eq!(
            default.pipboy_key.light_delay(),
            std::time::Duration::from_millis(300)
        );
        let set = GameSettings::from_ini(&ini_with("[Controls]\nfPipboyLightDelay=0.5\n")).unwrap();
        assert_eq!(
            set.pipboy_key.light_delay(),
            std::time::Duration::from_millis(500)
        );
    }

    #[test]
    fn load_reads_the_cascade_from_the_data_directory_of_the_asset_root() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join(layout::DATA_DIR);
        std::fs::create_dir(&data).unwrap();
        std::fs::write(data.join("Fallout4_Default.ini"), FULL_INI).unwrap();
        std::fs::write(
            data.join("Fallout4Prefs.ini"),
            "[Display]\niMaxAnisotropy=4\n",
        )
        .unwrap();

        let settings = GameSettings::load(root.path()).unwrap();

        assert_eq!(settings.texture_streaming.max_anisotropy, 4);
        assert!((settings.first_person_fov_beth - 85.0).abs() < 1e-6);
    }

    #[test]
    fn load_without_a_data_directory_is_a_missing_file_error() {
        let root = tempfile::tempdir().unwrap();
        let error = GameSettings::load(root.path()).unwrap_err();
        assert!(matches!(error, IniError::MissingFile { .. }), "{error}");
    }

    #[test]
    fn dropping_any_one_setting_is_an_error_naming_exactly_that_setting() {
        for key in fixture_keys() {
            if key == "fDefaultWorldFOV" {
                continue; // present in every install, read by nothing
            }
            let error = GameSettings::from_ini(&without(key)).unwrap_err();
            assert!(
                matches!(&error, IniError::MissingKey { key: missing, .. } if *missing == key),
                "{key}: {error}"
            );
        }
    }

    #[test]
    fn the_compass_switch_must_be_0_or_1() {
        let shown = GameSettings::from_ini(&ini_with("bShowCompass=1\n")).unwrap();
        assert!(shown.show_compass);
        for text in ["bShowCompass=2\n", "bShowCompass=yes\n"] {
            let error = GameSettings::from_ini(&ini_with(text)).unwrap_err();
            assert!(error.to_string().contains("bShowCompass"), "{text}");
        }
    }

    #[test]
    fn the_first_person_field_of_view_must_be_a_usable_angle() {
        let key = "fDefault1stPersonFOV";
        for value in ["0", "180", "-70", "NaN", "wide"] {
            let error = GameSettings::from_ini(&ini_with(&format!("{key}={value}\n"))).unwrap_err();
            assert!(error.to_string().contains(key), "{key}={value}: {error}");
        }
    }

    #[test]
    fn the_first_person_field_of_view_accepts_the_open_interval() {
        for fov in [0.5, 70.0, 179.5] {
            let settings =
                GameSettings::from_ini(&ini_with(&format!("fDefault1stPersonFOV={fov}\n")))
                    .unwrap();
            assert!((settings.first_person_fov_beth - fov).abs() < 1e-6);
        }
    }

    #[test]
    fn the_world_is_drawn_with_the_first_person_setting_at_16_by_9_and_4_by_3() {
        let projected = |ini: &str, aspect: f32| {
            let settings = GameSettings::from_ini(&ini_with(ini)).unwrap();
            let (camera, _) = crate::rendering::initial_world_camera(&settings, None, aspect);
            let projection = camera.projection_matrix();
            let vertical = 2.0 * (1.0 / projection.y_axis.y).atan().to_degrees();
            let horizontal = 2.0 * (1.0 / projection.x_axis.x).atan().to_degrees();
            (vertical, horizontal)
        };
        let (vertical, horizontal) = projected("fDefault1stPersonFOV=80\n", 16.0 / 9.0);
        assert!((vertical - 50.54).abs() < 0.01, "{vertical}");
        assert!((horizontal - 80.0).abs() < 0.01, "{horizontal}");

        let (vertical, horizontal) = projected("fDefault1stPersonFOV=80\n", 4.0 / 3.0);
        assert!(
            (vertical - 50.54).abs() < 0.01,
            "the vertical angle is kept: {vertical}"
        );
        assert!((horizontal - 64.4).abs() < 0.1, "{horizontal}");
    }

    #[test]
    fn the_world_camera_takes_its_angle_from_the_first_person_key_and_not_from_the_world_key() {
        let world_fov = |ini: &str, override_beth: Option<f32>| {
            GameSettings::from_ini(&ini_with(ini))
                .unwrap()
                .world_fov_beth(override_beth)
        };
        let base = world_fov("", None);
        assert!((base - 85.0).abs() < 1e-6, "{base}");

        let other_world_key = world_fov("[Display]\nfDefaultWorldFOV=30\n", None);
        assert_eq!(other_world_key, base);

        let other_first_person_key = world_fov("fDefault1stPersonFOV=63\n", None);
        assert!((other_first_person_key - 63.0).abs() < 1e-6);

        assert_eq!(world_fov("", Some(55.0)), 55.0);
    }

    /// The world follows `fDefault1stPersonFOV`; the first-person meshes keep their own base,
    /// with the Pip-Boy down or up, as the frame's view sets both from the setting's world angle.
    #[test]
    fn the_meshes_keep_their_angle_where_the_first_person_setting_moves_the_world() {
        use crate::rendering::beth_fov_to_vertical;
        use crate::rendering::camera::Camera;
        use crate::rendering::first_person::body::{CameraPose, FollowedView};
        use crate::rendering::pipboy_frame::{WristFrame, follow_wrist};
        use crate::sim::pipboy::PipBoyPresence;
        let raised = FollowedView {
            pose: CameraPose {
                eye: glam::Vec3::ZERO,
                forward: glam::Vec3::NEG_Z,
                up: glam::Vec3::Y,
            },
            camera_control: -5.5909,
        };
        let angles = |setting: f32, presence: PipBoyPresence, followed: Option<&FollowedView>| {
            let settings =
                GameSettings::from_ini(&ini_with(&format!("fDefault1stPersonFOV={setting}\n")))
                    .unwrap();
            let mut camera = Camera {
                eye: glam::Vec3::ZERO,
                target: glam::Vec3::NEG_Z,
                up: glam::Vec3::Y,
                aspect: 16.0 / 9.0,
                fovy: 1.0,
                znear: 0.1,
                zfar: 1000.0,
            };
            let frame = WristFrame {
                open: !presence.is_down(),
                presence,
                world_vertical_fov_degrees: beth_fov_to_vertical(settings.world_fov_beth(None)),
                sprint_fov_adjust_beth: 0.0,
            };
            let view = follow_wrist(&mut camera, frame, followed, |_| None);
            (camera.fovy, view.viewmodel_vertical_fov_degrees)
        };
        for (presence, followed) in [
            (PipBoyPresence::Down, None),
            (PipBoyPresence::Up, Some(&raised)),
        ] {
            let (_, default_mesh) = angles(80.0, presence, followed);
            for setting in [30.0, 85.0] {
                let (world, mesh) = angles(setting, presence, followed);
                assert_eq!(world, beth_fov_to_vertical(setting), "{presence:?}");
                assert_eq!(mesh, default_mesh, "setting {setting}, {presence:?}");
            }
        }
    }

    #[test]
    fn the_initial_world_camera_and_its_base_angle_follow_the_first_person_key() {
        let build = |ini: &str, override_beth: Option<f32>| {
            let settings = GameSettings::from_ini(&ini_with(ini)).unwrap();
            crate::rendering::initial_world_camera(&settings, override_beth, 16.0 / 9.0)
        };
        let vertical = crate::rendering::beth_fov_to_vertical;

        let (camera, base) = build("", None);
        assert!((base - 85.0).abs() < 1e-6, "{base}");
        assert!(
            (camera.fovy - vertical(85.0)).abs() < 1e-4,
            "{}",
            camera.fovy
        );

        let (camera, base) = build("[Display]\nfDefaultWorldFOV=30\n", None);
        assert!((base - 85.0).abs() < 1e-6, "{base}");
        assert!(
            (camera.fovy - vertical(85.0)).abs() < 1e-4,
            "{}",
            camera.fovy
        );

        let (camera, base) = build("", Some(55.0));
        assert_eq!(base, 55.0);
        assert!(
            (camera.fovy - vertical(55.0)).abs() < 1e-4,
            "{}",
            camera.fovy
        );
    }

    #[test]
    fn a_grid_beyond_the_streamer_is_clamped_for_every_consumer() {
        let settings = GameSettings::from_ini(&ini_with("uGridsToLoad=25\n")).unwrap();
        assert_eq!(
            settings.loaded_grid.radius(),
            (MAX_GRIDS_TO_LOAD / 2) as i32
        );
        assert!(
            (settings.grass_fade_limits.grid_cap_game_units
                - settings.loaded_grid.extent_game_units())
            .abs()
                < 1e-3
        );
    }
}
