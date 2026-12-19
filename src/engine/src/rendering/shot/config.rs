//! The environment contract of the single-screenshot mode.

use std::path::PathBuf;

use winit::dpi::PhysicalSize;

use crate::anim::actor::first_person::GraphSeed;
use crate::rendering::frame_capture::{InvalidCaptureSize, capture_size, size_from_env};
use crate::rendering::pipboy_capture::CAPTURE_DIR_ENV;
use crate::rendering::shot::replay::ReplaySetupError;
use crate::utils::parse_flag;

pub const SHOT_ENV: &str = "OPENFO4_SHOT";
/// Names the loading screen (editor id or form key) to photograph instead of the world.
pub const SHOT_LOADING_SCREEN_ENV: &str = "OPENFO4_SHOT_LOADSCREEN";
/// Photographs the first-person view: the player walks at the spawn, so the arms and an opened
/// Pip-Boy (`OPENFO4_PIPBOY_OPEN`) are in the frame, instead of a parked free camera.
const SHOT_FIRST_PERSON_ENV: &str = "OPENFO4_SHOT_FIRST_PERSON";
/// With `1` the shot keeps the HUD (health, action points, crosshair, compass and the other
/// widgets it draws) in the frame.
pub const SHOT_HUD_ENV: &str = "OPENFO4_SHOT_HUD";
const SETTLE_FRAMES_ENV: &str = "OPENFO4_SHOT_SETTLE_FRAMES";
/// Names an input timeline to replay once the world is ready; `OPENFO4_SHOT` then names the
/// folder the replay writes into (see `shot::replay`).
pub const SHOT_INPUT_ENV: &str = "OPENFO4_SHOT_INPUT";
/// Steps every replayed frame by this many seconds instead of the measured frame time.
const FIXED_DT_ENV: &str = "OPENFO4_SHOT_FIXED_DT";
/// Seeds the player's animation graph choices (the idle fidgets) in a replay, a whole number from 0
/// to 2^64-1; without it a replay uses the fixed default seed.
const GRAPH_SEED_ENV: &str = "OPENFO4_GRAPH_SEED";
/// The longest fixed frame step: longer frames would hand the sim more steps than one frame takes.
const MAX_FIXED_DT: f64 = 0.25;
/// The shortest fixed frame step. An input-validation bound, not a game value: a minute of
/// timeline already takes 600000 frames at this step, and a step far below it rounds to no time
/// in the sim's `f32`.
const MIN_FIXED_DT: f64 = 0.0001;
/// Consecutive ready frames before the shot: a second at 60 fps, long enough for rain and other
/// particles to fill the view after the world settled.
const DEFAULT_SETTLE_FRAMES: u32 = 60;

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum ShotConfigError {
    #[error("{SHOT_ENV} is empty; expected the path of the .png to write")]
    EmptyPath,
    #[error("{SHOT_ENV}={0:?} does not end in .png")]
    NotPng(String),
    #[error(transparent)]
    InvalidSize(#[from] InvalidCaptureSize),
    #[error("{SETTLE_FRAMES_ENV}={0:?} is not a whole number of at least 1")]
    InvalidSettleFrames(String),
    #[error("{SHOT_FIRST_PERSON_ENV}={0:?} is not 1, true, 0 or false")]
    InvalidFirstPerson(String),
    #[error("{SHOT_FIRST_PERSON_ENV} needs {SHOT_ENV}, which names the .png to write")]
    FirstPersonWithoutShot,
    #[error(
        "{SHOT_FIRST_PERSON_ENV} cannot be combined with a parked camera (OPENFO4_FREEZE_CAMERA)"
    )]
    FirstPersonWithParkedCamera,
    #[error("{SHOT_ENV} and {CAPTURE_DIR_ENV} cannot be set together")]
    PipBoyCaptureAlsoSet,
    #[error(
        "{SHOT_LOADING_SCREEN_ENV} is empty; expected the editor id or form key of a loading screen"
    )]
    EmptyLoadingScreen,
    #[error("{SHOT_LOADING_SCREEN_ENV} needs {SHOT_ENV}, which names the .png to write")]
    LoadingScreenWithoutShot,
    #[error("{SHOT_INPUT_ENV} is empty; expected the path of an input timeline")]
    EmptyInput,
    #[error("{SHOT_INPUT_ENV} needs {SHOT_ENV}, which names the folder the replay writes into")]
    InputWithoutShot,
    #[error(
        "{SHOT_INPUT_ENV} replays the first-person view; {SHOT_FIRST_PERSON_ENV}=0 contradicts it"
    )]
    InputWithoutFirstPerson,
    #[error("{SHOT_INPUT_ENV} cannot be combined with {SHOT_LOADING_SCREEN_ENV}")]
    InputWithLoadingScreen,
    #[error(
        "{FIXED_DT_ENV}={0:?} is not a number of seconds from {MIN_FIXED_DT} to {MAX_FIXED_DT}"
    )]
    InvalidFixedDt(String),
    #[error("{FIXED_DT_ENV} needs {SHOT_INPUT_ENV}, which names the input timeline to replay")]
    FixedDtWithoutInput,
    #[error("{GRAPH_SEED_ENV}={0:?} is not a whole number from 0 to 18446744073709551615")]
    InvalidGraphSeed(String),
    #[error("{GRAPH_SEED_ENV} needs {SHOT_INPUT_ENV}, which names the input timeline to replay")]
    GraphSeedWithoutInput,
    #[error(transparent)]
    Replay(#[from] ReplaySetupError),
    #[error("{SHOT_HUD_ENV}={0:?} is not 1/true/0/false")]
    InvalidHud(String),
    #[error("{SHOT_HUD_ENV} needs {SHOT_ENV}, which names the .png to write")]
    HudWithoutShot,
    #[error(
        "{SHOT_HUD_ENV}=1 and {SHOT_LOADING_SCREEN_ENV} cannot be set together: a loading screen has no HUD"
    )]
    HudWithLoadingScreen,
}

/// A replay of an input timeline in place of the single frame.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayRequest {
    pub input: PathBuf,
    /// Seconds every frame steps; `None` steps by the measured frame time.
    pub fixed_dt: Option<f64>,
    /// The seed of the player's graph choices; `None` keeps the fixed default.
    pub graph_seed: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShotConfig {
    pub path: PathBuf,
    pub window_size: PhysicalSize<u32>,
    /// Consecutive frames the world must be ready before it is photographed.
    pub settle_frames: u32,
    /// The loading screen to photograph in place of the world.
    pub loading_screen: Option<String>,
    /// The player walks at the spawn and the first-person body is drawn, instead of a parked
    /// free camera.
    pub first_person: bool,
    /// With a replay, `path` is the folder it writes into.
    pub replay: Option<ReplayRequest>,
    /// The HUD is drawn into the frame, and the shot waits until it is visible.
    pub hud: bool,
}

/// The environment variables the shot mode reads, as given.
#[derive(Debug, Default)]
struct ShotEnv {
    path: Option<String>,
    size: Option<String>,
    settle_frames: Option<String>,
    loading_screen: Option<String>,
    first_person: Option<String>,
    input: Option<String>,
    fixed_dt: Option<String>,
    graph_seed: Option<String>,
    camera_parked: bool,
    hud: Option<String>,
    pipboy_capture_set: bool,
}

/// Whether `OPENFO4_SHOT` is set, valid or not.
pub fn shot_requested() -> bool {
    std::env::var_os(SHOT_ENV).is_some()
}

/// Whether the shot parks a free camera at the spawn: it does unless it is a first-person shot or
/// a replay. A malformed `OPENFO4_SHOT_FIRST_PERSON` counts as unset here; [`ShotConfig::from_env`]
/// reports it.
pub fn shot_parks_camera() -> bool {
    parks_camera(
        shot_requested(),
        std::env::var_os(SHOT_INPUT_ENV).is_some(),
        crate::utils::optional_env_var(SHOT_FIRST_PERSON_ENV).as_deref(),
    )
}

fn parks_camera(shot: bool, replay: bool, first_person: Option<&str>) -> bool {
    shot && !replay
        && !first_person
            .and_then(crate::utils::parse_flag)
            .unwrap_or(false)
}

impl ShotConfig {
    /// `None` when `OPENFO4_SHOT` is unset.
    pub fn from_env() -> Result<Option<Self>, ShotConfigError> {
        Self::parse(ShotEnv {
            path: crate::utils::optional_env_var(SHOT_ENV),
            size: size_from_env(),
            settle_frames: crate::utils::optional_env_var(SETTLE_FRAMES_ENV),
            loading_screen: crate::utils::optional_env_var(SHOT_LOADING_SCREEN_ENV),
            first_person: crate::utils::optional_env_var(SHOT_FIRST_PERSON_ENV),
            input: crate::utils::optional_env_var(SHOT_INPUT_ENV),
            fixed_dt: crate::utils::optional_env_var(FIXED_DT_ENV),
            graph_seed: crate::utils::optional_env_var(GRAPH_SEED_ENV),
            camera_parked: crate::rendering::camera_frozen(crate::utils::env_flag),
            hud: crate::utils::optional_env_var(SHOT_HUD_ENV),
            pipboy_capture_set: std::env::var_os(CAPTURE_DIR_ENV).is_some(),
        })
    }

    /// Where the player's graph choices come from in a run under `shot`: the replay's seed, the
    /// fixed default in a replay without one, per session otherwise.
    pub fn graph_seed(shot: Option<&Self>) -> GraphSeed {
        match shot.and_then(|shot| shot.replay.as_ref()) {
            Some(replay) => replay
                .graph_seed
                .map_or(GraphSeed::Fixed, GraphSeed::Requested),
            None => GraphSeed::PerSession,
        }
    }

    fn parse(env: ShotEnv) -> Result<Option<Self>, ShotConfigError> {
        let Some(path) = env.path else {
            return if env.loading_screen.is_some() {
                Err(ShotConfigError::LoadingScreenWithoutShot)
            } else if env.first_person.is_some() {
                Err(ShotConfigError::FirstPersonWithoutShot)
            } else if env.input.is_some() {
                Err(ShotConfigError::InputWithoutShot)
            } else if env.fixed_dt.is_some() {
                Err(ShotConfigError::FixedDtWithoutInput)
            } else if env.hud.is_some() {
                Err(ShotConfigError::HudWithoutShot)
            } else if env.graph_seed.is_some() {
                Err(ShotConfigError::GraphSeedWithoutInput)
            } else {
                Ok(None)
            };
        };
        if env.pipboy_capture_set {
            return Err(ShotConfigError::PipBoyCaptureAlsoSet);
        }
        if path.trim().is_empty() {
            return Err(ShotConfigError::EmptyPath);
        }
        let path = PathBuf::from(path);
        let replay = parse_replay(env.input, env.fixed_dt, env.graph_seed)?;
        let is_png = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("png"));
        if replay.is_none() && !is_png {
            return Err(ShotConfigError::NotPng(path.display().to_string()));
        }
        if replay.is_some() && env.loading_screen.is_some() {
            return Err(ShotConfigError::InputWithLoadingScreen);
        }
        let loading_screen = env
            .loading_screen
            .map(|name| {
                let name = name.trim().to_owned();
                if name.is_empty() {
                    Err(ShotConfigError::EmptyLoadingScreen)
                } else {
                    Ok(name)
                }
            })
            .transpose()?;
        let first_person = env.first_person.map_or(Ok(replay.is_some()), |text| {
            crate::utils::parse_flag(&text).ok_or(ShotConfigError::InvalidFirstPerson(text))
        })?;
        if replay.is_some() && !first_person {
            return Err(ShotConfigError::InputWithoutFirstPerson);
        }
        if first_person && env.camera_parked {
            return Err(ShotConfigError::FirstPersonWithParkedCamera);
        }
        let hud = env
            .hud
            .map(|text| parse_flag(&text).ok_or_else(|| ShotConfigError::InvalidHud(text.clone())))
            .transpose()?
            .unwrap_or(false);
        if hud && loading_screen.is_some() {
            return Err(ShotConfigError::HudWithLoadingScreen);
        }
        Ok(Some(Self {
            path,
            window_size: capture_size(env.size.as_deref())?,
            settle_frames: env
                .settle_frames
                .map_or(Ok(DEFAULT_SETTLE_FRAMES), |text| parse_settle_frames(&text))?,
            loading_screen,
            first_person,
            replay,
            hud,
        }))
    }
}

fn parse_replay(
    input: Option<String>,
    fixed_dt: Option<String>,
    graph_seed: Option<String>,
) -> Result<Option<ReplayRequest>, ShotConfigError> {
    let Some(input) = input else {
        return if fixed_dt.is_some() {
            Err(ShotConfigError::FixedDtWithoutInput)
        } else if graph_seed.is_some() {
            Err(ShotConfigError::GraphSeedWithoutInput)
        } else {
            Ok(None)
        };
    };
    if input.trim().is_empty() {
        return Err(ShotConfigError::EmptyInput);
    }
    let fixed_dt = fixed_dt
        .map(|text| {
            text.trim()
                .parse::<f64>()
                .ok()
                .filter(|seconds| (MIN_FIXED_DT..=MAX_FIXED_DT).contains(seconds))
                .ok_or(ShotConfigError::InvalidFixedDt(text))
        })
        .transpose()?;
    let graph_seed = graph_seed
        .map(|text| {
            text.trim()
                .parse()
                .map_err(|_| ShotConfigError::InvalidGraphSeed(text))
        })
        .transpose()?;
    Ok(Some(ReplayRequest {
        input: PathBuf::from(input),
        fixed_dt,
        graph_seed,
    }))
}

fn parse_settle_frames(text: &str) -> Result<u32, ShotConfigError> {
    text.trim()
        .parse()
        .ok()
        .filter(|frames| *frames >= 1)
        .ok_or_else(|| ShotConfigError::InvalidSettleFrames(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(path: &str) -> ShotEnv {
        ShotEnv {
            path: Some(path.to_owned()),
            ..ShotEnv::default()
        }
    }

    #[test]
    fn an_unset_path_disables_the_shot() {
        let env = ShotEnv {
            size: Some("800x600".to_owned()),
            pipboy_capture_set: true,
            ..ShotEnv::default()
        };
        assert_eq!(ShotConfig::parse(env), Ok(None));
    }

    #[test]
    fn defaults_are_full_hd_and_sixty_settle_frames() {
        let config = ShotConfig::parse(shot("out/view.png")).unwrap().unwrap();
        assert_eq!(config.path, PathBuf::from("out/view.png"));
        assert_eq!(config.window_size, PhysicalSize::new(1920, 1080));
        assert_eq!(config.settle_frames, 60);
    }

    #[test]
    fn size_and_settle_frames_are_taken_as_given() {
        let env = ShotEnv {
            size: Some("1280x720".to_owned()),
            settle_frames: Some(" 5 ".to_owned()),
            ..shot("view.PNG")
        };
        let config = ShotConfig::parse(env).unwrap().unwrap();
        assert_eq!(config.window_size, PhysicalSize::new(1280, 720));
        assert_eq!(config.settle_frames, 5);
    }

    #[test]
    fn the_path_must_name_a_png() {
        assert_eq!(
            ShotConfig::parse(shot(" ")),
            Err(ShotConfigError::EmptyPath)
        );
        for path in ["view.jpg", "view", "png"] {
            assert_eq!(
                ShotConfig::parse(shot(path)),
                Err(ShotConfigError::NotPng(path.to_owned())),
                "{path:?}"
            );
        }
    }

    #[test]
    fn invalid_settle_frames_are_rejected() {
        for text in ["0", "-1", "1.5", "many", ""] {
            let env = ShotEnv {
                settle_frames: Some(text.to_owned()),
                ..shot("view.png")
            };
            assert_eq!(
                ShotConfig::parse(env),
                Err(ShotConfigError::InvalidSettleFrames(text.to_owned())),
                "{text:?}"
            );
        }
    }

    #[test]
    fn a_malformed_size_is_rejected() {
        let env = ShotEnv {
            size: Some("big".to_owned()),
            ..shot("view.png")
        };
        assert_eq!(
            ShotConfig::parse(env),
            Err(ShotConfigError::InvalidSize(InvalidCaptureSize(
                "big".to_owned()
            )))
        );
    }

    #[test]
    fn a_named_loading_screen_is_taken_trimmed_and_none_stays_none() {
        let env = ShotEnv {
            loading_screen: Some(" LSDog ".to_owned()),
            ..shot("view.png")
        };
        let config = ShotConfig::parse(env).unwrap().unwrap();
        assert_eq!(config.loading_screen.as_deref(), Some("LSDog"));
        let plain = ShotConfig::parse(shot("view.png")).unwrap().unwrap();
        assert_eq!(plain.loading_screen, None);
    }

    #[test]
    fn a_blank_loading_screen_name_is_rejected() {
        let env = ShotEnv {
            loading_screen: Some("  ".to_owned()),
            ..shot("view.png")
        };
        assert_eq!(
            ShotConfig::parse(env),
            Err(ShotConfigError::EmptyLoadingScreen)
        );
    }

    #[test]
    fn a_loading_screen_without_the_path_to_write_is_rejected() {
        let env = ShotEnv {
            loading_screen: Some("LSDog".to_owned()),
            ..ShotEnv::default()
        };
        assert_eq!(
            ShotConfig::parse(env),
            Err(ShotConfigError::LoadingScreenWithoutShot)
        );
    }

    #[test]
    fn the_hud_is_off_unless_switched_on() {
        let plain = ShotConfig::parse(shot("view.png")).unwrap().unwrap();
        assert!(!plain.hud);
        for (text, expected) in [
            ("1", true),
            (" TRUE ", true),
            ("0", false),
            ("false", false),
        ] {
            let env = ShotEnv {
                hud: Some(text.to_owned()),
                ..shot("view.png")
            };
            let config = ShotConfig::parse(env).unwrap().unwrap();
            assert_eq!(config.hud, expected, "{text:?}");
        }
    }

    #[test]
    fn an_invalid_hud_switch_is_rejected() {
        for text in ["yes", "2", ""] {
            let env = ShotEnv {
                hud: Some(text.to_owned()),
                ..shot("view.png")
            };
            assert_eq!(
                ShotConfig::parse(env),
                Err(ShotConfigError::InvalidHud(text.to_owned())),
                "{text:?}"
            );
        }
    }

    #[test]
    fn the_hud_without_the_path_to_write_is_rejected() {
        let env = ShotEnv {
            hud: Some("1".to_owned()),
            ..ShotEnv::default()
        };
        assert_eq!(ShotConfig::parse(env), Err(ShotConfigError::HudWithoutShot));
    }

    #[test]
    fn the_hud_cannot_be_kept_in_a_loading_screen_shot() {
        let env = |hud: &str| ShotEnv {
            hud: Some(hud.to_owned()),
            loading_screen: Some("LSDog".to_owned()),
            ..shot("view.png")
        };
        assert_eq!(
            ShotConfig::parse(env("1")),
            Err(ShotConfigError::HudWithLoadingScreen)
        );
        let config = ShotConfig::parse(env("0")).unwrap().unwrap();
        assert!(!config.hud);
    }

    #[test]
    fn the_pipboy_capture_cannot_run_alongside() {
        let env = ShotEnv {
            pipboy_capture_set: true,
            ..shot("view.png")
        };
        assert_eq!(
            ShotConfig::parse(env),
            Err(ShotConfigError::PipBoyCaptureAlsoSet)
        );
    }

    #[test]
    fn the_first_person_shot_is_off_unless_asked_for() {
        let plain = ShotConfig::parse(shot("view.png")).unwrap().unwrap();
        assert!(!plain.first_person);
        for (text, wanted) in [
            ("1", true),
            (" TRUE ", true),
            ("0", false),
            ("false", false),
        ] {
            let env = ShotEnv {
                first_person: Some(text.to_owned()),
                ..shot("view.png")
            };
            let config = ShotConfig::parse(env).unwrap().unwrap();
            assert_eq!(config.first_person, wanted, "{text:?}");
        }
    }

    #[test]
    fn a_malformed_first_person_flag_is_rejected() {
        let env = ShotEnv {
            first_person: Some("yes".to_owned()),
            ..shot("view.png")
        };
        assert_eq!(
            ShotConfig::parse(env),
            Err(ShotConfigError::InvalidFirstPerson("yes".to_owned()))
        );
    }

    #[test]
    fn a_first_person_flag_without_the_path_to_write_is_rejected() {
        let env = ShotEnv {
            first_person: Some("0".to_owned()),
            ..ShotEnv::default()
        };
        assert_eq!(
            ShotConfig::parse(env),
            Err(ShotConfigError::FirstPersonWithoutShot)
        );
    }

    fn replay(input: &str) -> ShotEnv {
        ShotEnv {
            input: Some(input.to_owned()),
            ..shot("out/run")
        }
    }

    #[test]
    fn the_hud_can_be_kept_in_a_replay() {
        let env = ShotEnv {
            hud: Some("1".to_owned()),
            ..replay("walk.timeline")
        };
        let config = ShotConfig::parse(env).unwrap().unwrap();
        assert!(config.hud);
        assert_eq!(
            config.replay.map(|replay| replay.input),
            Some(PathBuf::from("walk.timeline"))
        );
        assert!(config.first_person);
    }

    #[test]
    fn an_input_timeline_makes_a_first_person_replay_into_a_folder() {
        let config = ShotConfig::parse(replay("walk.timeline")).unwrap().unwrap();
        assert_eq!(config.path, PathBuf::from("out/run"));
        assert!(config.first_person);
        assert_eq!(
            config.replay,
            Some(ReplayRequest {
                input: PathBuf::from("walk.timeline"),
                fixed_dt: None,
                graph_seed: None,
            })
        );
        let plain = ShotConfig::parse(shot("view.png")).unwrap().unwrap();
        assert_eq!(plain.replay, None);
    }

    #[test]
    fn a_fixed_step_is_taken_in_seconds_within_its_bounds() {
        let with_dt = |text: &str| ShotEnv {
            fixed_dt: Some(text.to_owned()),
            ..replay("walk.timeline")
        };
        let config = ShotConfig::parse(with_dt(" 0.024 ")).unwrap().unwrap();
        assert_eq!(config.replay.unwrap().fixed_dt, Some(0.024));
        assert!(ShotConfig::parse(with_dt("0.25")).is_ok());
        assert!(ShotConfig::parse(with_dt("0.0001")).is_ok());
        for text in [
            "0", "-0.1", "0.26", "fast", "nan", "inf", "0.00009", "1e-300", "",
        ] {
            assert_eq!(
                ShotConfig::parse(with_dt(text)),
                Err(ShotConfigError::InvalidFixedDt(text.to_owned())),
                "{text:?}"
            );
        }
    }

    #[test]
    fn a_refused_fixed_step_is_reported_with_its_value_and_bounds() {
        let env = ShotEnv {
            fixed_dt: Some("0.00001".to_owned()),
            ..replay("walk.timeline")
        };
        let message = ShotConfig::parse(env).unwrap_err().to_string();
        assert_eq!(
            message,
            "OPENFO4_SHOT_FIXED_DT=\"0.00001\" is not a number of seconds from 0.0001 to 0.25"
        );
    }

    #[test]
    fn a_graph_seed_is_a_whole_number_of_64_bits_and_chooses_the_replays_seed() {
        let with_seed = |text: &str| ShotEnv {
            graph_seed: Some(text.to_owned()),
            ..replay("walk.timeline")
        };
        let seed_of = |env| {
            let config = ShotConfig::parse(env).unwrap().unwrap();
            (
                config.replay.as_ref().and_then(|replay| replay.graph_seed),
                ShotConfig::graph_seed(Some(&config)),
            )
        };
        assert_eq!(
            seed_of(with_seed(" 17 ")),
            (Some(17), GraphSeed::Requested(17))
        );
        assert_eq!(seed_of(with_seed("0")), (Some(0), GraphSeed::Requested(0)));
        assert_eq!(
            seed_of(with_seed("18446744073709551615")),
            (Some(u64::MAX), GraphSeed::Requested(u64::MAX))
        );
        assert_eq!(seed_of(replay("walk.timeline")), (None, GraphSeed::Fixed));
    }

    #[test]
    fn a_graph_seed_that_is_no_number_is_rejected_not_replaced_by_the_default() {
        for text in ["", " ", "abc", "-1", "1.5", "0x10", "18446744073709551616"] {
            let env = ShotEnv {
                graph_seed: Some(text.to_owned()),
                ..replay("walk.timeline")
            };
            assert_eq!(
                ShotConfig::parse(env),
                Err(ShotConfigError::InvalidGraphSeed(text.to_owned())),
                "{text:?}"
            );
        }
    }

    #[test]
    fn the_error_for_a_bad_graph_seed_names_the_variable_and_the_value() {
        assert_eq!(
            ShotConfigError::InvalidGraphSeed("abc".to_owned()).to_string(),
            "OPENFO4_GRAPH_SEED=\"abc\" is not a whole number from 0 to 18446744073709551615"
        );
    }

    #[test]
    fn a_graph_seed_needs_a_replay() {
        let without_input = ShotEnv {
            graph_seed: Some("7".to_owned()),
            ..shot("view.png")
        };
        assert_eq!(
            ShotConfig::parse(without_input),
            Err(ShotConfigError::GraphSeedWithoutInput)
        );
        let without_shot = ShotEnv {
            graph_seed: Some("7".to_owned()),
            ..ShotEnv::default()
        };
        assert_eq!(
            ShotConfig::parse(without_shot),
            Err(ShotConfigError::GraphSeedWithoutInput)
        );
    }

    #[test]
    fn outside_a_replay_the_graph_seed_is_per_session() {
        assert_eq!(ShotConfig::graph_seed(None), GraphSeed::PerSession);
        let single_frame = ShotConfig::parse(shot("view.png")).unwrap().unwrap();
        assert_eq!(
            ShotConfig::graph_seed(Some(&single_frame)),
            GraphSeed::PerSession
        );
    }

    #[test]
    fn replay_options_need_their_counterparts() {
        let input_only = ShotEnv {
            input: Some("walk.timeline".to_owned()),
            ..ShotEnv::default()
        };
        assert_eq!(
            ShotConfig::parse(input_only),
            Err(ShotConfigError::InputWithoutShot)
        );
        let fixed_dt_only = ShotEnv {
            fixed_dt: Some("0.02".to_owned()),
            ..shot("view.png")
        };
        assert_eq!(
            ShotConfig::parse(fixed_dt_only),
            Err(ShotConfigError::FixedDtWithoutInput)
        );
        assert_eq!(
            ShotConfig::parse(replay(" ")),
            Err(ShotConfigError::EmptyInput)
        );
        let fixed_dt_without_shot = ShotEnv {
            fixed_dt: Some("0.02".to_owned()),
            ..ShotEnv::default()
        };
        assert_eq!(
            ShotConfig::parse(fixed_dt_without_shot),
            Err(ShotConfigError::FixedDtWithoutInput)
        );
    }

    #[test]
    fn a_replay_is_first_person_and_photographs_no_loading_screen() {
        let third_person = ShotEnv {
            first_person: Some("0".to_owned()),
            ..replay("walk.timeline")
        };
        assert_eq!(
            ShotConfig::parse(third_person),
            Err(ShotConfigError::InputWithoutFirstPerson)
        );
        let with_screen = ShotEnv {
            loading_screen: Some("LSDog".to_owned()),
            ..replay("walk.timeline")
        };
        assert_eq!(
            ShotConfig::parse(with_screen),
            Err(ShotConfigError::InputWithLoadingScreen)
        );
        let parked = ShotEnv {
            camera_parked: true,
            ..replay("walk.timeline")
        };
        assert_eq!(
            ShotConfig::parse(parked),
            Err(ShotConfigError::FirstPersonWithParkedCamera)
        );
    }

    #[test]
    fn a_first_person_shot_cannot_have_a_parked_camera_but_a_plain_shot_can() {
        let parked = |first_person: &str| ShotEnv {
            first_person: Some(first_person.to_owned()),
            camera_parked: true,
            ..shot("view.png")
        };
        assert_eq!(
            ShotConfig::parse(parked("1")),
            Err(ShotConfigError::FirstPersonWithParkedCamera)
        );
        assert!(ShotConfig::parse(parked("0")).unwrap().is_some());
    }

    #[test]
    fn only_a_plain_shot_parks_the_camera() {
        assert!(parks_camera(true, false, None));
        assert!(parks_camera(true, false, Some("0")));
        assert!(
            parks_camera(true, false, Some("yes")),
            "a malformed flag is reported by the config, not here"
        );
        assert!(!parks_camera(true, false, Some("1")), "first person walks");
        assert!(!parks_camera(true, true, None), "a replay walks");
        assert!(!parks_camera(false, false, None), "no shot, no parking");
    }
}
