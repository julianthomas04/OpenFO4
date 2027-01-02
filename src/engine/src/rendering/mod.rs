mod activation;
pub mod adapter;
pub mod addon_nodes;
mod aim_log;
pub mod anim_debug_panel;
pub mod animated_objects;
mod animation_audio;
#[cfg(test)]
mod attack_p5_quest_texts;
mod audio_diagnostics;
mod auto_activate;
mod auto_anim;
mod auto_character;
pub mod boot;
mod boot_layout_keys;
pub mod broken_asset;
pub mod camera;
#[cfg(test)]
mod container_aim_real_install_tests;
mod container_lock;
pub mod container_menu;
pub mod cube_array;
pub mod cull_stats;
pub mod debug_skip;
pub mod debug_ui;
pub mod debug_view;
pub mod device;
pub mod device_loss;
mod door_prompt;
mod drop_flow;
mod drop_log;
pub mod effects;
pub mod egui_pass;
pub mod fatal_runtime_error;
pub mod first_person;
mod flow_input;
pub mod foot_surface;
pub mod fps;
pub mod frame_capture;
mod frame_diagnostics;
pub mod free_list;
pub mod frustum;
mod furniture_seat;
pub mod game_frame;
pub mod game_settings;
mod game_text;
pub mod gpu_cull;
pub mod gpu_driven;
pub mod gpu_profiler;
pub mod gpu_slab;
#[cfg(test)]
pub(crate) mod gpu_test;
mod grab_input;
pub mod grass;
pub mod grass_streaming;
pub mod hiz;
mod hook_world;
pub mod hud;
pub mod instance;
mod item_drop;
mod item_feedback;
mod item_pickup;
mod item_prompt;
mod key_routes;
pub mod light_anim;
pub mod lighting;
mod line_buffer;
mod load_transition;
pub mod loading_screen;
pub mod local_lights;
mod material_rebuild;
pub mod mega_buffer;
pub mod menu;
mod menu_frame;
mod menu_session;
pub mod mouse_capture;
pub mod navmesh_overlay;
mod new_game;
pub mod particles;
pub mod perf_log;
mod pick_settings;
pub mod pipboy;
mod pipboy_camera_trace;
pub mod pipboy_capture;
mod pipboy_frame;
mod pipboy_key;
pub mod placed_light;
pub mod post;
mod quest_debug;
mod quest_feedback;
mod quest_panel;
mod quest_sounds;
mod quick_loot_input;
pub mod ragdoll_debug_panel;
pub mod ragdoll_objects;
mod ragdoll_sim_link;
pub mod rain;
mod rain_stage;
pub mod readback_ring;
#[cfg(test)]
mod real_install_gear_door;
pub mod refraction;
mod refusal_texts;
pub mod render_pipelines;
#[cfg(test)]
mod reveal_tests;
mod reveal_texture_check;
mod rollover_prompt;
pub(crate) mod row_pose;
pub(crate) mod safe_rect;
pub mod scaleform;
pub mod scene_copy;
pub mod scene_overrides;
pub mod screen_fade;
mod screen_fade_frame;
mod script_controls;
mod script_link;
#[cfg(test)]
pub(crate) use script_link::test_access as script_link_access;
pub mod shaders;
pub mod shadows;
pub mod shot;
pub mod skeleton_overlay;
pub mod skinning;
mod sound_data;
pub(crate) mod srgb;
mod start_progress;
mod startup_reads;
mod stream_settle;
pub(crate) mod svg_raster;
pub mod texture;
pub mod texture_streaming;
pub(crate) mod trigger_volumes;
pub mod ui_colour;
pub mod ui_fonts;
pub mod version_overlay;
pub mod vertex;
mod viewmodel_view;
mod voice_lines;
mod walk_in;
mod walk_in_hook;
mod walk_in_trace;
pub mod water;
pub mod weather;
mod weather_sync;
pub mod wheel;
pub mod window_surface;
pub mod world_streamer;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use glam::{Mat4, UVec2, UVec4, Vec3};
use tracing::instrument;
use winit::{keyboard::KeyCode, window::Window};

use crate::anim::character_assets::FIRST_PERSON_ASSETS_DIR;
use crate::anim::clip_library::ClipLibrary;
use crate::anim::first_person_eye::read_first_person_camera;
use crate::anim::object_graph::ObjectGraphs;
use crate::assets::AssetServer;
use crate::assets::layout;
use crate::assets::pipboy_art::ArtLibrary;
use crate::assets::sky_game_settings::load_sky_game_config;
use crate::audio::weather::load_or_report;
use crate::audio::world_music_loader::{load_world_music, seed_from_clock};
use crate::audio::{
    AudioError, AudioFrame, AudioSystem, Footsteps, PLACE_POLLS_PER_SECOND, PlacePoll,
};
use crate::bethesda_space::UNITS_FROM_ENGINE;
use crate::conditions::GameTime;
use crate::diag::events::{ActivateOutcome, KeyPress, Synthetic};
use crate::diag::frame::FrameTrace;
use crate::game_flow::{GameFlow, Phase, SpawnLocation, SpawnPlace, StartMode};
use crate::rendering::first_person::player::FirstPersonPlayer;
use crate::rendering::water::ssr::constants::Surroundings;
use crate::rendering::{
    anim_debug_panel::{AnimDebugPanel, characters_section},
    camera::{Camera, CameraController},
    cull_stats::CullStatsReadback,
    debug_skip::{DebugPass, DebugSkip},
    debug_ui::{DebugUi, ToastType},
    device_loss::DeviceLossMonitor,
    fatal_runtime_error::FatalRuntimeError,
    fps::FpsUtils,
    gpu_cull::{CullUniforms, ObjectCullPipeline, TerrainCullPipeline},
    gpu_driven::{
        IndirectDrawBuffers, InstanceBuffer, MAX_TEXTURES, MaterialRegistry, SlotChanges,
        SplatmapArray, TerrainIndirectBuffer, TerrainInstanceBuffer, TextureArray,
    },
    gpu_profiler::{GpuPass, GpuProfiler, SpanPart, panel::gpu_profiler_section},
    gpu_slab::GpuSlab,
    grass::{GrassPanelState, GrassStage, GrassView, commonwealth_clear_wind, grass_panel},
    hiz::HizPipeline,
    lighting::{
        FrameBinding, LightingState, debug_panel::lighting_panel,
        exterior_weather::ExteriorWeatherSlots, interior_catalog::InteriorLightingCatalog,
        state::FrameInputs, time_panel::time_panel,
    },
    line_buffer::LineBuffer,
    local_lights::{
        ClusterBuffers, LocalLightFrame, LocalLightRenderer, LocalLightSettings,
        debug_panel::local_lights_panel,
    },
    mega_buffer::MegaBuffer,
    mouse_capture::MouseCapture,
    navmesh_overlay::{NavmeshOverlay, navmesh_section},
    perf_log::{PerfFrame, PerfLog},
    pipboy::{PipBoy, PipBoyEnv, input::OpenKey},
    pipboy_capture::{CaptureConfig, PipBoyCapture},
    placed_light::GpuPlacedLight,
    post::{
        PostChain,
        depth_of_field::{BokehGate, DofCamera, select_frame},
        hdr_target::{HDR_FORMAT, clear_color},
        night_sky::{MoonSizes, NightSky, SkySizes},
        tonemap,
    },
    ragdoll_debug_panel::ragdoll_settings_section,
    rain::RainGpu,
    rain_stage::{RainFrame, RainStage},
    readback_ring::{ReadbackError, escalate_device_loss},
    render_pipelines::{
        debug_lines::{DebugLinePipeline, LineVertex},
        object::ObjectPipelines,
        terrain::TerrainPipeline,
        world_pass_layout::{FEEDBACK_GROUP, WorldPassLayout},
    },
    scene_copy::SceneCopy,
    scene_overrides::{SceneOverrides, SpawnLook},
    shadows::{
        ShadowRenderer, ShadowScene, ShadowState,
        lamps::{
            LampShadowCache, LampShadowState, atlas_texture::LampAtlasTexture,
            debug_panel::lamp_shadows_panel, selection::SelectionView, source::LampCandidate,
        },
        shadow_cull::caster_potentials,
        shadow_maps::ShadowMaps,
    },
    skeleton_overlay::{OverlayView, SkeletonOverlay},
    skinning::{
        CharacterSystem, CullViews, character::RenderLayer, gpu_mesh::GpuSkinnedMesh,
        materials::CharacterGpuContext, pipelines::SkinnedPipelines, scene::Visibility,
    },
    texture::Texture,
    texture_streaming::{
        ResidencyPolicy, TextureFeedback, TextureResidency, demand::ScreenView,
        pinned::FramePinnedTextures, readiness::TextureReadiness,
    },
    water::{CameraWater, WaterSetting, WaterStage, water_panel},
    weather::{
        StartupWeather, WeatherSync,
        panel::{WeatherPanelState, weather_panel},
        sounds::sound_table,
        startup::{WEATHER_SEED_VAR, cycle_seed},
    },
    window_surface::WindowSurface,
    world_streamer::{LoadMode, StreamTargets, UploadBudget, WorldStreamer},
};
use crate::sim::collision_box::CollisionBox;
use crate::sim::commands::{ClockEdit, WeatherEdit};
use crate::sim::menu::Menu;
use crate::sim::pipboy::PipBoyAction;
use crate::sim::quick_loot::{AimedContainer, QuickLootTakeError};
use crate::sim::{
    ClockFrame, DynamicPose, EntityId, EyeHeights, FrameTimes, InventoryEvent, MaterialBuoyancy,
    PickClass, PlayerInput, PlayerMovement, QuestNotice, RayHit, SimCommand, SimWorld,
    refr_entity_id, water_physics,
};
use crate::spawn_cell::SpawnCellTarget;
use crate::startup::{StartupError, StartupTimer};
use crate::utils;
use crate::video::{MenuVideo, VideoCommand, VideoError};
use crate::water_world::{Scope as WaterScope, SharedWaterWorld, WaterWorld, physics_query};
use activation::{Activation, FurnitureUse, TeleportRefusal, teleport_gate};
use addon_nodes::AddonFx;
use animated_objects::AnimatedObjects;
use animation_audio::play_player_sounds;
use auto_activate::AutoActivate;
use auto_anim::AutoAnim;
use auto_character::AutoCharacters;
use boot::{BootParts, GpuContext, StartupInputs, StateInputs};
use container_lock::{LockPrompts, shown_lock};
use cube_array::CubeArray;
use door_prompt::{DoorPrompts, ShownEntrance, aim_hud};
use drop_flow::{DropRefusal, handle_all, refuse_drop, return_abandoned, settle_drop};
use drop_log::drop_request_line;
use effects::stage::{EffectFrameInputs, EffectStage};
use grab_input::{
    AimTarget, CarryContext, GrabAction, GrabInput, ReadyKeyEnd, RefActivation, carry_key_counts,
    spin_gate_open,
};
use hook_world::HookWorld;
use item_drop::{Dropper, dropped_spec, placement};
use item_feedback::{inventory_log_line, item_sound_of, load_item_sounds};
use item_pickup::plan_pickup;
use item_prompt::{AimPromptCache, ItemPrompts, PlayerOwners, catalog_item_prompt, is_stealing};
use light_anim::LightAnimator;
use lighting::frame_uniform::FrameUniform;
use load_transition::{
    Destination, DragTracker, LoadHistory, LoadScreenHost, LoadScreenPreview, LoadScreens,
    ScreenRequest, loading_screen_section, spawn_report_title,
};
use loading_screen::{GradeSource, LoadingScene};
use material_rebuild::MaterialDirt;
use menu::{MenuRenderer, OverlayForeground, PanelContent};
use menu_session::{MenuChange, MenuSession};
use particles::CameraBasis;
use pick_settings::PickSettings;
use pipboy_key::{PipboyKey, PipboyKeyHost, PipboyKeyInput, TabEvent};
use quest_feedback::QuestFeedback;
use quest_panel::{QuestPanelState, quest_panel};
use ragdoll_objects::RagdollObjects;
use refraction::{RefractionFrameInputs, RefractionStage};
use refusal_texts::{RefusalMessages, apply_each};
use reveal_texture_check::{Draw, RevealTextureCheck};
use rollover_prompt::RolloverPrompt;
use shaders::startup::EffectValidation;
use sound_data::{load_animation_sounds, load_sound_file_loops};
use startup_reads::StartupDbReads;
use ui_colour::UiColourSet;
use ui_fonts::UiFonts;
use walk_in::{EntranceDistances, PlayState, PlayerLocation, WalkInTriggers};
use walk_in_hook::{HookAction, HookFrame, WalkInDevHook};
use walk_in_trace::{WalkInTrace, trace_line};

// 00003C:Fallout4.esm // Commonwealth
const WORLDSPACE: &str = crate::game_flow::spawn_locations::COMMONWEALTH;

/// One entry in the debug worldspace dropdown: the `form_key` the streamer
/// switches to, the "<pretty name> (<`form_key`>)" menu text, and the player
/// start cell (resolved once at boot so a switch needs no per-switch DB query).
struct WorldspaceOption {
    form_key: String,
    label: String,
    start_cell: (i32, i32),
}

impl WorldspaceOption {
    /// Build a dropdown entry from a WRLD row, resolving its player start cell
    /// up front (so a switch needs no DB query). `None` for rows without a
    /// `form_key` (nothing to switch to). The label prefers the readable FULL
    /// name, falling back to the editor id, then a placeholder.
    fn from_worldspace(
        w: crate::assets::db::worldspaces::Worldspace,
        db: &crate::assets::db::DbClient,
    ) -> Option<Self> {
        let form_key = w.form_key?;
        let pretty = w
            .name
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(w.editor_id.as_deref())
            .unwrap_or("(unnamed)");
        let start_cell = WorldStreamer::resolve_start_cell(db, &form_key);
        Some(Self {
            label: format!("{pretty} ({form_key})"),
            form_key,
            start_cell,
        })
    }
}

/// One entry in the debug interior dropdown: the cell `form_key` the streamer
/// loads, the "<editor id> (<`form_key`>)" (or bare `form_key`) menu text, the
/// synthetic grid the interior is keyed at, and the player start position — the
/// grid and start are derived from the cell's placed-object anchor, computed
/// once at boot so a load runs no DB query. `north_rotation_degrees` is the Z
/// rotation of the cell's `NorthMarker` (0 without one), which turns the compass.
struct InteriorOption {
    form_key: String,
    label: String,
    grid: (i32, i32),
    start_pos: Vec3,
    north_rotation_degrees: f32,
}

/// Frames the `OPENFO4_AUTO_ACTIVATE` dev hook waits between hops (~3s at 60fps)
/// as a floor; the real gate is `player_eye().is_some()` (the prior teleport's
/// player has respawned). Dev-only; never affects normal play.
const AUTO_ACTIVATE_COOLDOWN_FRAMES: u32 = 180;

/// A resolved load-door teleport: everything needed to enter the destination,
/// precomputed at boot from `placed_teleports`. `start_pos`/`grid`/`yaw` are in
/// engine space. For an interior destination `worldspace` is unused; for an
/// exterior destination `cell_form_key` is unused.
#[derive(Clone)]
struct ResolvedTarget {
    is_interior: bool,
    worldspace: String,
    cell_form_key: String,
    start_pos: Vec3,
    grid: (i32, i32),
    /// `None` keeps the current look direction: spawns without a stored heading,
    /// and the initial spawn when `OPENFO4_SPAWN_LOOK` is set.
    yaw: Option<f32>,
    /// The door skips the loading screen (XTEL flag); the spawn cell and the debug pickers do not.
    no_load_screen: bool,
}

impl ResolvedTarget {
    /// The initial spawn into an interior cell. An explicit `spawn_look` wins
    /// over the door heading of the arrival.
    fn interior_spawn(target: SpawnCellTarget, spawn_look: Option<(f32, f32)>) -> Self {
        let (start_pos, grid) = Self::start_at(target.position);
        Self {
            is_interior: true,
            worldspace: String::new(),
            cell_form_key: target.cell_form_key,
            start_pos,
            grid,
            yaw: if spawn_look.is_some() {
                None
            } else {
                target
                    .heading
                    .map(|heading| crate::bethesda_space::yaw_from_rotation_z(heading as f32))
            },
            no_load_screen: false,
        }
    }

    /// The spawn picker's choice: a position in a worldspace or in one interior cell.
    fn picked_spawn(location: &SpawnLocation) -> Self {
        match &location.place {
            SpawnPlace::Interior { cell_form_key } => Self::interior_spawn(
                SpawnCellTarget {
                    cell_form_key: cell_form_key.clone(),
                    position: location.position,
                    heading: location.heading,
                },
                None,
            ),
            SpawnPlace::Exterior { worldspace } => {
                let (start_pos, grid) = Self::start_at(location.position);
                Self {
                    is_interior: false,
                    worldspace: worldspace.clone(),
                    cell_form_key: String::new(),
                    start_pos,
                    grid,
                    yaw: location
                        .heading
                        .map(|heading| crate::bethesda_space::yaw_from_rotation_z(heading as f32)),
                    no_load_screen: false,
                }
            }
        }
    }

    /// Where the teleport arrives, for choosing its loading screen. An exterior arrival names no
    /// cell: its destination ref may sit in the worldspace's persistent `TopCell`, so the cell's own
    /// location (XLCN) is not used and the worldspace's location stands in for it.
    fn destination(&self) -> Destination {
        let (place, cell) = if self.is_interior {
            (
                crate::loading_screen::Place::Interior,
                self.cell_form_key.as_str(),
            )
        } else {
            (
                crate::loading_screen::Place::Exterior {
                    worldspace: self.worldspace.clone(),
                },
                "",
            )
        };
        Destination {
            place,
            cell: cell.to_string(),
            grid: self.grid,
            no_load_screen: self.no_load_screen,
        }
    }

    /// The engine-space start position and its cell grid for a spawn at `position`, given in
    /// Bethesda units.
    fn start_at(position: [f64; 3]) -> (Vec3, (i32, i32)) {
        let [x, y, z] = position.map(|c| c as f32);
        let start_pos = WorldStreamer::beth_to_engine(x, y, z);
        (start_pos, WorldStreamer::camera_to_grid(start_pos))
    }
}

/// The MATT buoyancy table of the water simulation, from the `material_types`
/// rows. `None` (logged) leaves every body at the default buoyancy.
fn material_buoyancy_table(db_path: &str) -> Option<MaterialBuoyancy> {
    let rows = match crate::assets::db::DbClient::new(db_path)
        .and_then(|db| db.get_material_buoyancies())
    {
        Ok(Some(rows)) => rows,
        Ok(None) => return None,
        Err(e) => {
            tracing::warn!(
                "material buoyancy table not loaded ({e}); dynamic bodies use the default buoyancy"
            );
            return None;
        }
    };
    let table = MaterialBuoyancy::new(rows.iter().map(|row| (row.material_hash, row.buoyancy)));
    tracing::info!("material buoyancy: {} materials", table.len());
    Some(table)
}

/// Which list the developer menu's cell picker draws from. A UI-only selector — the
/// space actually loaded is owned by the streamer ([`WorldStreamer::in_interior`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum DebugWorldMode {
    Worldspace,
    Interior,
}

/// Which controller drives the camera: the walking player (default) or the
/// free-fly debug camera. Toggled with V or the debug-UI checkbox.
#[derive(Clone, Copy, PartialEq, Eq)]
enum InputMode {
    Walk,
    Fly,
}

/// Sprint widens the FOV. The magnitude and ramp rate are feel-tuned against footage, not
/// measured, in Beth FOV degrees; the sprint widening of vanilla's world is not captured.
const SPRINT_FOV_ADJUST: f32 = 10.0;
const FOV_ADJUST_PER_SEC: f32 = 45.0;

/// The sprint widening the view ramps towards. Gated on the sprint toggle actually moving (W
/// held), the proxy for FO4's sprint camera state, as the sim acts on the keys: the Pip-Boy
/// session stills the player and with it the widening.
fn sprint_fov_target(input_mode: InputMode, sim: &SimWorld) -> f32 {
    if input_mode == InputMode::Walk && sim.player_sprints_forward() {
        SPRINT_FOV_ADJUST
    } else {
        0.0
    }
}

/// Where the streamer has the player, as walk-in entrances are filed.
fn player_location(streamer: &WorldStreamer) -> PlayerLocation<'_> {
    match streamer.current_interior() {
        Some(cell) => PlayerLocation::Interior(cell),
        None => PlayerLocation::Exterior(&streamer.worldspace),
    }
}

/// Bethesda INI FOV (horizontal at a 16:9 base, Hor+ scaling) -> the vertical
/// FOV the projection wants. fDefault1stPersonFOV=80 comes out at 50.5° vertical.
fn beth_fov_to_vertical(fov_deg: f32) -> f32 {
    2.0 * ((fov_deg.to_radians() / 2.0).tan() * (9.0 / 16.0))
        .atan()
        .to_degrees()
}

/// The camera the world starts with, and its base field of view in Bethesda degrees (the value
/// the sprint widening and texture streaming start from). Needs no GPU, so a test can pin which
/// setting the world is drawn with.
fn initial_world_camera(
    settings: &game_settings::GameSettings,
    override_beth: Option<f32>,
    aspect: f32,
) -> (Camera, f32) {
    let world_fov_beth = settings.world_fov_beth(override_beth);
    let camera = Camera {
        eye: (0.0, 100.0, 0.0).into(),
        target: (0.0, 100.0, -1.0).into(),
        up: Vec3::Y,
        aspect,
        fovy: beth_fov_to_vertical(world_fov_beth),
        znear: 0.5,
        zfar: 100_000.0,
    };
    (camera, world_fov_beth)
}

/// Pressed-state of the walk-mode movement keys plus the FO4-style toggle
/// states, snapshotted into a [`PlayerInput`] each frame.
///
/// Vanilla control semantics: sprint and crouch are toggles, not holds.
/// Shift arms sprint only while W alone of WASD is down; sprint drops on the
/// next Shift press, on W release, when any strafe/backpedal key is pressed,
/// or when sneak is entered (AP exhaustion will join once AP exists). Ctrl
/// toggles crouch; starting a sprint stands the player up, jumping does not.
#[derive(Default)]
struct WalkKeys {
    forward: bool,
    backward: bool,
    left: bool,
    right: bool,
    jump: bool,
    /// Raw Shift/Ctrl pressed-state, kept only for key-down edge detection.
    sprint_held: bool,
    crouch_held: bool,
    /// The toggle states the sim actually consumes.
    sprint_active: bool,
    crouch_active: bool,
}

impl WalkKeys {
    /// Drops the keys the player was holding; the sprint and crouch toggles keep their state.
    fn release_held(&mut self) {
        *self = Self {
            sprint_active: self.sprint_active,
            crouch_active: self.crouch_active,
            ..Self::default()
        };
    }

    /// Forgets that Shift and Ctrl are down. They only tell a key-down from a repeat, and the
    /// release of a key the Pip-Boy takes never arrives here, so a stale flag would swallow the
    /// next press. The movement keys stay as they are: the sim holds the player still meanwhile.
    fn release_modifier_edges(&mut self) {
        self.sprint_held = false;
        self.crouch_held = false;
    }

    /// Follows the physical state of a movement key. Sprint lives and dies with W, and a strafe
    /// or a step back ends it.
    fn follow_direction_key(&mut self, code: KeyCode, pressed: bool) {
        match code {
            KeyCode::KeyW => {
                self.forward = pressed;
                if !pressed {
                    self.sprint_active = false;
                }
            }
            KeyCode::KeyS => {
                self.backward = pressed;
                if pressed {
                    self.sprint_active = false;
                }
            }
            KeyCode::KeyA => {
                self.left = pressed;
                if pressed {
                    self.sprint_active = false;
                }
            }
            KeyCode::KeyD => {
                self.right = pressed;
                if pressed {
                    self.sprint_active = false;
                }
            }
            KeyCode::Space => self.jump = pressed,
            _ => {}
        }
    }
}

/// Which GPU buffers were reallocated this frame; every bind group that
/// references one must be rebuilt before the next draw.
struct BufferReallocations {
    object_instances: bool,
    terrain_instances: bool,
    object_indirect: bool,
    terrain_indirect: bool,
    shadow_draws: bool,
    placed_lights: bool,
}

/// The keys the free-fly camera moves with; released when the Pip-Boy opens so none stays held.
const FLY_CAMERA_KEYS: [KeyCode; 7] = [
    KeyCode::KeyW,
    KeyCode::KeyS,
    KeyCode::KeyA,
    KeyCode::KeyD,
    KeyCode::Space,
    KeyCode::ShiftLeft,
    KeyCode::ControlLeft,
];

const SHADOW_ALPHA_MASK_ENV: &str = "OPENFO4_SHADOW_ALPHA_MASK";
/// Dev override: park the camera at its spawn position. The walking player and
/// its gravity are bypassed, so a spawn below the sea, or in the air, stays put.
/// The mouse capture starts released (see [`MouseCapture`]), so mouse motion
/// does not turn the view until Esc locks it.
const FREEZE_CAMERA_ENV: &str = "OPENFO4_FREEZE_CAMERA";
const NAVMESH_OVERLAY_ENV: &str = "OPENFO4_NAVMESH_OVERLAY";
/// Light green, the colour the collision wireframe has always had.
const COLLISION_WIREFRAME_COLOR: [u8; 4] = [115, 255, 140, 255];

/// Whether the camera is parked, from the flag lookup `read_flag(name, default)`
/// (`utils::env_flag` in production).
pub(crate) fn camera_frozen(read_flag: impl Fn(&str, bool) -> bool) -> bool {
    read_flag(FREEZE_CAMERA_ENV, false)
}

/// `OPENFO4_SHADOW_ALPHA_MASK=0` makes the shadow passes bind the full
/// material bind group again (no stand-in textures, no extra rebuilds).
fn shadow_alpha_mask_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| crate::utils::env_flag(SHADOW_ALPHA_MASK_ENV, true))
}

pub struct State {
    surface: Arc<WindowSurface>,
    device: wgpu::Device,
    device_loss: DeviceLossMonitor,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    is_surface_configured: bool,
    pub window: Arc<Window>,

    // Pipelines
    world_pass_layout: WorldPassLayout,
    object_pipelines: ObjectPipelines,
    terrain_pipeline: TerrainPipeline,
    debug_line_pipeline: DebugLinePipeline,
    skeleton_overlay: SkeletonOverlay,

    // Camera
    camera: Camera,
    pub camera_controller: CameraController,
    cached_vp: Mat4,

    // Lighting
    lighting: LightingState,
    interior_lighting: Option<InteriorLightingCatalog>,
    weather: WeatherSync,
    weather_panel: WeatherPanelState,
    rain: RainStage,
    frame_binding: FrameBinding,
    shadow_renderer: ShadowRenderer,
    lamp_shadow_cache: LampShadowCache,
    /// Reused every frame for the streamer's resident shadow lamps.
    lamp_candidates: Vec<LampCandidate>,
    /// Reused per-frame buffer for the sim's dynamic-body pose readback.
    dynamic_poses: Vec<DynamicPose>,
    /// (placed-light slab slot, lamp-shadow table slot) for the light cull.
    lamp_cull_slots: Vec<UVec2>,
    lamp_atlas_preview: egui::TextureId,
    local_lights: LocalLightRenderer,
    /// Origin of the frame uniform's time.
    /// Seconds the world has run: the frame uniform's time, frozen while the Pip-Boy is open.
    world_seconds: f32,

    // Post
    post: PostChain,
    /// `None` while the exterior has no clocked sky.
    night_sky: Option<NightSky>,
    scene_copy: SceneCopy,
    water_stage: WaterStage,
    effect_stage: EffectStage,
    refraction_stage: RefractionStage,
    /// The latest frame uniform, which the effect stage prepares its draws from at render time.
    latest_frame: Option<FrameUniform>,
    /// Particle systems of addon attachments and placed models.
    addon_fx: AddonFx,
    light_anim: LightAnimator,
    grass: GrassStage,
    /// The depth of field gate in normal gameplay, with the INI's bokeh setting.
    bokeh_gate: BokehGate,

    // Depth
    depth_texture: Texture,
    /// Depth of the viewmodel pass, cleared every frame so first-person meshes never clip
    /// into the world depth in `depth_texture`.
    viewmodel_depth: Texture,
    hiz_pipeline: HizPipeline,
    /// False until the pyramid holds a rendered frame (startup, resize); the
    /// cull shader skips the occlusion test while false.
    hiz_valid: bool,
    debug_skip: DebugSkip,

    // GPU-driven: geometry
    object_mega: MegaBuffer,
    terrain_mega: MegaBuffer,

    // GPU-driven: instances
    object_instances: InstanceBuffer,
    /// Placed LIGH references of the resident full-detail cells, read by the
    /// light cull.
    placed_lights: GpuSlab<GpuPlacedLight>,
    terrain_instances: TerrainInstanceBuffer,

    // GPU-driven: materials & textures
    texture_array: TextureArray,
    cube_array: CubeArray,
    texture_residency: TextureResidency,
    texture_feedback: TextureFeedback,
    /// Anisotropy clamp of the material sampler.
    max_anisotropy: u32,
    splatmaps: SplatmapArray,
    material_registry: MaterialRegistry,

    // Skinned characters
    characters: CharacterSystem,
    first_person: FirstPersonPlayer,
    skinned_pipelines: SkinnedPipelines,
    anim_panel: AnimDebugPanel,

    // GPU-driven: indirect draws
    object_indirect: IndirectDrawBuffers,
    terrain_indirect: TerrainIndirectBuffer,

    // GPU-driven: culling
    object_cull: ObjectCullPipeline,
    terrain_cull: TerrainCullPipeline,
    object_cull_bg: wgpu::BindGroup,
    terrain_cull_bg: wgpu::BindGroup,

    // GPU-driven: bind groups for rendering
    material_bind_group: wgpu::BindGroup,
    /// `None` when `SHADOW_ALPHA_MASK_ENV` disables masking: the shadow
    /// passes then bind `material_bind_group`.
    shadow_material_bind_group: Option<wgpu::BindGroup>,
    instance_bind_group: wgpu::BindGroup,
    material_sampler: wgpu::Sampler,
    terrain_sampler: wgpu::Sampler,
    shadow_sampler: wgpu::Sampler,
    /// Texture slots changed but the material bind group hasn't been rebuilt
    /// yet (rebuilds are debounced; see `update()`).
    material_bg_dirty: bool,
    material_bg_last_rebuild: Instant,
    /// Slot-table changes accumulated since the last rebuild.
    pending_slot_changes: SlotChanges,
    /// Slots that became alpha-tested casters' diffuse since the last rebuild.
    pending_alpha_slots: Vec<u32>,
    /// `TextureArray::bind_group_len` at the last rebuild. Growth past it forces
    /// an immediate rebuild: the live bind group is shorter than the new slot
    /// indices, and indexing an unbound entry of a partially-bound binding
    /// array is undefined behavior — never debounce that case.
    material_bg_built_len: u32,

    // Streaming
    streamer: WorldStreamer,
    worldspaces: Vec<WorldspaceOption>,
    interiors: Vec<InteriorOption>,
    /// A worldspace picked in the debug UI this frame, applied at the top of
    /// the next `update` (the egui closure only records intent; the streamer
    /// teardown + camera teleport need direct field access, not the closure's
    /// capture).
    pending_worldspace: Option<String>,
    /// An interior cell picked in the debug UI this frame, applied next
    /// `update` like `pending_worldspace`.
    pending_interior: Option<String>,
    /// Which picker the developer menu shows (UI-only; the loaded space is the
    /// streamer's `in_interior`).
    world_mode: DebugWorldMode,
    /// Case-insensitive substring filter for the interior dropdown (~1195
    /// entries make a flat combo unusable).
    interior_filter: String,
    /// Load-door teleports keyed by the source door's REFR `form_key`, resolved at
    /// boot. Looked up O(1) by the activation raycast (E) and the debug
    /// `is_interactible` readout — no DB query at runtime.
    teleports: std::collections::HashMap<String, ResolvedTarget>,
    /// The text shown while aiming at a door, resolved at boot.
    door_prompts: DoorPrompts,
    /// The verbs shown while aiming at a placed item, resolved at boot.
    item_prompts: ItemPrompts,
    /// The owners that make taking an item no theft, resolved at boot.
    player_owners: PlayerOwners,
    /// The line shown while E is held on an item too heavy to carry, resolved at boot.
    too_heavy_text: Arc<str>,
    /// Turns the Pip-Boy's refusals into HUD message lines.
    refusal_messages: RefusalMessages,
    /// Turns the quest notices into HUD message lines.
    quest_feedback: QuestFeedback,
    quest_panel: QuestPanelState,
    /// Whether the new game began or is due: the player passed the menu, or the start skipped it.
    new_game_begun: bool,
    /// The new game is due but its quests did not start yet: they wait for the scripts of the
    /// quests and aliases (see `new_game::begin_when_ready`).
    new_game_pending: bool,
    /// The `OPENFO4_QUESTS` script while commands of it are due.
    quest_debug: Option<crate::sim::DebugQuestRunner>,
    start_arming: crate::game_flow::StartArming,
    /// The same catalog the sim holds, so the item prompt never goes through the Pip-Boy.
    pipboy_catalog: Arc<crate::sim::pipboy::PipBoyCatalog>,
    /// The texts shown while aiming at a locked container, resolved at boot.
    lock_prompts: LockPrompts,
    /// The prompt of the item or locked container aimed at, built once per aimed entity.
    prompt_cache: AimPromptCache,
    aim_trace: aim_log::AimTrace,
    /// The per-frame channels of `OPENFO4_DIAG`.
    frame_trace: FrameTrace,
    /// The entrances of the walk-in (automatic) load doors; their sources are keys of
    /// `teleports`.
    walk_in: WalkInTriggers,
    /// A load door activated this frame (E), applied next `update` like
    /// `pending_interior`.
    pending_teleport: Option<ResolvedTarget>,
    /// Dev override (`OPENFO4_AUTO_ACTIVATE="ref1,ref2,..."`): teleport through the
    /// listed load doors in sequence, one hop per readiness window. Lets the
    /// activation dispatch (both interior and worldspace branches, and the round
    /// trip) be exercised in headless/automated runs where OS input can't be
    /// injected into the window.
    /// Dev override (`OPENFO4_AUTO_ACTIVATE`): references activated without keyboard input.
    auto_activate: AutoActivate,
    /// Dev override (`OPENFO4_AUTO_WALK_IN="ref1,ref2,..."`): walk the player into the listed
    /// walk-in doors so the real detector fires.
    walk_in_hook: WalkInDevHook,
    /// The walk-in door the detector fired for in the last sampled frame.
    walk_in_fired: Option<String>,
    /// `OPENFO4_WALK_IN_TRACE=1`: diagnostic trace of the distance to the nearest entrance.
    walk_in_trace: Option<WalkInTrace>,
    /// Resident animated placed objects (doors, containers, ...) and their playback.
    animated_objects: AnimatedObjects,
    /// Skinned replacements of ragdolls that moved (`OPENFO4_RAGDOLL_POKE` pokes one for checks).
    ragdoll_objects: RagdollObjects,
    /// Dev override (`OPENFO4_AUTO_ANIM="ref1,ref2,..."`): toggle those objects' animations.
    auto_anim: AutoAnim,
    /// The Papyrus virtual machine and the scripted references it runs.
    scripts: script_link::ScriptLink,
    /// Where the lengths of script sounds come from when there is no audio device.
    sound_timing: Option<script_link::SoundTiming>,
    voice_data: Option<crate::assets::db::voice_files::VoiceLineData>,
    line_failure_log: voice_lines::LineFailureLog,
    /// Where the references scripts start sounds at were placed, wherever their cells are.
    placed_positions: script_link::PlacedPositions,
    /// The furniture records seating reads its markers from; `None` when they could not be read.
    furniture_catalog: Option<crate::assets::furniture_catalog::FurnitureCatalog>,
    /// Dev override (`OPENFO4_AUTO_CHARACTER`): spawn skinned characters playing given clips.
    auto_characters: AutoCharacters,
    reveal_texture_check: RevealTextureCheck,

    // Simulation (sim/render split: commands in, poses out)
    sim: SimWorld,
    input_mode: InputMode,
    freeze_camera: bool,
    release_cursor: bool,
    walk_keys: WalkKeys,
    /// The player controls scripts have switched off (the union over their input layers).
    disabled_controls: crate::papyrus::ControlSet,
    /// The screen fade `Game.FadeOutGame` drives.
    screen_fade: screen_fade::ScreenFade,
    grab_input: GrabInput,
    /// Tab as the Pip-Boy key: the menu opens or closes at its release.
    pipboy_key: PipboyKey,
    /// Reach and grab hold of the E key, from one source.
    pick: PickSettings,
    /// Base world FOV in Bethesda convention (horizontal at a 16:9 base) of the walk and fly
    /// cameras: the INI cascade's `fDefault1stPersonFOV`, or the `OPENFO4_FOV` override. Vanilla
    /// draws the world with that key in first person and ignores `fDefaultWorldFOV` there; what
    /// its free camera uses is not captured.
    world_fov_beth: f32,
    /// The view as the Pip-Boy left it this frame, the viewmodel's field of view with it.
    wrist_camera: pipboy_camera_trace::WristCamera,
    /// Additive FOV adjust in Beth degrees, ramped toward its target each
    /// frame, like the vanilla camera's FOV adjust. Sprint widens through this
    /// channel.
    fov_adjust: f32,

    // Collision wireframe overlay (debug; off by default). The line buffer
    // is rebuilt from the sim when the collider set changes (debounced —
    // streaming bursts bump the generation every frame) or the camera strays
    // from the last build point. The wgpu buffer is persistent and grows
    // geometrically; rebuilds rewrite it in place. The radius is fixed far
    // beyond the collision ring (`collision_radius` cells around the player),
    // so the overlay always covers the entire live collider set.
    collision_wireframe: bool,
    /// Navmesh wireframe (debug; `OPENFO4_NAVMESH_OVERLAY=1` turns it on at start). Rebuilt
    /// whenever the resident nav world changes.
    navmesh_overlay: NavmeshOverlay,
    collision_wire_radius: f32,
    collision_lines: LineBuffer,
    collision_wire_gen: u64,
    collision_wire_center: Vec3,
    collision_wire_built_radius: f32,
    collision_wire_last_rebuild: Instant,
    collision_wire_truncated: bool,

    // Native HUD overlay (crosshair + HP/AP meters). Color-only screen-space
    // pass, composited after HiZ generation and before the egui debug pass.
    hud: hud::HudRenderer,
    version_overlay: version_overlay::VersionOverlay,

    // Pip-Boy screen: replaces the HUD while the model says it is open.
    pipboy: PipBoy,
    container_menu: container_menu::ContainerMenuOverlay,
    /// Capture hooks not yet applied (they wait for the player to spawn).
    pipboy_env: PipBoyEnv,
    /// The screenshot session when `OPENFO4_PIPBOY_CAPTURE` is set.
    capture: Option<PipBoyCapture>,
    /// The single-screenshot session when `OPENFO4_SHOT` is set.
    shot: Option<shot::ShotSession>,
    menu_session: MenuSession,
    // Game flow: boot, main menu, spawn picker, loading overlay, reveal.
    flow: GameFlow,
    // Silent (`None`) when the audio device cannot be opened.
    audio: Option<AudioSystem>,
    foot_surface: foot_surface::FootSurface<crate::assets::db::DbClient>,
    /// Paces how often the player's place is looked up for the world music.
    music_poll: PlacePoll,
    menu_video: MenuVideo,
    menu: MenuRenderer,
    /// Pointer position in framebuffer pixels, for menu hit-testing.
    pointer_px: (f32, f32),
    /// The grid cell the load in progress spawns the player in; only the stall report reads it.
    load_spawn_cell: (i32, i32),
    /// The large loading screen's model and tip, its drag input and the loads so far.
    load_screens: LoadScreens,
    quit_requested: bool,

    // Debug UI
    pub debug_ui: DebugUi,
    mouse_capture: MouseCapture,
    fps_utils: FpsUtils,
    perf_log: Option<PerfLog>,
    fps_limit: u32,
    target_delta: f32,
    /// Debug toggle: render editor-marker instances (trigger volumes, path
    /// and effect markers). Off by default — the game never shows them.
    show_markers: bool,
    /// Debug toggle: render effect geometry hidden until effect animation and
    /// soft fading exist (inline non-BGEM effect shapes that the effect stage
    /// does not own, non-effect parts of Effects\ models). Off by default;
    /// shapes the effect stage draws and BGEM effects such as glass always render.
    show_fx: bool,
    /// Debug toggle: route decal-flagged geometry into the depth-biased decal
    /// buckets (the z-fighting fix). On by default; turning it off renders decals
    /// as ordinary coplanar geometry, for A/B comparison of the fix.
    decal_bias_enabled: bool,
    toast_queue: Vec<(String, ToastType)>,
    process_memory: utils::ProcessMemory,
    vram_text: String,
    memory_section_open: bool,
    aimed_interactible: bool,
    /// The placed container the crosshair rested on when the sim was last told.
    aimed_container: Option<EntityId>,
    /// Wheel travel not yet a whole step of the quick-loot selection.
    quick_loot_wheel: quick_loot_input::ListWheel,
    /// The keys that open the transfer screen from the quick-loot list.
    transfer_keys: Vec<KeyCode>,
    /// Sound records to play once, queued by input and played by the next update.
    queued_sounds: Vec<String>,
    vram_last_refresh: Instant,

    // Stats
    cull_stats: CullStatsReadback,
    gpu_profiler: GpuProfiler,
}

impl State {
    pub fn queue_toast(&mut self, message: String, toast_type: ToastType) {
        self.toast_queue.push((message, toast_type));
    }

    /// The compass rotation of the interior a teleport arrives in; 0 for an exterior arrival and
    /// for an interior without a `NorthMarker`.
    fn interior_north_rotation_degrees(&self, target: &ResolvedTarget) -> f32 {
        if !target.is_interior {
            return 0.0;
        }
        self.interiors
            .iter()
            .find(|interior| interior.form_key == target.cell_form_key)
            .map_or(0.0, |interior| interior.north_rotation_degrees)
    }

    /// Build the debug interior dropdown: every interior cell, each with a start
    /// position derived from its placed-object anchor (Bethesda -> engine
    /// space) and the grid it loads at. DB open/query failures are logged and
    /// degrade to an empty (or anchor-less) list — the engine still runs.
    fn build_interiors(db_path: &str) -> Vec<InteriorOption> {
        let db = match crate::assets::db::DbClient::new(db_path) {
            Ok(db) => db,
            Err(e) => {
                tracing::warn!("interior dropdown DB open failed: {e}");
                return Vec::new();
            }
        };
        let cells = match db.get_interior_cells() {
            Ok(cells) => cells,
            Err(e) => {
                tracing::warn!("interior dropdown query failed: {e}");
                return Vec::new();
            }
        };
        // A failed read leaves every interior with north at 0, reported once.
        let norths = db.get_interior_north_rotations().unwrap_or_else(|e| {
            tracing::warn!("interior north markers not read ({e:#}); the compass keeps north at 0");
            std::collections::HashMap::new()
        });
        // Per-cell anchors (Bethesda units) -> engine-space start positions.
        // A query failure just drops every anchor; interiors then fall back
        // to the origin start below.
        let starts: std::collections::HashMap<String, Vec3> = match db.get_interior_anchors() {
            Ok(rows) => rows
                .into_iter()
                .filter_map(|(fk, bx, by, bz)| {
                    // Same Bethesda->engine transform as OPENFO4_SPAWN and the
                    // per-object placement: (x, z, -y) * SCALE. Drop a non-finite
                    // anchor (NaN/inf from corrupt position data) so it can't
                    // poison the player teleport — it falls back to the origin.
                    let world = WorldStreamer::beth_to_engine(bx as f32, by as f32, bz as f32);
                    world.is_finite().then_some((fk, world))
                })
                .collect(),
            Err(e) => {
                tracing::warn!("interior anchor query failed: {e}");
                std::collections::HashMap::new()
            }
        };

        cells
            .into_iter()
            .filter_map(|c| {
                let form_key = c.form_key?;
                let label = match c.editor_id.as_deref().filter(|s| !s.is_empty()) {
                    Some(eid) => format!("{eid} ({form_key})"),
                    None => form_key.clone(),
                };
                // Object-less interiors have no anchor (nothing to stand on);
                // fall back to the origin — the player falls / can free-fly.
                let start_pos = starts.get(&form_key).copied().unwrap_or(Vec3::ZERO);
                let grid = WorldStreamer::camera_to_grid(start_pos);
                let north_rotation_degrees = norths
                    .get(&form_key)
                    .map_or(0.0, |radians| radians.to_degrees() as f32);
                Some(InteriorOption {
                    form_key,
                    label,
                    grid,
                    start_pos,
                    north_rotation_degrees,
                })
            })
            .collect()
    }

    /// Build the load-door activation map: every teleport door resolved to its
    /// destination (interior cell or exterior worldspace) with the arrival
    /// position, grid and facing precomputed in engine space. The rows are read
    /// once at startup (no rows when that failed, reported there): doors are then
    /// simply non-interactible and the engine still runs.
    fn build_teleports(
        db: &crate::assets::db::DbClient,
        records: &[crate::assets::db::teleports::TeleportRecord],
    ) -> std::collections::HashMap<String, ResolvedTarget> {
        let mut map = std::collections::HashMap::with_capacity(records.len());
        let mut invalid_pos = 0usize;
        for r in records {
            // Drop a non-finite destination (corrupt position) so it can never
            // poison the player teleport.
            let start_pos =
                WorldStreamer::beth_to_engine(r.dest_x as f32, r.dest_y as f32, r.dest_z as f32);
            if !start_pos.is_finite() {
                invalid_pos += 1;
                continue;
            }
            // Stream the ring at the cell containing the arrival position, for
            // both interior (synthetic key, like build_interiors) and exterior.
            // Deriving from the position — not the destination cell's DB grid —
            // is load-bearing: a teleport's destination ref is often a *persistent*
            // ref living in the worldspace TopCell, whose grid the installer spoofs
            // to (0,0); trusting that would stream the wrong ring and drop the
            // player through unloaded terrain far from the origin.
            let grid = WorldStreamer::camera_to_grid(start_pos);
            let no_load_screen = r.no_load_screen();
            map.insert(
                r.source_ref.clone(),
                ResolvedTarget {
                    is_interior: r.is_interior,
                    worldspace: r.worldspace.clone().unwrap_or_default(),
                    cell_form_key: r.dest_cell.clone(),
                    start_pos,
                    grid,
                    yaw: Some(crate::bethesda_space::yaw_from_rotation_z(
                        r.dest_rot_z as f32,
                    )),
                    no_load_screen,
                },
            );
        }

        if let Ok(total) = db.count_placed_teleports() {
            tracing::info!(
                "teleport map: {} doors resolved ({} unresolved destination, {} invalid position)",
                map.len(),
                total.saturating_sub(map.len()).saturating_sub(invalid_pos),
                invalid_pos
            );
        } else {
            tracing::info!("teleport map: {} doors resolved", map.len());
        }
        map
    }

    /// The entrances of the enabled automatic load doors. A door with an unusable row is
    /// reported and left out; when the doors cannot be read at all there are none, reported.
    fn build_walk_in(
        db: &crate::assets::db::DbClient,
        distances: EntranceDistances,
    ) -> WalkInTriggers {
        let doors = match db.get_walk_in_doors() {
            Ok(doors) => doors,
            Err(e) => {
                tracing::error!("walk-in doors unavailable: {e}");
                return WalkInTriggers::default();
            }
        };
        for rejected in &doors.rejected {
            tracing::error!("walk-in door left out: {rejected}");
        }
        let (triggers, report) = WalkInTriggers::build(&doors.doors, distances);
        for source_ref in &report.non_finite {
            tracing::error!(
                "walk-in door {source_ref} has a non-finite placement; it is no entrance"
            );
        }
        for source_ref in &report.zero_scale {
            tracing::warn!("walk-in door {source_ref} has scale 0; walking in never starts it");
        }
        tracing::info!(
            "walk-in doors: {} entrances",
            doors.doors.len() - report.non_finite.len()
        );
        triggers
    }

    /// Moves the player to `pos` outside any load. The walk-in detector starts over: arriving
    /// somewhere is not walking into a door.
    fn teleport_player(&mut self, pos: Vec3) {
        self.walk_in.rearm();
        self.sim.apply(SimCommand::TeleportPlayer { pos });
    }

    fn walk_in_play_state(&self, menu_open: bool) -> PlayState {
        PlayState {
            walking: self.input_mode == InputMode::Walk,
            phase: self.flow.phase(),
            menu_open,
            teleport_pending: self.pending_teleport.is_some(),
        }
    }

    fn walk_in_live(&self, menu_open: bool) -> bool {
        self.walk_in_play_state(menu_open).walk_in_live()
    }

    /// Sprint FOV widening: ramps the additive adjust toward its target.
    fn advance_fov_adjust(&mut self, dt: f32) {
        let target = sprint_fov_target(self.input_mode, &self.sim);
        let max_step = FOV_ADJUST_PER_SEC * dt;
        self.fov_adjust = if (target - self.fov_adjust).abs() <= max_step {
            target
        } else {
            self.fov_adjust + max_step * (target - self.fov_adjust).signum()
        };
    }

    /// Queues the teleport of the walk-in door the player entered, if any.
    fn sample_walk_in(&mut self, menu_open: bool, dt: f32) {
        self.walk_in_fired = None;
        let play = self.walk_in_play_state(menu_open);
        let feet = self.sim.player_body().map(|body| body.feet);
        let location = player_location(&self.streamer);
        let fired = self.walk_in.step(play, location, feet).map(str::to_owned);
        self.trace_walk_in(dt, fired.as_deref(), play.walk_in_live());
        let Some(source_ref) = fired else {
            return;
        };
        tracing::info!("WALK_IN ref={source_ref}");
        match self.queue_teleport(&source_ref) {
            Ok(()) => {}
            Err(refusal @ TeleportRefusal::UnknownSource(_)) => {
                tracing::warn!("walk-in of {source_ref} has no usable destination: {refusal}");
            }
            Err(refusal) => tracing::debug!("walk-in of {source_ref} refused: {refusal}"),
        }
        self.walk_in_fired = Some(source_ref);
    }

    /// The `OPENFO4_WALK_IN_TRACE` lines: how far the player stands from the entrance that
    /// decides the HUD, else the nearest one.
    fn trace_walk_in(&mut self, dt: f32, fired: Option<&str>, live: bool) {
        let Some(trace) = self.walk_in_trace.as_mut() else {
            return;
        };
        let Some(body) = self.sim.player_body() else {
            return;
        };
        let location = player_location(&self.streamer);
        let Some(probe) = self.walk_in.probe(location, body.feet) else {
            return;
        };
        if trace.should_log(dt, &probe, fired.is_some()) {
            tracing::info!("{}", trace_line(&probe, fired.is_some(), live));
        }
    }

    fn describe_location(&self) -> String {
        match self.streamer.current_interior() {
            Some(cell) => format!("interior {cell}"),
            None => format!("exterior {}", self.streamer.worldspace),
        }
    }

    /// Carries out the `OPENFO4_AUTO_WALK_IN` dev hook: the moves go through the sim like the
    /// player's own, so the real detector decides; everything the hook observes is logged.
    fn tick_walk_in_hook(&mut self) {
        if !self.walk_in_hook.is_active() {
            return;
        }
        let fired = self.walk_in_fired.take();
        let frame = HookFrame {
            world: HookWorld::of(&self.sim, &self.flow),
            teleport_pending: self.pending_teleport.is_some(),
            fired: fired.as_deref(),
        };
        match self.walk_in_hook.tick(frame) {
            HookAction::None | HookAction::Fired { .. } => {}
            HookAction::PlaceAtApproach { source_ref } => {
                let Some(line) = self.walk_line_for_hook(&source_ref) else {
                    return;
                };
                self.teleport_player(line.approach);
            }
            HookAction::CrossThrough { source_ref } => {
                let Some(line) = self.walk_line_for_hook(&source_ref) else {
                    return;
                };
                self.sim
                    .apply(SimCommand::TeleportPlayer { pos: line.through });
            }
            HookAction::DidNotFire { source_ref } => tracing::warn!(
                "WALK_IN did not fire ref={source_ref} after entering its start zone (player in {})",
                self.describe_location()
            ),
            HookAction::Arrived { source_ref } => tracing::info!(
                "WALK_IN arrived ref={source_ref} location={}",
                self.describe_location()
            ),
            HookAction::DidNotArrive { source_ref } => {
                tracing::warn!("WALK_IN did not arrive after firing ref={source_ref}");
            }
            HookAction::FiredAfterArrival {
                arrived_ref,
                fired_ref,
            } => tracing::error!(
                "WALK_IN fired ref={fired_ref} right after arriving from ref={arrived_ref}"
            ),
            HookAction::Finished => tracing::info!("WALK_IN hook finished"),
        }
    }

    /// The hook's walk line for a door, or a warning and a skip when there is none.
    fn walk_line_for_hook(&mut self, source_ref: &str) -> Option<walk_in::WalkLine> {
        let line = self.walk_in.walk_line(source_ref);
        if line.is_none() {
            tracing::warn!("WALK_IN ref={source_ref} is no walk-in entrance; skipped");
            self.walk_in_hook.skip_current();
        }
        line
    }

    /// What the player is currently aiming at within activation reach, as the E key sees it: a
    /// load door or an animated object, a placed item, a loose body, or nothing to act on. Shared
    /// by the E key and (via a precomputed bool) the crosshair and the debug `is_interactible`
    /// readout, so all agree exactly.
    fn aim_target(&self) -> AimTarget {
        self.aim_target_of(self.aimed_ref().as_deref())
    }

    /// `aim_target` for a ref that was already cast for, so one frame casts once.
    fn aim_target_of(&self, aimed_ref: Option<&str>) -> AimTarget {
        let Some(ref_id) = aimed_ref else {
            return AimTarget::Nothing;
        };
        AimTarget::resolve(
            self.pick_class_of(ref_id),
            refr_entity_id(ref_id),
            |entity| self.streamer.world_container(entity).is_some(),
            |entity| self.sim.is_grabbable(entity),
            |entity| self.sim.can_carry(entity),
        )
        .while_carrying(self.sim.carried().is_some())
    }

    /// What the ref is to the pick: the one place that tells a door, an item and a solid apart,
    /// for the ball and for `aim_target_of` alike (see `grab_input::ref_pick_class`).
    fn pick_class_of(&self, ref_id: &str) -> PickClass {
        grab_input::ref_pick_class(
            RefActivation {
                inert: self.scripts.is_inert(ref_id),
                engine_default: self.activation_of(ref_id, FurnitureUse::Seats).is_some(),
                scripted_target: self.scripts.is_scripted_target(ref_id),
            },
            || self.streamer.world_item(refr_entity_id(ref_id)).is_some(),
        )
    }

    /// What activating the ref does: the one place that ranks load doors, containers, furniture
    /// whose seating is built and animated objects.
    fn activation_of(&self, ref_id: &str, furniture_use: FurnitureUse) -> Option<Activation> {
        activation::resolve(
            ref_id,
            furniture_use,
            |ref_id| self.teleports.contains_key(ref_id),
            |entity| self.streamer.world_container(entity).is_some(),
            |ref_id| {
                furniture_seat::seats_the_player(
                    self.furniture_catalog.as_ref(),
                    self.scripts.base_of(ref_id),
                )
            },
            |entity| self.animated_objects.contains(entity),
        )
    }

    /// The rollover of the placed item aimed at, none when its base has no catalog entry.
    fn item_prompt_of(&mut self, entity: EntityId) -> Option<RolloverPrompt> {
        self.prompt_cache
            .get_or_build(entity, || {
                catalog_item_prompt(
                    self.streamer.world_item(entity)?,
                    &self.pipboy_catalog,
                    &self.item_prompts,
                    &self.player_owners,
                )
            })
            .cloned()
    }

    /// What the walk-in entrance the player stands near shows. `menu_open` is the value the
    /// frame's walk-in sample used, so both judge the same liveness.
    fn entrance_near_player(&self, menu_open: bool) -> Option<ShownEntrance> {
        if !self.walk_in_live(menu_open) {
            return None;
        }
        let body = self.sim.player_body()?;
        let location = player_location(&self.streamer);
        self.door_prompts
            .entrance(&self.walk_in, location, body.feet)
    }

    /// The ref id of the object under the crosshair within activation reach.
    fn aimed_ref(&self) -> Option<String> {
        self.aimed_hit()?.ref_id
    }

    /// The rollover of the placed container aimed at when it is locked, none when it opens.
    fn locked_container_prompt_of(&mut self, entity: EntityId) -> Option<RolloverPrompt> {
        self.prompt_cache
            .get_or_build(entity, || {
                let container = self.streamer.world_container(entity)?;
                let level = shown_lock(&container.ref_key, container.lock.as_ref())?;
                let name = self.sim.container_name(&container.base).unwrap_or_default();
                Some(self.lock_prompts.prompt(name, level))
            })
            .cloned()
    }

    /// What the player aims at within activation reach: the crosshair ray, widened to a ball for
    /// placed items and activators. A ref that is both a door and an item counts as the door, as
    /// in `aim_target_of`.
    fn aimed_hit(&self) -> Option<RayHit> {
        self.sim.pick_hit(
            self.pick
                .aim_from(self.camera.eye, self.camera_controller.forward()),
            |ref_id| self.pick_class_of(ref_id),
        )
    }

    /// The one entry for every request to teleport through a load door, by the door's ref id.
    /// Only a spawned player with no teleport pending and no loading screen up may queue one; the
    /// teleport itself runs in `update`. The menu spawn path (`begin_play`) bypasses this gate: the
    /// player is not spawned there by design.
    fn queue_teleport(&mut self, source_ref: &str) -> Result<(), TeleportRefusal> {
        teleport_gate(
            self.flow.transition_active(),
            self.sim.player_eye().is_some(),
            self.pending_teleport.is_some(),
        )?;
        let target = self
            .teleports
            .get(source_ref)
            .ok_or_else(|| TeleportRefusal::UnknownSource(source_ref.to_string()))?;
        self.pending_teleport = Some(target.clone());
        Ok(())
    }

    /// Carries out the `OPENFO4_AUTO_ACTIVATE` step due this frame through the path E takes
    /// (`player_activates`). A step waits while its reference is in no drawn cell or, for a load
    /// door, while a teleport would be refused (loading, a teleport pending); one that waits too
    /// long is skipped with a warning (see `auto_activate`).
    fn drive_auto_activate(&mut self, dt: f32) {
        let world = HookWorld::of(&self.sim, &self.flow);
        let Some((index, step)) = self.auto_activate.due(dt, world) else {
            return;
        };
        let reference = step.reference.clone();
        match self.auto_step_blocker(&reference) {
            None => {
                tracing::info!("OPENFO4_AUTO_ACTIVATE[{index}]: activate {reference}");
                self.player_activates(&reference);
                self.auto_activate.consume();
            }
            Some(blocker) => match self.auto_activate.wait() {
                auto_activate::StepWait::Started => {
                    tracing::info!("OPENFO4_AUTO_ACTIVATE[{index}]: {reference} waits: {blocker}");
                }
                auto_activate::StepWait::Continues => {}
                auto_activate::StepWait::GaveUp => {
                    tracing::warn!(
                        "OPENFO4_AUTO_ACTIVATE[{index}]: {reference} skipped after {}s: {blocker}",
                        auto_activate::STEP_WAIT_LIMIT_SECONDS
                    );
                    self.auto_activate.consume();
                }
            },
        }
    }

    /// Why the auto-activate step on `reference` cannot be carried out this frame, if it can't.
    fn auto_step_blocker(&self, reference: &str) -> Option<String> {
        let drawn = self.streamer.holds_reference(refr_entity_id(reference))
            || self.scripts.is_resident(reference);
        if !drawn {
            return Some("it is in no drawn cell".to_owned());
        }
        if self.teleports.contains_key(reference) {
            return teleport_gate(
                self.flow.transition_active(),
                self.sim.player_eye().is_some(),
                self.pending_teleport.is_some(),
            )
            .err()
            .map(|refusal| refusal.to_string());
        }
        None
    }

    /// E-press: the aimed reference's scripts hear of it, and unless they blocked it the aimed
    /// load door teleports or the aimed animated object toggles.
    fn activate_aimed(&mut self) {
        let Some(ref_id) = self.aimed_ref() else {
            return;
        };
        self.player_activates(&ref_id);
    }

    fn carry_context(&self) -> CarryContext {
        CarryContext {
            walk_mode: self.input_mode == InputMode::Walk,
            gameplay_input: self.flow.gameplay_input_enabled(),
            preview_open: self.loading_screen_preview_open(),
            menu_open: self.open_menu().is_some(),
        }
    }

    fn carry_controls_live(&self) -> bool {
        self.carry_context().controls_live()
    }

    /// E went down or up in walk mode: activates the aimed door, or grabs or drops a body.
    fn handle_activate_key(&mut self, is_pressed: bool, is_repeat: bool, is_synthetic: bool) {
        let press = KeyPress {
            pressed: is_pressed,
            repeat: is_repeat,
        };
        if !script_controls::activating_allowed(self.disabled_controls) {
            self.trace_press(true, press, &ActivateOutcome::ScriptDisabled);
            return;
        }
        if !carry_key_counts(self.carry_controls_live(), is_repeat, is_synthetic) {
            self.trace_dropped_activate(press, Synthetic(is_synthetic));
            return;
        }
        let carrying = self.sim.carried().is_some();
        let aim = self.aim_target();
        self.trace_aim_press(press, carrying, aim);
        let action = self.grab_input.activate_key(is_pressed, carrying, aim);
        self.apply_grab_action(action);
    }

    /// R (Ready/Reload) went down or up in walk mode: with a body carried it charges and throws
    /// it, otherwise it draws or holsters the weapon.
    fn handle_throw_key(&mut self, is_pressed: bool, is_repeat: bool, is_synthetic: bool) {
        if !carry_key_counts(self.carry_controls_live(), is_repeat, is_synthetic) {
            return;
        }
        let carrying = self.sim.carried().is_some();
        let now = Instant::now();
        if is_pressed {
            if carrying {
                self.grab_input.throw_pressed(carrying, now);
            } else {
                self.grab_input.ready_pressed();
                self.sim.apply(SimCommand::ReadyWeapon { pressed: true });
            }
        } else {
            let action = self.grab_input.throw_released(carrying, now);
            self.apply_grab_action(action);
            let ready = self.grab_input.ready_released(carrying);
            self.end_ready_key(ready);
        }
    }

    /// Tells the sim how a press of R as the Ready/Reload key ended.
    fn end_ready_key(&mut self, end: Option<ReadyKeyEnd>) {
        match end {
            None => {}
            Some(ReadyKeyEnd::Released) => {
                self.sim.apply(SimCommand::ReadyWeapon { pressed: false });
            }
            Some(ReadyKeyEnd::Cancelled) => self.sim.apply(SimCommand::CancelReadyWeapon),
        }
    }

    /// Counts the frame starting at `frame_start` towards E's hold and fires a grab it reaches.
    fn advance_carry_input(&mut self, frame_start: Instant) {
        if self.carry_controls_live() {
            let action = self.grab_input.advance(frame_start);
            self.apply_grab_action(action);
        }
    }

    fn apply_grab_action(&mut self, action: Option<GrabAction>) {
        match action {
            None => {}
            Some(GrabAction::Activate) => self.activate_aimed(),
            Some(GrabAction::Carry(command)) => {
                self.sim.apply(command.into_sim_command());
                self.follow_carry_outcome();
                if self.sim.carried().is_some() {
                    let ready = self.grab_input.carry_started();
                    self.end_ready_key(ready);
                }
            }
            Some(GrabAction::PickUp(entity)) => self.pick_up_item(entity),
            Some(GrabAction::ReportTooHeavy) => {
                self.hud.show_message(Arc::clone(&self.too_heavy_text));
            }
            Some(GrabAction::TakeFromContainer(entity)) => self.take_from_container(entity),
        }
    }

    /// Tells the sim which placed container the crosshair rests on, when that changes, and closes
    /// the lid of the container whose list that took away. A locked container is none: it shows
    /// its locked prompt, not the list.
    fn sync_aimed_container(&mut self, aim: AimTarget) {
        let entity = match aim {
            AimTarget::Container(entity) => Some(entity),
            _ => None,
        };
        if entity == self.aimed_container {
            return;
        }
        self.aimed_container = entity;
        let aimed = entity
            .and_then(|entity| self.streamer.world_container(entity))
            .filter(|container| shown_lock(&container.ref_key, container.lock.as_ref()).is_none())
            .map(|container| AimedContainer {
                ref_key: container.ref_key.clone(),
                base: container.base.clone(),
                stealing: is_stealing(container.owner.as_deref(), &self.player_owners),
            });
        self.container_menu.follow_aim(&mut self.sim, aimed);
    }

    /// Whether the quick-loot list shows and takes the inputs that move its selection and open
    /// the transfer screen: not behind a menu and not while the HUD is hidden.
    fn quick_loot_takes_input(&self) -> bool {
        quick_loot_input::list_takes_input(self.quick_loot_surroundings().with(&self.sim))
    }

    fn quick_loot_surroundings(&self) -> quick_loot_input::Surroundings {
        quick_loot_input::Surroundings {
            walk_mode: self.input_mode == InputMode::Walk,
            gameplay_input: self.flow.gameplay_input_enabled(),
            hud_visible: self.hud_shown(&self.sim.hud_snapshot()),
        }
    }

    /// Takes the selected stack of the placed container into the inventory; the sim plays it out
    /// as a pickup (nothing changed on failure).
    fn take_from_container(&mut self, entity: EntityId) {
        let Some(container) = self.streamer.world_container(entity) else {
            tracing::warn!("take from {entity:?} refused: it is not a placed container");
            return;
        };
        if shown_lock(&container.ref_key, container.lock.as_ref()).is_some() {
            tracing::debug!(
                "take from container {} ignored: it is locked, and unlocking is not implemented",
                container.ref_key
            );
            return;
        }
        let ref_key = container.ref_key.clone();
        match self.sim.take_selected(&ref_key) {
            Ok(motion) => {
                self.container_menu
                    .schedule_quick_loot_lid(&ref_key, motion);
            }
            Err(QuickLootTakeError::Empty(_)) => {
                tracing::debug!("take from container {ref_key} ignored: it is empty");
            }
            Err(error @ QuickLootTakeError::NotLookedInto { .. }) => {
                tracing::debug!("take from container {ref_key} ignored: {error}");
            }
            Err(error @ QuickLootTakeError::Take(_)) => {
                tracing::error!("take from container {ref_key} failed, nothing changed: {error}");
            }
        }
    }

    /// Takes the placed item into the inventory: the lookup and the plan change nothing, the sim
    /// grants the units (nothing changed on failure), then the streamer takes the item out of
    /// the world. A second request for the same entity ends at the lookup.
    fn pick_up_item(&mut self, entity: EntityId) {
        let scripted = match self.scripts_before_pickup(entity) {
            script_link::PickupGate::Refused => return,
            script_link::PickupGate::Unknown => None,
            script_link::PickupGate::Allowed(key) => Some(key),
        };
        let Some(item) = self.streamer.world_item(entity) else {
            tracing::warn!("pickup of {entity:?} refused: it is not a placed item");
            return;
        };
        let plan = match plan_pickup(item, &self.pipboy_catalog) {
            Ok(plan) => plan,
            Err(error) => {
                tracing::warn!("pickup of {entity:?} refused: {error}");
                return;
            }
        };
        if let Err(error) = self.sim.pick_up_item(plan.entity, &plan.base, plan.count) {
            tracing::error!("pickup of {entity:?} failed, nothing changed: {error}");
            return;
        }
        if let Err(error) = self.streamer.remove_world_item(entity) {
            tracing::error!(
                "pickup of {entity:?} was granted but the item stays in the world: {error}"
            );
        }
        if let Some(key) = scripted {
            self.scripts_after_pickup(&key);
        }
    }

    /// Gives back the units of every drop the world never took, then handles every inventory
    /// event of the sim, whatever an earlier one did: a taken item plays its pick-up sound, a
    /// dropped stack goes into the world, plays its put-down sound and raises its story event
    /// once the world accepted it, and a stored one plays its put-down sound. An audio error is
    /// fatal, as for footsteps, and returned after the last event.
    fn drain_inventory_events(&mut self) -> Result<(), AudioError> {
        return_abandoned(self.streamer.take_abandoned_drops(), |form_key, count| {
            self.sim.restore_units(form_key, count)
        });
        handle_all(self.sim.drain_inventory_events(), |event| {
            tracing::debug!("{}", inventory_log_line(&event));
            let world_took_it = match &event {
                InventoryEvent::Added { form_key, .. }
                | InventoryEvent::TakenAll { form_key, .. } => {
                    self.streamer.prepare_item_collision_box(form_key);
                    true
                }
                InventoryEvent::Dropped { form_key, count } => {
                    let took = self.place_dropped(form_key, *count);
                    if took {
                        self.sim.confirm_item_drop(form_key, *count);
                    }
                    took
                }
                InventoryEvent::Stored { .. } => true,
            };
            if world_took_it {
                self.play_item_sound(&event)
            } else {
                Ok(())
            }
        })
    }

    /// Puts a dropped stack into the world around the player; without a player body or an item
    /// collision box, or when the world refuses, the units go back to the inventory. Returns
    /// whether the world took it.
    fn place_dropped(&mut self, form_key: &str, count: u32) -> bool {
        let (dropper, item) = match self.drop_inputs(form_key) {
            Ok(inputs) => inputs,
            Err(refusal) => {
                refuse_drop(form_key, count, &refusal, |key, units| {
                    self.sim.restore_units(key, units)
                });
                return false;
            }
        };
        let eye = self.camera.eye;
        let placed = placement(dropper, item, |origin, direction, reach| {
            self.sim.static_ray_distance(origin, direction, reach)
        });
        tracing::debug!("{}", drop_request_line(form_key, count, &placed, eye));
        let spec = dropped_spec(form_key, count, placed);
        settle_drop(
            spec,
            |spec| self.streamer.spawn_world_item(spec),
            |form_key, count| self.sim.restore_units(form_key, count),
        )
    }

    /// The player dropping `form_key` and the box around the item's collision.
    fn drop_inputs(&self, form_key: &str) -> Result<(Dropper, CollisionBox), DropRefusal> {
        let body = self.sim.player_body().ok_or(DropRefusal::NoPlayerBody)?;
        let item = self.streamer.item_collision_box(form_key)?;
        let dropper = Dropper {
            feet: body.feet,
            standing_eye: self.sim.eye_heights().standing(),
            body_radius: body.radius,
            yaw: self.camera_controller.yaw(),
        };
        Ok((dropper, item))
    }

    fn play_item_sound(&mut self, event: &InventoryEvent) -> Result<(), AudioError> {
        let Some(audio) = &mut self.audio else {
            return Ok(());
        };
        let Some(sound) = item_sound_of(event) else {
            return Ok(());
        };
        audio.play_item_sound(sound.item, sound.kind)
    }

    /// Reports how the sim answered: a release of the carried body lets go of E and R, and a
    /// refused grab is logged.
    fn follow_carry_outcome(&mut self) {
        if let Some(reason) = self.sim.take_release() {
            tracing::debug!("carried body let go: {reason:?}");
            self.grab_input.release_keys();
        }
        if let Some(refusal) = self.sim.take_grab_refusal() {
            tracing::debug!("grab refused: {refusal:?}");
        }
    }

    /// Lets go of E and R and drops the carried body, if any.
    fn release_carry_input(&mut self) {
        self.grab_input.release_keys();
        if self.sim.carried().is_some() {
            self.sim.apply(SimCommand::DropCarried);
            self.follow_carry_outcome();
        }
    }

    /// Assembles the renderer state on the startup worker from the main thread's boot parts.
    /// Boxed, so the hand-off to the main thread moves a pointer: unoptimized builds keep a copy
    /// of the state in every frame it passes through, and those copies overflow the main thread's stack.
    #[instrument(skip_all)]
    pub fn build(
        parts: BootParts,
        inputs: StateInputs,
        timer: &mut StartupTimer,
    ) -> Result<Box<State>, StartupError> {
        let BootParts {
            window,
            gpu,
            mouse_capture,
            freeze_camera,
            release_cursor,
        } = parts;
        let GpuContext {
            surface,
            device,
            queue,
            device_loss,
            mut config,
            ..
        } = gpu;
        let StateInputs {
            startup:
                StartupInputs {
                    asset_server,
                    perf_log: perf_log_enabled,
                    start_mode,
                    ..
                },
            settings,
            spawn_cell,
        } = inputs;
        let surface_format = config.format;

        let db_path = asset_server.db_path();
        let db_reads = std::thread::Builder::new()
            .name("startup-db-reads".to_owned())
            .spawn({
                let db_path = db_path.clone();
                move || StartupDbReads::load(&db_path, start_mode)
            })
            .map_err(StartupError::WorkerSpawn)?;
        timer.mark("gpu_context")?;

        let depth_texture = Texture::create_depth_texture(&device, &config, "depth_texture");
        let viewmodel_depth = Texture::create_depth_texture(&device, &config, "viewmodel_depth");

        // Camera. Base FOV comes from the game INI cascade the installer
        // copies (step 2d), validated at startup.
        let overrides = SceneOverrides::from_env()?;
        let (mut camera, world_fov_beth) = initial_world_camera(
            &settings,
            overrides.world_fov,
            Camera::aspect_of(config.width, config.height),
        );
        tracing::info!("world FOV {world_fov_beth} ({:.1}° vertical)", camera.fovy,);

        let texture_streaming = settings.texture_streaming;
        let mut lighting = LightingState::new(
            ShadowState::new(settings.shadows),
            LampShadowState::new(settings.lamp_shadows),
            LocalLightSettings::new(settings.light_fade),
        );
        let weather = StartupWeather::load_or_report(&asset_server.db_path(), WORLDSPACE);
        let forced_weather = overrides
            .weather
            .as_ref()
            .map(|selector| selector.resolve(weather.as_ref().map(|weather| &weather.library)))
            .transpose()?;
        let exterior_slots = match &weather {
            Some(weather) => Some(weather.library.initial_weather().slots.clone()),
            None => ExteriorWeatherSlots::load_or_report(&asset_server.db_path(), WORLDSPACE),
        };
        if let Some(slots) = exterior_slots {
            let game = crate::assets::db::DbClient::new(&asset_server.db_path())
                .and_then(|db| load_sky_game_config(&db))
                .map_err(StartupError::SkySettings)?;
            lighting.set_exterior_sky(slots, game);
        }
        let shadow_maps = ShadowMaps::new(&device, &lighting.shadows.config);
        let lamp_atlas_resolution = lighting.lamp_shadows.config.atlas_resolution;
        let lamp_atlas = LampAtlasTexture::new(&device, lamp_atlas_resolution);
        let cluster_buffers = ClusterBuffers::new(&device);
        let frame_binding = FrameBinding::new(
            &device,
            &lighting.frame_uniform(&FrameInputs {
                camera: &camera,
                cascades: None,
                viewport: UVec2::new(config.width, config.height),
                max_anisotropy: u32::from(texture_streaming.max_anisotropy),
                texture_feedback: UVec4::ZERO,
                elapsed_seconds: 0.0,
                camera_water: CameraWater::NONE,
            }),
            &shadow_maps,
            lamp_atlas.view(),
            &cluster_buffers,
        );
        let rain = RainStage::new(
            &device,
            &queue,
            asset_server.asset_location(),
            &frame_binding.layout,
            seed_from_clock(),
        );
        let scene_copy = SceneCopy::new(&device, config.width, config.height);
        let world_pass_layout = WorldPassLayout::new(&device, &frame_binding.layout);
        let post = PostChain::new(
            &device,
            &queue,
            asset_server.asset_location(),
            config.format,
            config.width,
            config.height,
            &frame_binding.layout,
            &world_pass_layout.pipeline_layout,
        );
        let night_sky = lighting.sky_game_config().map(|game| {
            let (initial_moon, initial_sky_model) = lighting.initial_night_sky();
            let sizes = SkySizes {
                moon: MoonSizes {
                    masser: game.masser_size(),
                    secunda: game.secunda_size(),
                },
                sun: settings.sun,
            };
            NightSky::new(
                &device,
                &queue,
                asset_server.asset_location(),
                [
                    &world_pass_layout.material_bind_group_layout,
                    &frame_binding.layout,
                    &world_pass_layout.instance_bind_group_layout,
                ],
                sizes,
                initial_moon,
                initial_sky_model,
            )
        });
        timer.mark("frame_resources")?;

        // GPU-driven: textures & materials
        let texture_array = TextureArray::new(&device, &queue);
        let mut cube_array =
            CubeArray::new(&device, &queue, Path::new(asset_server.asset_location()));
        cube_array.set_forced_cube(utils::env_opt(cube_array::FORCED_CUBE_ENV));
        let texture_policy = ResidencyPolicy::new(&texture_streaming);
        let texture_residency =
            TextureResidency::new(texture_policy, asset_server.asset_location());
        let splatmaps = SplatmapArray::new(&device, &queue);
        let material_registry = MaterialRegistry::new(&device);

        // Samplers
        let material_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: texture_streaming.max_anisotropy,
            ..Default::default()
        });

        // Splatmap sampler: a cell's splatmap spans exactly 0..1 UV, so Repeat
        // would blend opposite edges together at every cell border.
        let terrain_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        // Alpha-tested shadow casters sample their diffuse with Repeat.
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        // Pipelines
        let texture_feedback =
            TextureFeedback::new(&device, &world_pass_layout.feedback_bind_group_layout);
        let object_pipelines = ObjectPipelines::new(
            &device,
            HDR_FORMAT,
            &world_pass_layout.feedback_pipeline_layout,
            texture_feedback.enabled(),
        );

        let terrain_pipeline = TerrainPipeline::new(
            &device,
            HDR_FORMAT,
            &world_pass_layout.feedback_pipeline_layout,
            texture_feedback.enabled(),
        );

        timer.mark("texture_arrays")?;

        let characters = CharacterSystem::new(&device, asset_server.asset_location());
        let skinned_pipelines = SkinnedPipelines::new(
            &device,
            HDR_FORMAT,
            &world_pass_layout,
            &frame_binding.layout,
            characters.bind_layout(),
            texture_feedback.enabled(),
        );

        let overlay_format = tonemap::ui_gamma_format(config.format);
        let skeleton_overlay = SkeletonOverlay::new(
            &device,
            overlay_format,
            &frame_binding.layout,
            &depth_texture.view,
        );
        let debug_line_pipeline =
            DebugLinePipeline::new(&device, overlay_format, &world_pass_layout.pipeline_layout);

        // Mega-buffers
        let object_mega = MegaBuffer::new(&device, "object");
        let terrain_mega = MegaBuffer::new(&device, "terrain");

        // Instance buffers
        let object_instances = InstanceBuffer::new(&device, "object_instances");
        let placed_lights = GpuSlab::new(&device, "placed_lights");
        let terrain_instances = TerrainInstanceBuffer::new(&device);
        let lamp_shadow_cache = LampShadowCache::new(lamp_atlas_resolution);
        let shadow_renderer = ShadowRenderer::new(
            &device,
            shadow_maps,
            lamp_atlas,
            &lighting.shadows.config,
            &world_pass_layout,
            characters.bind_layout(),
            &object_instances.buffer,
            &terrain_instances.buffer,
        );

        // Indirect draw buffers
        let object_indirect = IndirectDrawBuffers::new(&device, "object");
        let terrain_indirect = TerrainIndirectBuffer::new(&device, 512);

        // HiZ pyramid (input to the object cull's occlusion test)
        let hiz_pipeline = HizPipeline::new(
            &device,
            &depth_texture.view,
            config.width.max(1),
            config.height.max(1),
        );

        let local_lights = LocalLightRenderer::new(
            &device,
            cluster_buffers,
            &placed_lights.buffer,
            hiz_pipeline.pyramid_view(),
            overlay_format,
            &world_pass_layout.pipeline_layout,
        );

        // Cull pipelines
        let object_cull = ObjectCullPipeline::new(&device);
        let terrain_cull = TerrainCullPipeline::new(&device);

        let object_cull_bg = object_cull.create_bind_group(
            &device,
            &object_instances.buffer,
            &object_indirect,
            hiz_pipeline.pyramid_view(),
        );
        let terrain_cull_bg =
            terrain_cull.create_bind_group(&device, &terrain_instances.buffer, &terrain_indirect);

        // Material bind group (texture array + samplers + material buffer + splatmaps)
        let (material_bind_group, shadow_material_bind_group) = Self::build_material_bind_groups(
            &device,
            &world_pass_layout.material_bind_group_layout,
            &texture_array,
            &cube_array,
            &material_sampler,
            &terrain_sampler,
            &shadow_sampler,
            &material_registry.buffer,
            &splatmaps.view,
        );

        // Instance bind group (object + terrain instances)
        let instance_bind_group = Self::build_instance_bind_group(
            &device,
            &world_pass_layout.instance_bind_group_layout,
            &object_instances.buffer,
            &terrain_instances.buffer,
        );

        timer.mark("pipelines_and_buffers")?;

        let mut debug_ui = DebugUi::new(&device, &window, surface_format);
        let lamp_atlas_preview =
            debug_ui.register_texture(&device, shadow_renderer.atlas_preview_view());
        let ui_fonts = UiFonts::load(&layout::fonts_dir(asset_server.asset_location()))?;
        let ui_layout = std::sync::Arc::new(crate::ui_layout::UiLayout::open(Path::new(
            &layout::ui_layout_dir(asset_server.asset_location()),
        ))?);
        ui_layout.validate(&boot_layout_keys::boot_key_checks())?;
        let transfer_keys = quick_loot_input::transfer_key_codes(&ui_layout)?;
        let mut hud = hud::HudRenderer::new(
            &device,
            &queue,
            surface_format,
            &ui_fonts,
            &ui_layout,
            settings.ui_colours.tint_for(UiColourSet::HudOverlay),
            settings.safe_zone,
            settings.show_compass,
            settings.compass_markers,
        )
        .map_err(StartupError::Hud)?;
        let version_overlay = version_overlay::VersionOverlay::new(
            &device,
            &queue,
            surface_format,
            &ui_fonts,
            &ui_layout,
            hud.stage(),
        )?;
        let art_library = Arc::new(
            ArtLibrary::load(Path::new(asset_server.asset_location()))
                .map_err(|error| StartupError::Pipboy(error.into()))?,
        );
        let hud_art_library = Arc::clone(&art_library);
        let menu = MenuRenderer::new(
            &device,
            &queue,
            surface_format,
            ui_layout.clone(),
            &ui_fonts,
            &art_library,
            settings.ui_colours.tint_for(UiColourSet::Hud),
            settings.safe_zone,
        )?;
        let menu_visible_rows = menu.layout().list.visible_rows;
        let container_menu = container_menu::ContainerMenuOverlay::new(
            &device,
            surface_format,
            asset_server.asset_location(),
            Arc::clone(&art_library),
            Arc::clone(&ui_layout),
            &settings.ui_colours,
            settings.safe_zone,
            container_menu::ScreenNotices {
                cant_store: game_text::required_nonblank_text(
                    &crate::assets::db::DbClient::new(&db_path)
                        .map_err(StartupError::Containers)?,
                    crate::sim::container_menu::CANT_STORE_SETTING,
                )
                .map_err(StartupError::Containers)?,
            },
        )?;
        let mut pipboy = PipBoy::new(
            &device,
            surface_format,
            asset_server.asset_location(),
            art_library,
            ui_layout,
            &settings.ui_colours,
            settings.safe_zone,
        )
        .map_err(StartupError::Pipboy)?;
        let pipboy_env = PipBoyEnv::from_env().map_err(StartupError::Pipboy)?;
        let marker_discovery = pipboy::marker_discovery_from_env().map_err(StartupError::Pipboy)?;
        let player_marker = pipboy::player_marker_from_env().map_err(StartupError::Pipboy)?;
        let capture = CaptureConfig::from_env()
            .map_err(|error| StartupError::Pipboy(error.into()))?
            .map(|capture_config| PipBoyCapture::new(&capture_config))
            .transpose()
            .map_err(|error| StartupError::Pipboy(error.into()))?;
        if capture.is_some() {
            pipboy.force_overlay();
        }
        let shot_config = shot::ShotConfig::from_env()?;
        let graph_seed = shot::ShotConfig::graph_seed(shot_config.as_ref());
        let shot = shot_config.map(shot::ShotSession::new).transpose()?;
        if capture.is_some() || shot.is_some() {
            config.usage |= wgpu::TextureUsages::COPY_SRC;
        }
        let fps_utils = FpsUtils::new(64);
        let fps_limit = 0;
        let target_delta = 1.0 / fps_limit as f32;
        let mut camera_controller = CameraController::new(500.0, 0.0025);

        timer.mark("ui")?;

        let loaded_grid = settings.loaded_grid;
        let mut streamer = WorldStreamer::new(
            &db_path,
            asset_server.asset_location(),
            WORLDSPACE,
            texture_array.resident_paths(),
            texture_policy,
            loaded_grid,
            settings.grass_placement,
        )
        .map_err(StartupError::Streamer)?;
        streamer.set_screen(ScreenView {
            vertical_fov: beth_fov_to_vertical(world_fov_beth).to_radians(),
            width: config.width,
            height: config.height,
        });

        timer.mark("streamer")?;

        let water_world = SharedWaterWorld::new(WaterWorld::new(&db_path));
        let water_stage = WaterStage::new(
            &device,
            &queue,
            scene_copy.layout(),
            asset_server.asset_location(),
            &db_path,
            loaded_grid,
            settings.water,
            water_world.clone(),
        );
        timer.mark("water")?;

        let effect_stage = EffectStage::new(
            &device,
            &queue,
            scene_copy.layout(),
            asset_server.asset_location(),
        );

        let refraction_stage = RefractionStage::new(
            &device,
            &queue,
            scene_copy.layout(),
            asset_server.asset_location(),
        );

        let grass = GrassStage::new(
            &device,
            HDR_FORMAT,
            &world_pass_layout,
            &frame_binding.layout,
            settings.grass_fade_limits,
            weather
                .as_ref()
                .map_or_else(commonwealth_clear_wind, |weather| {
                    weather.library.wind_ceiling()
                }),
        );
        timer.mark("effects_and_grass")?;

        // Dev override: OPENFO4_SPAWN_LOOK="yaw_deg,pitch_deg" (or OPENFO4_SPAWN_ANGLE as
        // player.getangle prints it) aims the camera at launch (yaw 0 = +X/east, pitch -90 =
        // straight down). The controller drives the look direction every frame in both walk
        // and fly modes, so set it there; the first-frame camera.target is updated to match so
        // frame 0 already aims.
        let spawn_look = overrides.look.map(|SpawnLook { yaw, pitch }| (yaw, pitch));
        let spawn_target =
            spawn_cell.map(|target| ResolvedTarget::interior_spawn(target, spawn_look));
        // Dev override: OPENFO4_SPAWN="x,y,z" in Bethesda world units (the
        // placed_objects coordinate space), e.g. straight from a DB query.
        // The default camera faces north (+Y Bethesda), so place the
        // override a little south of whatever should be inspected.
        // With OPENFO4_SPAWN_CELL set, spawn_cell already folded the override
        // into the target position.
        let start_pos = match spawn_target.as_ref() {
            Some(target) => target.start_pos,
            None => match crate::spawn_cell::requested_position()? {
                Some([x, y, z]) => WorldStreamer::beth_to_engine(x as f32, y as f32, z as f32),
                None => streamer.starting_position(),
            },
        };
        camera.eye = start_pos;
        camera.target = start_pos + Vec3::new(0.0, 0.0, -1.0);
        if let Some((yaw, pitch)) = spawn_look {
            camera_controller.set_look(yaw, pitch);
            camera.target = camera.eye + camera_controller.forward();
        }
        // A spawn cell is entered through the door-teleport path on the first
        // update, so the default worldspace ring would only be torn down again.
        // The menu start loads nothing until the player picks a spawn.
        if spawn_target.is_none() && start_mode == StartMode::Direct {
            streamer.initial_load(camera.eye);
        }

        timer.mark("spawn_position")?;

        let StartupDbReads {
            spawn_locations,
            worldspaces,
            interior_lighting,
            interiors,
            teleports,
            door_prompts,
            item_prompts,
            lock_prompts,
            player_owners,
            refusal_texts,
            too_heavy_text,
            quest_texts,
            walk_in,
            compass_location_range_units,
            compass_icon_fade_start_units,
            compass_marker_laws,
            player_movement,
            buoyancy_table,
            quest_catalog,
            story_manager,
            quest_attachments,
            script_fragments,
            globals,
            ref_types,
            world_facts,
        } = match db_reads.join() {
            Ok(reads) => reads?,
            Err(panic) => std::panic::resume_unwind(panic),
        };
        timer.mark("db_reads_wait")?;

        // The player spawns at the camera start and snaps to the ground as
        // soon as the cell's terrain collision streams in.
        let world_clock = crate::assets::db::DbClient::new(&db_path)
            .and_then(|db| crate::assets::world_clock_start::load_world_clock(&db))
            .map_err(StartupError::WorldClock)?;
        let mut first_person_clips =
            ClipLibrary::open(asset_server.asset_location(), FIRST_PERSON_ASSETS_DIR)
                .map_err(StartupError::FirstPersonAssets)?;
        let eye_heights = EyeHeights::try_from(read_first_person_camera(&mut first_person_clips)?)?;
        tracing::info!(
            "player eye: {:.4} u above the soles standing, {:.4} u sneaking",
            eye_heights.standing(),
            eye_heights.sneaking()
        );
        let mut sim = SimWorld::new(player_movement, eye_heights, world_clock);
        if let Some(hour) = overrides.hour {
            sim.apply(SimCommand::SetWorldClock(ClockEdit::SetHour(hour)));
        }
        if overrides.hour.is_some() || shot.is_some() {
            sim.apply(SimCommand::SetWorldClock(ClockEdit::SetPaused(true)));
        }
        let weather_library = weather.map(|StartupWeather { library, table }| {
            let seed = cycle_seed(std::env::var(WEATHER_SEED_VAR), seed_from_clock());
            tracing::info!(
                "weather cycle seed {seed}; set {WEATHER_SEED_VAR}={seed} to roll the same weather again"
            );
            sim.install_weather(table, seed);
            library
        });
        if let Some(weather) = forced_weather {
            sim.apply(SimCommand::SetWeather(WeatherEdit::Force(weather)));
        }
        if let Some(table) = buoyancy_table {
            sim.set_material_buoyancy_table(std::sync::Arc::new(table));
        }
        sim.install_globals(globals);
        if let Some(catalog) = quest_catalog {
            sim.install_quests(std::sync::Arc::new(catalog), ref_types);
            sim.install_world_facts(world_facts);
        }
        if let Some(tree) = story_manager {
            sim.install_story_manager(std::sync::Arc::new(tree));
        }
        if !water_physics::test_plane_requested() {
            sim.set_water_query(Some(physics_query(water_world)));
        }
        let new_game_begun = start_mode == StartMode::Direct;
        if new_game_begun {
            sim.apply(SimCommand::SpawnPlayer { pos: start_pos });
            sim.set_fold_hold(true);
        }
        let mut audio = AudioSystem::open_default(
            Path::new(asset_server.asset_location()),
            settings.menu_music,
            &audio_diagnostics::from_env(),
        )?;
        if let Some(audio) = &mut audio {
            let world_music = load_world_music(
                &db_path,
                Path::new(&layout::audio_dir(asset_server.asset_location())),
            )
            .map_err(AudioError::from)?;
            audio.set_world_music(world_music);
        }
        let footstep_catalog = crate::assets::db::DbClient::new(&db_path)
            .and_then(|db| db.get_footstep_catalog())
            .map_err(StartupError::Footsteps)?;
        let foot_surface = foot_surface::FootSurface::new(
            crate::assets::db::DbClient::new(&db_path).map_err(StartupError::Footsteps)?,
            footstep_catalog.landscape_materials.clone(),
        );
        if let Some(audio) = &mut audio {
            let footsteps = Footsteps::new(
                footstep_catalog,
                Path::new(&layout::audio_dir(asset_server.asset_location())),
                seed_from_clock(),
            )
            .map_err(AudioError::from)?;
            audio.set_footsteps(footsteps);
            if let Some(item_sounds) = load_item_sounds(
                &db_path,
                Path::new(&layout::audio_dir(asset_server.asset_location())),
                seed_from_clock(),
            ) {
                audio.set_item_sounds(item_sounds);
            }
            if let Some(sound_resolver) = load_animation_sounds(
                &db_path,
                Path::new(&layout::audio_dir(asset_server.asset_location())),
                seed_from_clock(),
            ) {
                audio.set_sound_resolver(sound_resolver);
            }
            if let Some(loops) = load_sound_file_loops(&db_path) {
                audio.set_sound_loops(loops);
            }
            if let Some(weather_sounds) =
                weather_library.as_ref().map(sound_table).and_then(|table| {
                    load_or_report(
                        &db_path,
                        table,
                        Path::new(&layout::audio_dir(asset_server.asset_location())),
                    )
                })
            {
                audio.set_weather(weather_sounds);
            }
        }
        let sound_timing = audio.is_none().then(|| {
            load_animation_sounds(
                &db_path,
                Path::new(&layout::audio_dir(asset_server.asset_location())),
                seed_from_clock(),
            )
        });
        let sound_timing = sound_timing.flatten().map(script_link::SoundTiming::new);
        let sound_data::VoiceResources {
            data: voice_data,
            failures: line_failure_log,
        } = sound_data::load_voice_resources(&db_path);
        let placed_positions = script_link::PlacedPositions::open(&db_path);
        let furniture_catalog = furniture_seat::load_seating_catalog(&db_path);
        let menu_video = MenuVideo::new(
            settings.menu_video,
            Path::new(asset_server.asset_location()),
        );
        let mut flow = GameFlow::new(spawn_locations, menu_visible_rows, start_mode);
        if capture.is_some() {
            flow.hold_at_main_menu();
        }
        let pipboy_catalog = crate::assets::db::DbClient::new(&db_path)
            .and_then(|db| crate::assets::pipboy_catalog::load_pipboy_catalog(&db))
            .map_err(StartupError::Pipboy)?;
        if let Some(map) = &pipboy_catalog.world_map {
            pipboy.load_world_map(&device, &queue, &map.texture_key)?;
            pipboy.require_marker_art(map.markers.iter().map(|marker| marker.marker_type))?;
        }
        let hud_art = hud::HudArt::load(
            &hud_art_library,
            pipboy_catalog
                .world_map
                .iter()
                .flat_map(|map| map.markers.iter().map(|marker| marker.marker_type)),
            settings.compass_markers.height(),
        )?;
        drop(hud_art_library);
        hud.install_art(
            hud_art,
            hud::CompassMarkerConfig {
                distances: hud::MarkerDistances {
                    fade_start: compass_icon_fade_start_units,
                    location_range: compass_location_range_units,
                },
                laws: compass_marker_laws,
            },
        );
        pipboy.load_perk_grid(&device, &queue)?;
        let pipboy_catalog = Arc::new(pipboy_catalog);
        sim.set_pipboy_catalog(Arc::clone(&pipboy_catalog), marker_discovery);
        sim.set_compass_location_range(compass_location_range_units);
        if let Some((x, y)) = player_marker {
            sim.set_start_player_marker(x, y);
        }
        if let Some(form_keys) = crate::sim::dev_equip::dev_equip_from_env()? {
            sim.dev_equip(&form_keys)?;
        }
        let (mut texture_array, mut texture_residency, mut material_registry) =
            (texture_array, texture_residency, material_registry);
        let mut character_gpu = CharacterGpuContext {
            device: &device,
            queue: &queue,
            texture_array: &mut texture_array,
            residency: &mut texture_residency,
            material_registry: &mut material_registry,
            cube_array: &mut cube_array,
        };
        let screen_material = pipboy
            .register_screen_material(&mut character_gpu)
            .map_err(|error| StartupError::Pipboy(error.into()))?;
        let first_person = FirstPersonPlayer::boot(
            asset_server.asset_location(),
            crate::assets::db::DbClient::new(&db_path).map_err(StartupError::Database)?,
            &mut sim,
            &mut character_gpu,
            screen_material,
            settings.mouse_look,
            graph_seed,
        )?;
        timer.mark("first_person")?;
        let container_db =
            crate::assets::db::DbClient::new(&db_path).map_err(StartupError::Containers)?;
        let container_catalog =
            crate::assets::container_catalog::load_container_catalog(&container_db)
                .map_err(StartupError::Containers)?;
        let container_overrides = crate::sim::container_overrides::from_env()
            .and_then(|overrides| {
                crate::sim::container_overrides::spelled_as_stored(overrides, &container_db)
            })
            .map_err(StartupError::Containers)?;
        let start_items =
            crate::sim::start_items::from_env(&container_db).map_err(StartupError::Containers)?;
        sim.give_items(&start_items);
        let container_catalog = Arc::new(container_catalog);
        let mut container_menu = container_menu;
        if let Some(audio) = audio.as_mut()
            && let Some((records, sounds)) = container_menu::load_screen_sounds(
                &db_path,
                container_menu.sounds(),
                container_catalog.sounds(),
                Path::new(&layout::audio_dir(asset_server.asset_location())),
                seed_from_clock(),
            )
        {
            audio.set_one_shot_sounds(sounds);
            container_menu.set_sound_records(records);
        }
        sim.install_container_menu_rules(container_menu.rules());
        sim.install_containers(
            crate::sim::containers::ContainerStore::new(
                container_catalog,
                streamer.leveled_lists().unwrap_or_default(),
                streamer.session_seed(),
            )
            .with_overrides(container_overrides),
        );

        let cull_stats = CullStatsReadback::new(&device);
        let gpu_profiler = GpuProfiler::new(&device, &queue);
        timer.mark("sim_and_profiler")?;

        let material_bg_built_len = texture_array.bind_group_len();
        let loading_scene = LoadingScene::new(
            &device,
            &queue,
            tonemap::ui_gamma_format(surface_format),
            Path::new(asset_server.asset_location()),
            GradeSource {
                lut: settings.loading_screen_lut.clone(),
                db_path: db_path.clone(),
            },
        );
        let load_screens = LoadScreens {
            host: LoadScreenHost::new(
                &device,
                &queue,
                loading_scene,
                &settings.loading_lights,
                &settings.lamp_shadows,
                Path::new(asset_server.asset_location()),
                db_path.clone(),
                seed_from_clock(),
            )
            .with_model_controls(settings.loading_model),
            drag: DragTracker::default(),
            history: LoadHistory::default(),
            preview: LoadScreenPreview::default(),
        };
        let pick = settings.pick;
        let scripts = if streamer.scripts_available() {
            script_link::ScriptLink::new(
                streamer.script_files(),
                Box::new(crate::random::SplitMix64::new(seed_from_clock())),
                (streamer.enable_overlay(), streamer.enable_index()),
                settings.script_budget,
            )
            .with_persistent_scripts(streamer.persistent_scripts())
            .with_quest_scripts(script_link::QuestScripts::from_attachments(
                quest_attachments,
            ))
            .with_quest_scripts_read(streamer.quest_scripts_read())
            .with_stage_fragments(script_fragments)
        } else {
            script_link::ScriptLink::off(streamer.enable_overlay())
        };
        Ok(Box::new(Self {
            surface,
            device,
            device_loss,
            queue,
            config,
            is_surface_configured: false,
            window,
            world_pass_layout,
            object_pipelines,
            terrain_pipeline,
            debug_line_pipeline,
            skeleton_overlay,
            camera,
            camera_controller,
            lighting,
            interior_lighting,
            weather: WeatherSync::new(weather_library),
            weather_panel: WeatherPanelState::default(),
            rain,
            frame_binding,
            night_sky,
            shadow_renderer,
            lamp_shadow_cache,
            lamp_candidates: Vec::new(),
            dynamic_poses: Vec::new(),
            lamp_cull_slots: Vec::new(),
            lamp_atlas_preview,
            local_lights,
            world_seconds: 0.0,
            post,
            scene_copy,
            water_stage,
            effect_stage,
            refraction_stage,
            latest_frame: None,
            addon_fx: AddonFx::new(asset_server.asset_location()),
            light_anim: LightAnimator::new(asset_server.asset_location()),
            grass,
            bokeh_gate: settings.bokeh_gate,
            cached_vp: Mat4::IDENTITY,
            depth_texture,
            viewmodel_depth,
            hiz_pipeline,
            hiz_valid: false,
            debug_skip: DebugSkip::from_env(),
            object_mega,
            terrain_mega,
            object_instances,
            placed_lights,
            terrain_instances,
            texture_array,
            cube_array,
            texture_residency,
            texture_feedback,
            max_anisotropy: u32::from(texture_streaming.max_anisotropy),
            splatmaps,
            material_registry,
            characters,
            first_person,
            skinned_pipelines,
            anim_panel: AnimDebugPanel::default(),
            object_indirect,
            terrain_indirect,
            object_cull,
            terrain_cull,
            object_cull_bg,
            terrain_cull_bg,
            material_bind_group,
            shadow_material_bind_group,
            instance_bind_group,
            material_sampler,
            terrain_sampler,
            shadow_sampler,
            material_bg_dirty: false,
            material_bg_last_rebuild: Instant::now(),
            pending_slot_changes: SlotChanges::default(),
            pending_alpha_slots: Vec::new(),
            material_bg_built_len,
            streamer,
            worldspaces,
            interiors,
            pending_worldspace: None,
            pending_interior: None,
            world_mode: DebugWorldMode::Worldspace,
            interior_filter: String::new(),
            teleports,
            door_prompts,
            item_prompts,
            lock_prompts,
            player_owners,
            too_heavy_text,
            refusal_messages: RefusalMessages::new(refusal_texts),
            quest_feedback: QuestFeedback::new(quest_texts),
            quest_panel: QuestPanelState::default(),
            new_game_begun,
            new_game_pending: new_game_begun,
            quest_debug: None,
            start_arming: crate::game_flow::StartArming::default(),
            pipboy_catalog,
            prompt_cache: AimPromptCache::default(),
            aim_trace: aim_log::AimTrace::default(),
            frame_trace: FrameTrace::from_config(&crate::diag::config()),
            walk_in,
            pending_teleport: spawn_target,
            auto_activate: AutoActivate::from_env(AUTO_ACTIVATE_COOLDOWN_FRAMES),
            walk_in_hook: WalkInDevHook::from_list(
                &std::env::var("OPENFO4_AUTO_WALK_IN").unwrap_or_default(),
                AUTO_ACTIVATE_COOLDOWN_FRAMES,
            ),
            walk_in_fired: None,
            walk_in_trace: WalkInTrace::from_env(),
            animated_objects: AnimatedObjects::with_graphs(ObjectGraphs::new(
                asset_server.asset_location(),
            )),
            ragdoll_objects: RagdollObjects::default(),
            auto_anim: AutoAnim::from_env(),
            scripts,
            sound_timing,
            voice_data,
            line_failure_log,
            placed_positions,
            furniture_catalog,
            auto_characters: AutoCharacters::from_env(),
            reveal_texture_check: RevealTextureCheck::default(),
            sim,
            input_mode: InputMode::Walk,
            freeze_camera,
            release_cursor,
            walk_keys: WalkKeys::default(),
            disabled_controls: crate::papyrus::ControlSet::NONE,
            screen_fade: screen_fade::ScreenFade::default(),
            grab_input: GrabInput::new(pick.grab_hold()),
            pipboy_key: PipboyKey::new(settings.pipboy_key),
            pick,
            world_fov_beth,
            wrist_camera: pipboy_camera_trace::WristCamera {
                presence: crate::sim::pipboy::PipBoyPresence::Down,
                followed: None,
                world_vertical_fov_degrees: beth_fov_to_vertical(world_fov_beth),
                viewmodel_vertical_fov_degrees: beth_fov_to_vertical(
                    pipboy_frame::FIRST_PERSON_MESH_FOV_BASE,
                ),
                glass: None,
            },
            fov_adjust: 0.0,
            collision_wireframe: false,
            navmesh_overlay: NavmeshOverlay::new(crate::utils::env_flag(
                NAVMESH_OVERLAY_ENV,
                false,
            )),
            collision_wire_radius: 10000.0,
            collision_lines: LineBuffer::new("collision_wireframe_lines"),
            collision_wire_gen: 0,
            collision_wire_center: Vec3::ZERO,
            collision_wire_built_radius: 0.0,
            collision_wire_last_rebuild: Instant::now(),
            collision_wire_truncated: false,
            hud,
            version_overlay,
            pipboy,
            container_menu,
            pipboy_env,
            capture,
            shot,
            menu_session: MenuSession::default(),
            flow,
            audio,
            foot_surface,
            music_poll: PlacePoll::new(PLACE_POLLS_PER_SECOND),
            menu_video,
            menu,
            pointer_px: (0.0, 0.0),
            load_spawn_cell: WorldStreamer::camera_to_grid(start_pos),
            load_screens,
            quit_requested: false,
            debug_ui,
            mouse_capture,
            fps_utils,
            perf_log: perf_log_enabled.then(PerfLog::new),
            fps_limit,
            target_delta,
            show_markers: false,
            show_fx: false,
            decal_bias_enabled: true,
            toast_queue: Vec::new(),
            process_memory: utils::ProcessMemory::new(),
            vram_text: String::new(),
            memory_section_open: false,
            aimed_interactible: false,
            aimed_container: None,
            quick_loot_wheel: quick_loot_input::ListWheel::default(),
            transfer_keys,
            queued_sounds: Vec::new(),
            vram_last_refresh: Instant::now(),
            cull_stats,
            gpu_profiler,
        }))
    }

    /// The world-pass material bind group plus, unless masking is disabled
    /// (`SHADOW_ALPHA_MASK_ENV`), the one the shadow passes bind: identical
    /// except that textures no alpha-tested caster samples are stand-ins.
    fn build_material_bind_groups(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        texture_array: &TextureArray,
        cube_array: &CubeArray,
        material_sampler: &wgpu::Sampler,
        terrain_sampler: &wgpu::Sampler,
        shadow_sampler: &wgpu::Sampler,
        material_buffer: &wgpu::Buffer,
        splatmap_view: &wgpu::TextureView,
    ) -> (wgpu::BindGroup, Option<wgpu::BindGroup>) {
        let slot_mips_buffer = texture_array.slot_mips_buffer();
        let cube_views = cube_array.views();
        let build = |label: &str, views: &[&wgpu::TextureView]| {
            Self::build_material_bind_group(
                device,
                layout,
                label,
                views,
                &cube_views,
                material_sampler,
                terrain_sampler,
                shadow_sampler,
                material_buffer,
                splatmap_view,
                slot_mips_buffer,
            )
        };
        let world = build(
            "material_bind_group",
            &texture_array.build_bind_group_entries(),
        );
        let shadow = shadow_alpha_mask_enabled().then(|| {
            build(
                "shadow_material_bind_group",
                &texture_array.build_shadow_bind_group_entries(),
            )
        });
        (world, shadow)
    }

    fn build_material_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        label: &str,
        view_refs: &[&wgpu::TextureView],
        cube_view_refs: &[&wgpu::TextureView],
        material_sampler: &wgpu::Sampler,
        terrain_sampler: &wgpu::Sampler,
        shadow_sampler: &wgpu::Sampler,
        material_buffer: &wgpu::Buffer,
        splatmap_view: &wgpu::TextureView,
        slot_mips_buffer: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureViewArray(view_refs),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(material_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: material_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(terrain_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(splatmap_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(shadow_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: slot_mips_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureViewArray(cube_view_refs),
                },
            ],
        })
    }

    fn build_instance_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        object_buffer: &wgpu::Buffer,
        terrain_buffer: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("instance_bind_group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: object_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: terrain_buffer.as_entire_binding(),
                },
            ],
        })
    }

    fn extract_frustum_planes(frustum_mat: &Mat4) -> [[f32; 4]; 5] {
        let [left, right, bottom, top, _infinity, near] = frustum::clip_planes(frustum_mat);
        // With the infinite reverse-Z projection the depth-0 plane lies at
        // infinity (zero normal, culls nothing); the real near plane is depth 1.
        [left, right, bottom, top, near].map(|plane| plane.to_array())
    }

    #[tracing::instrument(skip_all, name = "render")]
    pub fn render(&mut self, _asset_server: &mut AssetServer) -> anyhow::Result<()> {
        self.device_loss.check()?;
        let frame_start = Instant::now();

        self.window.request_redraw();

        if !self.is_surface_configured {
            return Ok(());
        }

        // Sub-spans split the frame cost: swapchain back-pressure shows up in
        // `acquire`/`present`, staging-flush cost in `submit`.
        let output = {
            let _span = tracing::info_span!("acquire").entered();
            match self.surface.acquire_frame(&self.device, &self.config) {
                Some(frame) => frame,
                None => return Ok(()),
            }
        };

        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        if self.flow.phase().shows_menu() {
            self.render_menu_frame(output, &view, frame_start);
            return Ok(());
        }

        self.prepare_effects()?;

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Render Encoder"),
            });
        self.paint_pipboy_screen(&mut encoder);

        let encode_cull_span = tracing::info_span!("encode_cull").entered();
        // Clear draw counts unconditionally: the cull dispatches below are skipped
        // at zero instances, and stale counts would replay last frame's draws.
        self.object_indirect.clear_counts(&mut encoder);
        self.terrain_indirect.clear_counts(&mut encoder);
        self.gpu_profiler.begin_frame();

        let frustum_planes = Self::extract_frustum_planes(&self.cached_vp);
        let base_uniforms = CullUniforms {
            frustum_planes,
            total_instances: 0,
            show_markers: u32::from(self.show_markers),
            decal_bias_enabled: u32::from(self.decal_bias_enabled),
            show_fx: u32::from(self.show_fx),
            view_proj: self.cached_vp.to_cols_array_2d(),
            screen_size: [self.config.width as f32, self.config.height as f32],
            hiz_mip_count: self.hiz_pipeline.mip_count(),
            hiz_valid: u32::from(self.hiz_valid),
        };

        // GPU cull: objects. The dispatch covers the slab's high-water cursor
        // (holes self-cull via index_count == 0), but only while anything is
        // actually live.
        let skip = self.debug_skip;
        let object_count = self.object_instances.dispatch_count();
        if !skip.skips(DebugPass::Cull)
            && object_count > 0
            && self.object_instances.live_count() > 0
        {
            let cull_uniforms = CullUniforms {
                total_instances: object_count,
                ..base_uniforms
            };
            self.object_cull.dispatch(
                &mut encoder,
                &self.object_cull_bg,
                &cull_uniforms,
                &self.queue,
                &self.gpu_profiler,
            );
        }

        // GPU cull: terrain
        let terrain_count = self.terrain_instances.len();
        if !skip.skips(DebugPass::Cull) && terrain_count > 0 {
            let cull_uniforms = CullUniforms {
                total_instances: terrain_count,
                ..base_uniforms
            };
            self.terrain_cull.dispatch(
                &mut encoder,
                &self.terrain_cull_bg,
                &cull_uniforms,
                &self.queue,
                &self.gpu_profiler,
            );
        }

        if !skip.skips(DebugPass::Lights) {
            self.local_lights.encode(
                &mut encoder,
                &self.queue,
                &LocalLightFrame {
                    camera: &self.camera,
                    view_proj: self.cached_vp,
                    frustum_planes,
                    screen_size: base_uniforms.screen_size,
                    hiz_mip_count: base_uniforms.hiz_mip_count,
                    hiz_valid: self.hiz_valid,
                    slot_count: self.placed_lights.dispatch_count(),
                    lights_loaded: self.placed_lights.live_count(),
                    settings: &self.lighting.local_lights,
                    shadow_lamps: &self.lamp_cull_slots,
                },
                &self.gpu_profiler,
            );
        }

        // Copy post-cull counts for the debug-UI stats (encoded after the cull
        // dispatches, so the copies observe this frame's counts).
        self.cull_stats.encode_copy(
            &mut encoder,
            &self.object_indirect.count_buffer,
            &self.terrain_indirect.count_buffer,
        );

        drop(encode_cull_span);

        let shadow_scene = ShadowScene {
            material_bind_group: self
                .shadow_material_bind_group
                .as_ref()
                .unwrap_or(&self.material_bind_group),
            instance_bind_group: &self.instance_bind_group,
            object_mega: &self.object_mega,
            terrain_mega: &self.terrain_mega,
            object_count: self.object_instances.dispatch_count(),
            terrain_count: self.terrain_instances.len(),
            skinned: self.characters.scene(),
        };
        {
            let _span = tracing::info_span!("shadows").entered();
            if !skip.skips(DebugPass::Shadows) {
                self.shadow_renderer.encode(
                    &mut encoder,
                    &self.queue,
                    &shadow_scene,
                    &self.gpu_profiler,
                );
                if self.lighting.lamp_shadows.settings.show_atlas {
                    self.shadow_renderer.encode_atlas_preview(&mut encoder);
                }
            }
        }

        let world_skipped = skip.skips(DebugPass::World);
        if !world_skipped {
            self.rain.prepare(
                RainGpu {
                    device: &self.device,
                    queue: &self.queue,
                    encoder: &mut encoder,
                    shadows: &self.shadow_renderer,
                    scene: &shadow_scene,
                    profiler: &self.gpu_profiler,
                },
                &self.camera,
                self.streamer.loaded_generation(),
                self.water_stage.camera_water().underwater,
            );
        }

        let encode_world_span = tracing::info_span!("encode_world_pass").entered();
        let pipelines = self.object_pipelines.pipelines_in_bucket_order();
        let skinned = self.characters.scene();
        let skinned_pipelines = &self.skinned_pipelines;

        // Every pipeline of both world passes shares the world pass layout, so
        // the groups are bound once per pass.
        let bind_world_groups = |pass: &mut wgpu::RenderPass| {
            pass.set_bind_group(0, &self.material_bind_group, &[]);
            self.frame_binding.bind(pass);
            pass.set_bind_group(2, &self.instance_bind_group, &[]);
            pass.set_bind_group(FEEDBACK_GROUP, self.texture_feedback.bind_group(), &[]);
        };
        let bind_object_mega = |pass: &mut wgpu::RenderPass, mega: &'_ MegaBuffer| {
            pass.set_vertex_buffer(0, mega.vertex_buffer.slice(..));
            pass.set_index_buffer(mega.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        };
        let draw_bucket = |pass: &mut wgpu::RenderPass, bucket: usize| {
            pass.set_pipeline(pipelines[bucket]);
            // Cap executed draws at this bucket's capacity — safe even if the
            // GPU count overran, since the shader dropped writes past it.
            pass.multi_draw_indexed_indirect_count(
                &self.object_indirect.draw_buffers[bucket],
                0,
                &self.object_indirect.count_buffer,
                (bucket * std::mem::size_of::<u32>()) as u64,
                self.object_indirect.capacity(bucket),
            );
        };
        // Characters swap the instance group for their own; the static draws
        // after them need theirs back.
        let show_fx = self.show_fx;
        let draw_skinned = |pass: &mut wgpu::RenderPass, layer: RenderLayer, blended: bool| {
            let drew = skinned.draw(pass, Visibility::Camera(layer), |part| {
                let material = &part.material;
                (material.kind.is_blended() == blended && (show_fx || !part.hidden_by_default))
                    .then(|| skinned_pipelines.pipeline(material.kind, material.two_sided))
            });
            if drew {
                pass.set_bind_group(2, &self.instance_bind_group, &[]);
            }
        };

        // Opaque world pass: clears colour and depth, draws the objects, terrain,
        // decals and sky the water stage may sample through the scene copy. Grass
        // follows in its own pass; `world` timing excludes it.
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Render Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: self.post.hdr_view(),
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color(self.lighting.background_color())),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                occlusion_query_set: None,
                timestamp_writes: self
                    .gpu_profiler
                    .render_writes(GpuPass::World, SpanPart::Whole),
                multiview_mask: None,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_texture.view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
            });

            if !world_skipped {
                bind_world_groups(&mut render_pass);

                // Draw order matters: depth-writing object buckets first, then terrain,
                // then the decals, and the translucent blend buckets in the second pass.
                // Overlays don't write depth, so terrain drawn after them would overwrite
                // their pixels wherever it lies behind; equally, drawing decals before
                // terrain would let terrain cover ground decals (they no longer write
                // depth to win against it).
                bind_object_mega(&mut render_pass, &self.object_mega);
                for bucket in 0..gpu_driven::FIRST_AFTER_TERRAIN_BUCKET {
                    draw_bucket(&mut render_pass, bucket);
                }
                draw_skinned(&mut render_pass, RenderLayer::World, false);

                // Terrain
                render_pass.set_pipeline(&self.terrain_pipeline.pipeline);
                render_pass.set_vertex_buffer(0, self.terrain_mega.vertex_buffer.slice(..));
                render_pass.set_index_buffer(
                    self.terrain_mega.index_buffer.slice(..),
                    wgpu::IndexFormat::Uint32,
                );
                render_pass.multi_draw_indexed_indirect_count(
                    &self.terrain_indirect.draw_buffer,
                    0,
                    &self.terrain_indirect.count_buffer,
                    0,
                    self.terrain_indirect.max_draws(),
                );

                // Decals belong to the opaque scene the water covers: drawn after the
                // water they would show through it (submerged rock and riverbed decals).
                bind_object_mega(&mut render_pass, &self.object_mega);
                for bucket in gpu_driven::DECAL_BUCKETS {
                    draw_bucket(&mut render_pass, bucket);
                }

                // Sky fills every pixel no geometry touched, so the blend buckets of
                // the second pass composite over it. Interiors show the clear colour
                // instead.
                if self.lighting.draws_sky() {
                    self.post.draw_sky(&mut render_pass);
                    if self.lighting.sky_objects().is_some()
                        && let Some(night_sky) = &self.night_sky
                    {
                        night_sky.draw(&mut render_pass, self.texture_feedback.bind_group());
                    }
                }
            }
        }

        // Grass gets its own pass so it is timed apart from `world`. It loads the
        // world pass's colour and depth and writes depth like the opaque objects, so
        // the water passes and the next frame's HiZ see it. The sky test only passes
        // where nothing wrote depth, so drawing grass after it changes no pixel.
        if !world_skipped {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Grass Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: self.post.hdr_view(),
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                occlusion_query_set: None,
                timestamp_writes: self
                    .gpu_profiler
                    .render_writes(GpuPass::Grass, SpanPart::Whole),
                multiview_mask: None,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_texture.view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
            });
            // Grass owns bind group 3, which the object pipelines use for the
            // texture feedback.
            bind_world_groups(&mut render_pass);
            self.grass.sync_controls(&self.queue);
            self.grass.draw(
                &mut render_pass,
                &GrassView {
                    eye: self.camera.eye,
                    planes: frustum::clip_planes(&self.cached_vp),
                },
            );
        }

        if !skip.skips(DebugPass::WaterDisplacement) {
            self.water_stage
                .encode_displacement(&mut encoder, &self.gpu_profiler);
        }

        if !world_skipped && !skip.skips(DebugPass::Water) {
            self.water_stage.encode_prepasses(
                &self.device,
                &mut encoder,
                &self.scene_copy,
                self.post.hdr_view(),
                &self.depth_texture.view,
                &self.object_mega,
            );
        }

        if !world_skipped
            && self.scene_copy.wanted(
                self.water_stage.has_work()
                    || self.effect_stage.needs_scene_copy()
                    || self.refraction_stage.has_work(),
            )
        {
            self.scene_copy.encode(
                &mut encoder,
                self.post.hdr_texture(),
                &self.depth_texture.texture,
            );
        }

        if !world_skipped && !skip.skips(DebugPass::Water) && !skip.skips(DebugPass::WaterSsr) {
            self.water_stage.encode_ssr(
                &self.device,
                &mut encoder,
                &self.scene_copy,
                &self.depth_texture.view,
                &self.object_mega,
                &self.gpu_profiler,
            );
        }

        // Translucent pass: loads the opaque result, then the water stage and the
        // overlay buckets. Timed as `water`, so it includes
        // the overlay buckets.
        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Translucent Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: self.post.hdr_view(),
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                occlusion_query_set: None,
                timestamp_writes: self
                    .gpu_profiler
                    .render_writes(GpuPass::Water, SpanPart::Whole),
                multiview_mask: None,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_texture.view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
            });

            if !world_skipped {
                bind_world_groups(&mut render_pass);

                if !skip.skips(DebugPass::Water)
                    && self
                        .water_stage
                        .draw(&mut render_pass, &self.scene_copy, &self.object_mega)
                {
                    bind_world_groups(&mut render_pass);
                }

                // Blended buckets (the water stage may have switched the
                // vertex/index buffers — rebind). These depth-test but don't
                // depth-write.
                bind_object_mega(&mut render_pass, &self.object_mega);
                for bucket in gpu_driven::TRANSLUCENT_BUCKETS {
                    draw_bucket(&mut render_pass, bucket);
                }
                draw_skinned(&mut render_pass, RenderLayer::World, true);

                // Heat haze: distorts the opaque scene copy, before the effects.
                if self
                    .refraction_stage
                    .draw(&mut render_pass, &self.scene_copy)
                {
                    bind_world_groups(&mut render_pass);
                }

                // Effect shapes and particles: after every other translucent
                // draw, sorted among themselves.
                if self.effect_stage.draw(&mut render_pass, &self.scene_copy) {
                    bind_world_groups(&mut render_pass);
                }
            }
        }
        if !world_skipped {
            self.rain.encode(
                &mut encoder,
                self.post.hdr_view(),
                &self.depth_texture.view,
                &self.frame_binding,
                &self.gpu_profiler,
            );
        }
        if !world_skipped && !skip.skips(DebugPass::DepthOfField) {
            let underwater = self
                .water_stage
                .underwater_dof()
                .filter(|_| !skip.skips(DebugPass::Water));
            let camera = DofCamera {
                near: self.camera.znear * UNITS_FROM_ENGINE,
                far: self.camera.zfar * UNITS_FROM_ENGINE,
            };
            if let Some(frame) = select_frame(
                self.lighting.depth_of_field(),
                underwater.as_ref().map(|inputs| inputs.image_space),
                self.bokeh_gate,
                camera,
                self.post.target_size(),
            ) {
                self.post.encode_depth_of_field(
                    &self.device,
                    &self.queue,
                    &mut encoder,
                    &self.depth_texture.view,
                    underwater.and_then(|inputs| inputs.surface_depth),
                    &frame,
                );
            }
        }

        // Viewmodels draw last into the already depth-of-field-blurred colour with a depth buffer
        // of their own: nothing in the world can occlude them, they still occlude each other,
        // and the world depth the HiZ pyramid and the overlays read stays untouched. They are
        // projected with the first-person field of view (`pipboy_frame::follow_wrist`).
        let viewmodel_layer = Visibility::Camera(RenderLayer::Viewmodel);
        if !world_skipped && skinned.any_admitted(viewmodel_layer) {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Viewmodel Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: self.post.hdr_view(),
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                occlusion_query_set: None,
                timestamp_writes: self
                    .gpu_profiler
                    .render_writes(GpuPass::FirstPerson, SpanPart::Whole),
                multiview_mask: None,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.viewmodel_depth.view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
            });
            bind_world_groups(&mut render_pass);
            self.frame_binding.bind_viewmodel(&mut render_pass);
            draw_skinned(&mut render_pass, RenderLayer::Viewmodel, false);
            draw_skinned(&mut render_pass, RenderLayer::Viewmodel, true);
        }
        drop(encode_world_span);

        let encode_post_span = tracing::info_span!("encode_post").entered();
        // HiZ pyramid for next frame's occlusion culling.
        if !skip.skips(DebugPass::Hiz) {
            self.hiz_pipeline.generate(&mut encoder, &self.gpu_profiler);
        }

        if !skip.skips(DebugPass::Exposure) {
            self.post
                .encode_auto_exposure(&mut encoder, &self.gpu_profiler);
        }

        let tonemap_view = output.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.post.tonemap_target_format()),
            ..Default::default()
        });
        if !skip.skips(DebugPass::Tonemap) {
            self.post.encode_tonemap(
                &mut encoder,
                &tonemap_view,
                &self.frame_binding,
                &self.gpu_profiler,
            );
        }

        // Debug overlays draw on the displayed picture, so their colours are shown as stored
        // whatever the exposure and grading make of the scene.
        let overlay_view = output.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(tonemap::ui_gamma_format(self.config.format)),
            ..Default::default()
        });
        if !world_skipped {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Debug Overlay Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &overlay_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_texture.view,
                    depth_ops: None,
                    stencil_ops: None,
                }),
            });
            bind_world_groups(&mut render_pass);
            if self.collision_wireframe {
                self.collision_lines
                    .draw(&mut render_pass, &self.debug_line_pipeline.pipeline);
            }
            self.navmesh_overlay
                .draw(&mut render_pass, &self.debug_line_pipeline.pipeline);
            self.local_lights
                .draw_spheres(&mut render_pass, &self.lighting.local_lights);
        }
        self.skeleton_overlay
            .encode(&mut encoder, &overlay_view, &self.frame_binding);

        // Native HUD overlay. Color-only, LoadOp::Load, no depth: the HiZ
        // pyramid above already consumed the depth buffer, so the HUD must not
        // touch it. Drawn before egui so the developer menu paints over the HUD.
        // The Pip-Boy replaces the HUD while it is open.
        // A shot shows the world alone, plus the HUD when asked: never the Pip-Boy, version line
        // or developer UI.
        let shows_interface = !self.shot_active();
        let shows_hud = shows_interface || self.shot_shows_hud();
        let loading_overlay_up = self.overlay_view().alpha > 0.0;
        self.render_screen_fade(&mut encoder, &output.texture, loading_overlay_up);
        self.render_pipboy_window(
            &mut encoder,
            hud::DisplayView(&overlay_view),
            shows_interface,
        );
        // The container screen stands in for the HUD while it is open, so a shot that keeps the
        // HUD keeps the screen too: a replay photographs it with `OPENFO4_SHOT_HUD=1`.
        let container_menu = self.sim.container_menu();
        self.container_menu.sync_open(container_menu.is_some());
        if shows_hud && !skip.skips(DebugPass::PipBoy) {
            self.container_menu.render_vignette(
                &self.device,
                &self.queue,
                &mut encoder,
                hud::DisplayView(&overlay_view),
                [self.config.width, self.config.height],
                &self.gpu_profiler,
            );
        }
        if let Some(snapshot) = container_menu
            && shows_hud
            && !skip.skips(DebugPass::PipBoy)
        {
            self.container_menu.render(
                &self.device,
                &self.queue,
                &mut encoder,
                hud::DisplayView(&overlay_view),
                [self.config.width, self.config.height],
                &self.gpu_profiler,
                &snapshot,
            );
        }
        // Over the open Pip-Boy the HUD holds only its message list (`update_over_pipboy`).
        if shows_hud && !skip.skips(DebugPass::Hud) {
            self.hud.render(
                &self.device,
                &self.queue,
                &mut encoder,
                hud::DisplayView(&overlay_view),
                &self.gpu_profiler,
                self.screen_fade.hud_opacity(),
            );
        }
        self.flush_pipboy_actions();
        drop(encode_post_span);

        // The black layer of the loading screen and the reveal fade, over the world and
        // the HUD and under the debug UI.
        let overlay = self.overlay_view();
        let overlay_alpha = overlay.alpha;
        if overlay_alpha > 0.0 {
            let menu_view = self.menu.target_view(&output.texture);
            let framebuffer = (self.config.width, self.config.height);
            let layers = overlay.layers;
            let art_shown = self.art_shown();
            self.menu.render_backdrop(
                &self.device,
                &self.queue,
                &mut encoder,
                &menu_view,
                framebuffer,
                overlay_alpha,
            );
            if art_shown {
                self.load_screens
                    .host
                    .render(&mut encoder, &menu_view, framebuffer, overlay_alpha);
            }
            let foreground = OverlayForeground {
                alpha: overlay_alpha,
                loading_seconds: overlay.loading_seconds,
                panel: (layers.panel && art_shown)
                    .then(|| PanelContent::placeholder(self.load_screens.host.tip())),
            };
            self.menu.render_foreground(
                &self.device,
                &self.queue,
                &mut encoder,
                &menu_view,
                framebuffer,
                foreground,
            );
        }

        if shows_interface {
            self.render_version_overlay(&mut encoder, &view);
        }

        // Queued toasts must register before debug_ui.render so they paint
        // inside this frame's egui pass.
        self.show_queued_toasts();

        // Refresh the (expensive) allocator report at most twice a second.
        if self.memory_section_open
            && (self.vram_text.is_empty()
                || self.vram_last_refresh.elapsed() > Duration::from_millis(500))
        {
            let _span = tracing::info_span!("vram_report").entered();
            self.vram_last_refresh = Instant::now();
            self.vram_text = match self.device.generate_allocator_report() {
                Some(report) => format!(
                    "VRAM allocated: {}\nVRAM reserved: {}",
                    utils::format_bytes(report.total_allocated_bytes),
                    utils::format_bytes(report.total_reserved_bytes)
                ),
                None => String::from("VRAM: unavailable"),
            };
        }

        // Compute the load-door activation state up front: a &self method can't
        // be called inside the egui closure once `self.debug_ui` is borrowed
        // mutably by render, so capture the plain bool here.
        let dbg_interactible = self.aimed_interactible;
        let developer_window_visible = self.developer_window_visible() && !self.capture_active();
        let mut preview_request: Option<ScreenRequest> = None;
        let mut memory_section_open = false;
        let mut input_mode_toggled = false;

        // Debug UI
        let egui_span = tracing::info_span!("egui").entered();
        if shows_interface && !skip.skips(DebugPass::Egui) {
            self.debug_ui.render(
                &self.window,
                &self.device,
                &self.queue,
                &self.config,
                &mut encoder,
                &view,
                &self.gpu_profiler,
                |ctx| {
                    if !developer_window_visible {
                        return;
                    }
                    egui::Window::new("Developer Menu")
                        .default_open(false)
                        .show(ctx, |ui| {
                        let total_objects = self.object_instances.live_count();
                        let total_terrain = self.terrain_instances.len();

                        egui::CollapsingHeader::new("Performance")
                            .default_open(true)
                            .show(ui, |ui| {
                                ui.label(format!("FPS: {:.1}", self.fps_utils.fps()));
                                let response = ui.add(
                                    egui::DragValue::new(&mut self.fps_limit)
                                        .speed(1)
                                        .prefix("FPS Limit: "),
                                );
                                if response.changed() {
                                    self.fps_utils.clear_history();
                                    self.target_delta = 1.0 / self.fps_limit as f32;
                                }
                                egui::CollapsingHeader::new("GPU timings")
                                    .default_open(false)
                                    .show(ui, |ui| gpu_profiler_section(ui, &self.gpu_profiler));
                            });

                        egui::CollapsingHeader::new("Debug view")
                            .default_open(false)
                            .show(ui, |ui| {
                                debug_view::debug_view_section(
                                    ui,
                                    &mut self.lighting.debug_view,
                                    self.texture_feedback.enabled(),
                                );
                            });

                        let memory = egui::CollapsingHeader::new("Memory")
                            .default_open(false)
                            .show(ui, |ui| {
                                ui.label(format!(
                                    "RAM allocated: {}",
                                    utils::format_bytes(self.process_memory.bytes())
                                ));
                                ui.label(&self.vram_text);
                            });
                        memory_section_open = memory.body_returned.is_some();

                        egui::CollapsingHeader::new("Textures & Materials")
                            .default_open(false)
                            .show(ui, |ui| {
                                ui.label(format!(
                                    "Textures: {} live / {} peak / {}",
                                    self.texture_array.live_slots(),
                                    self.texture_array.used_slots(),
                                    MAX_TEXTURES
                                ));
                                ui.label(format!(
                                    "Texture memory: {} resident, {} reads pending",
                                    utils::format_bytes(
                                        self.texture_residency.stats.resident_bytes
                                    ),
                                    self.texture_residency.stats.pending,
                                ));
                                ui.label(format!(
                                    "Splat layers: {} live",
                                    self.splatmaps.live_layers()
                                ));
                                ui.label(format!("Materials: {}", self.material_registry.len()));
                            });

                        egui::CollapsingHeader::new("Instances")
                            .default_open(false)
                            .show(ui, |ui| {
                                ui.label(format!(
                                    "Object instances: {} (slab {}/{}, {} holes)",
                                    total_objects,
                                    self.object_instances.dispatch_count(),
                                    self.object_instances.capacity(),
                                    self.object_instances.hole_count(),
                                ));
                                ui.label(format!(
                                    "Placed lights: {} (slab {}/{}, {} holes)",
                                    self.placed_lights.live_count(),
                                    self.placed_lights.dispatch_count(),
                                    self.placed_lights.capacity(),
                                    self.placed_lights.hole_count(),
                                ));
                                ui.label(format!("Terrain instances: {total_terrain}"));
                            });

                        egui::CollapsingHeader::new("Culling & Meshes")
                            .default_open(false)
                            .show(ui, |ui| {
                                // GPU cull results, ~2 frames stale.
                                let stats = &self.cull_stats.latest;
                                let visible = stats.objects_total();
                                let culled_pct = if total_objects > 0 {
                                    100.0 * (1.0 - visible as f32 / total_objects as f32)
                                } else {
                                    0.0
                                };
                                ui.label(format!(
                                    "Visible objects: {visible} / {total_objects} ({culled_pct:.0}% culled)"
                                ));
                                ui.label(format!(
                                    "  opaque {} / atest {} / blend {} / decal {}",
                                    stats.object_buckets[0] + stats.object_buckets[1],
                                    stats.object_buckets[2] + stats.object_buckets[3],
                                    stats.object_buckets[6] + stats.object_buckets[7],
                                    stats.object_buckets[4]
                                        + stats.object_buckets[5]
                                        + stats.object_buckets[8]
                                        + stats.object_buckets[9],
                                ));
                                ui.label(format!(
                                    "Visible terrain: {} / {}",
                                    stats.terrain, total_terrain
                                ));
                                ui.label(format!(
                                    "Unique meshes (objects): {}",
                                    self.object_mega.mesh_count()
                                ));
                                ui.label(format!(
                                    "Unique meshes (terrain): {}",
                                    self.terrain_mega.mesh_count()
                                ));
                                ui.label(format!(
                                    "Object mega: {:.0}M / {:.0}M verts",
                                    self.object_mega.vertex_used() as f32 / 1e6,
                                    self.object_mega.vertex_capacity() as f32 / 1e6,
                                ));
                                ui.label(format!(
                                    "Terrain mega: {:.1}M / {:.1}M verts",
                                    self.terrain_mega.vertex_used() as f32 / 1e6,
                                    self.terrain_mega.vertex_capacity() as f32 / 1e6,
                                ));
                            });

                        egui::CollapsingHeader::new("World")
                            .default_open(false)
                            .show(ui, |ui| {
                                // World mode: Worldspace streams the open world; Interior
                                // drops it and loads one interior cell as a walkable unit.
                                // Flipping the toggle only swaps which picker shows — nothing
                                // loads until a row is picked.
                                ui.horizontal(|ui| {
                                    ui.label("World mode:");
                                    ui.selectable_value(
                                        &mut self.world_mode,
                                        DebugWorldMode::Worldspace,
                                        "Worldspace",
                                    );
                                    ui.selectable_value(
                                        &mut self.world_mode,
                                        DebugWorldMode::Interior,
                                        "Interior",
                                    );
                                });
                                match self.world_mode {
                                    DebugWorldMode::Worldspace => {
                                        ui.horizontal(|ui| {
                                            ui.label("Worldspace:");
                                            let current = self.streamer.worldspace.clone();
                                            let selected_text = self
                                                .worldspaces
                                                .iter()
                                                .find(|w| w.form_key == current)
                                                .map_or(current.as_str(), |w| w.label.as_str());
                                            let mut chosen = current.clone();
                                            egui::ComboBox::from_id_salt("worldspace_select")
                                                .selected_text(selected_text)
                                                .show_ui(ui, |ui| {
                                                    for opt in &self.worldspaces {
                                                        ui.selectable_value(
                                                            &mut chosen,
                                                            opt.form_key.clone(),
                                                            &opt.label,
                                                        );
                                                    }
                                                });
                                            // Re-picking the current worldspace while inside an
                                            // interior is the way back out, so also fire when
                                            // in an interior even if the key is unchanged.
                                            if chosen != current || self.streamer.in_interior() {
                                                self.pending_worldspace = Some(chosen);
                                            }
                                        });
                                    }
                                    DebugWorldMode::Interior => {
                                        ui.horizontal(|ui| {
                                            ui.label("Filter:");
                                            ui.text_edit_singleline(&mut self.interior_filter);
                                        });
                                        ui.horizontal(|ui| {
                                            ui.label("Interior:");
                                            let needle = self.interior_filter.to_ascii_lowercase();
                                            // The streamer's loaded interior is the single
                                            // source of truth for the current selection, so the
                                            // button text clears itself the moment we leave one.
                                            let current = self.streamer.current_interior();
                                            let selected_text = current
                                                .and_then(|fk| {
                                                    self.interiors.iter().find(|i| i.form_key == fk)
                                                })
                                                .map_or("(pick interior)", |i| i.label.as_str());
                                            // Collect the click after the combo closure so the
                                            // borrow of self.interiors ends before we write
                                            // pending_interior.
                                            let mut picked: Option<String> = None;
                                            egui::ComboBox::from_id_salt("interior_select")
                                                .selected_text(selected_text)
                                                .show_ui(ui, |ui| {
                                                    for opt in &self.interiors {
                                                        if !needle.is_empty()
                                                            && !opt
                                                                .label
                                                                .to_ascii_lowercase()
                                                                .contains(&needle)
                                                        {
                                                            continue;
                                                        }
                                                        let selected =
                                                            current == Some(opt.form_key.as_str());
                                                        if ui
                                                            .selectable_label(selected, &opt.label)
                                                            .clicked()
                                                        {
                                                            picked = Some(opt.form_key.clone());
                                                        }
                                                    }
                                                });
                                            if let Some(fk) = picked {
                                                self.pending_interior = Some(fk);
                                            }
                                        });
                                    }
                                }
                            });

                        egui::CollapsingHeader::new("Loading screen")
                            .default_open(false)
                            .show(ui, |ui| {
                                preview_request = loading_screen_section(ui, &mut self.load_screens);
                            });

                        egui::CollapsingHeader::new("Streaming")
                            .default_open(false)
                            .show(ui, |ui| {
                                ui.label(format!(
                                    "Loaded cells: {} ({} full + {} LOD)",
                                    self.streamer.loaded_cell_count()
                                        + self.streamer.lod_loaded_cell_count(),
                                    self.streamer.loaded_cell_count(),
                                    self.streamer.lod_loaded_cell_count(),
                                ));
                                ui.label(format!(
                                    "Pending: {} full + {} LOD",
                                    self.streamer.pending_cell_count(),
                                    self.streamer.lod_pending_cell_count(),
                                ));
                                let (full_rate, lod_rate) = self.streamer.spawn_rates();
                                ui.label(format!(
                                    "Spawn rate: {full_rate:.0} full/s, {lod_rate:.0} LOD/s",
                                ));
                                // Spawn mode: Loading floors the integrate/upload
                                // budgets and wakes the whole worker pool; Streaming
                                // (gameplay default) keeps one worker and the
                                // hitch-free budgets. Picking either pins it — the
                                // SPAWN_COMPLETE auto-drop only moves the boot default.
                                ui.horizontal(|ui| {
                                    ui.label("Spawn mode:");
                                    let mut mode = self.streamer.mode();
                                    let changed = ui
                                        .selectable_value(
                                            &mut mode,
                                            LoadMode::Streaming,
                                            "Streaming",
                                        )
                                        .changed()
                                        | ui.selectable_value(
                                            &mut mode,
                                            LoadMode::Loading,
                                            "Loading",
                                        )
                                        .changed();
                                    if changed {
                                        self.streamer.set_mode(mode);
                                    }
                                });
                                ui.label(format!(
                                    "Workers: {}/{} active",
                                    self.streamer.active_worker_count(),
                                    self.streamer.pool_size(),
                                ));
                                ui.add(
                                    egui::DragValue::new(self.streamer.max_cells_per_frame_mut())
                                        .range(1..=100)
                                        .prefix("Cells/frame"),
                                );
                                // Ranges keep (2*(stream+lod)+1)^2 within the 2048-layer
                                // splatmap array; beyond it splats degrade to the fallback.
                                ui.add(
                                    egui::DragValue::new(self.streamer.stream_radius_mut())
                                        .speed(1)
                                        .range(1..=20)
                                        .prefix("High Detail Radius: "),
                                );
                                ui.add(
                                    egui::DragValue::new(self.streamer.lod_radius_mut())
                                        .speed(1)
                                        .range(0..=50)
                                        .prefix("LOD Radius: "),
                                );
                            });

                        egui::CollapsingHeader::new("Markers & FX")
                            .default_open(false)
                            .show(ui, |ui| {
                                ui.label(format!(
                                    "Marker instances ({}): {}",
                                    if self.show_markers { "shown" } else { "hidden" },
                                    self.streamer.marker_instance_count(),
                                ));
                                ui.checkbox(&mut self.show_markers, "Show markers (M)");
                                ui.label(format!(
                                    "Hidden FX instances ({}): {}",
                                    if self.show_fx { "shown" } else { "hidden" },
                                    self.streamer.fx_instance_count(),
                                ));
                                ui.checkbox(&mut self.show_fx, "Show FX (F)");
                                ui.checkbox(&mut self.decal_bias_enabled, "Decal depth bias (B)");
                            });

                        egui::CollapsingHeader::new("Player")
                            .default_open(false)
                            .show(ui, |ui| {
                                let pd = self.sim.player_debug();
                                let player_state = if !pd.spawned && pd.waiting_for_ground {
                                    "waiting for ground"
                                } else if !pd.spawned {
                                    "unspawned"
                                } else if pd.waiting_for_ground {
                                    "teleporting"
                                } else if pd.grounded {
                                    "grounded"
                                } else {
                                    "airborne"
                                };
                                ui.label(format!("Player State: {player_state}"));
                                ui.label(format!(
                                    "Position: ({:.1}, {:.1}, {:.1}) Cell: ({}, {})",
                                    pd.pos.x, pd.pos.y, pd.pos.z, pd.cell.0, pd.cell.1
                                ));
                                ui.label(format!("Vertical velocity: {:.2}", pd.vertical_vel));
                                ui.label(format!(
                                    "Heading: {:.1}\u{b0}",
                                    crate::bethesda_space::compass_heading_degrees(
                                        self.camera_controller.yaw()
                                    )
                                ));
                                if let Some(hit) = self.sim.debug_ray_hit(
                                    self.camera.eye,
                                    self.camera_controller.forward(),
                                    2000.0,
                                ) {
                                    // Every mesh path starts with the meshes
                                    // folder — constant, so drop it.
                                    let path = layout::below_meshes(&hit.mesh_path);
                                    ui.label(format!("Aim: {} @ {:.1}", path, hit.dist));
                                    ui.label(format!(
                                        "Ref: {}",
                                        hit.ref_id.as_deref().unwrap_or("-")
                                    ));
                                } else {
                                    ui.label("Aim: -");
                                    ui.label("Ref: -");
                                }
                                ui.label(format!("is_interactible: {dbg_interactible}"));
                            });

                        egui::CollapsingHeader::new("Physics")
                            .default_open(false)
                            .show(ui, |ui| {
                                let st = self.sim.stats();
                                ui.label(format!(
                                    "Colliders: {} across {} cells",
                                    st.collider_count, st.cells_with_colliders
                                ));
                                ui.label(format!(
                                    "Physics step: {} µs, {} steps/frame",
                                    st.last_step_micros, st.steps_last_tick
                                ));
                                ui.label(format!(
                                    "Dynamic bodies: {} active / {} resident",
                                    st.active_dynamic, st.dyn_total
                                ));
                                ui.add(
                                    egui::DragValue::new(self.streamer.physics_radius_mut())
                                        .speed(1)
                                        .range(1..=8)
                                        .prefix("Physics Radius: "),
                                );
                                ui.checkbox(
                                    &mut self.collision_wireframe,
                                    "Collision wireframe (C)",
                                );
                                if let Some(settings) = ragdoll_settings_section(
                                    ui,
                                    self.sim.ragdoll_settings(),
                                    &mut self.skeleton_overlay,
                                ) {
                                    self.sim.apply(SimCommand::SetRagdollSettings(settings));
                                }
                            });

                        script_link::scripts_section(ui, &self.scripts);

                        egui::CollapsingHeader::new("Navmesh")
                            .default_open(false)
                            .show(ui, |ui| {
                                navmesh_section(
                                    ui,
                                    &mut self.navmesh_overlay,
                                    self.streamer.nav_world().stats(),
                                );
                            });

                        egui::CollapsingHeader::new("Camera")
                            .default_open(false)
                            .show(ui, |ui| {
                                let mut fly = self.input_mode == InputMode::Fly;
                                if ui.checkbox(&mut fly, "Free-fly camera (V)").changed() {
                                    input_mode_toggled = true;
                                }
                                ui.add(
                                    egui::DragValue::new(&mut self.camera_controller.speed)
                                        .speed(1)
                                        .prefix("Camera Speed: "),
                                );
                            });

                        egui::CollapsingHeader::new("Environment")
                            .default_open(false)
                            .show(ui, |ui| {
                                let mut clock_edits = Vec::new();
                                time_panel(
                                    ui,
                                    self.sim.world_clock(),
                                    self.lighting.sky_moment(),
                                    self.night_sky.as_ref().map(NightSky::asset_status),
                                    &mut clock_edits,
                                );
                                for edit in clock_edits {
                                    self.sim.apply(SimCommand::SetWorldClock(edit));
                                }
                                egui::CollapsingHeader::new("Weather cycle")
                                    .default_open(true)
                                    .show(ui, |ui| {
                                        let view = self.weather.view(self.sim.weather_snapshot());
                                        let mut weather_edits = Vec::new();
                                        weather_panel(
                                            ui,
                                            &mut self.weather_panel,
                                            view.as_ref(),
                                            self.rain.asset_status(),
                                            &mut weather_edits,
                                        );
                                        for edit in weather_edits {
                                            self.sim.apply(SimCommand::SetWeather(edit));
                                        }
                                    });
                            });

                        egui::CollapsingHeader::new("Quests")
                            .default_open(false)
                            .show(ui, |ui| {
                                let mut commands = Vec::new();
                                quest_panel(ui, &mut self.quest_panel, &self.sim, &mut commands);
                                self.quest_panel.run(&mut self.sim, commands);
                            });

                        egui::CollapsingHeader::new("Lighting")
                            .default_open(false)
                            .show(ui, |ui| {
                                lighting_panel(ui, &mut self.lighting);
                                local_lights_panel(
                                    ui,
                                    &mut self.lighting.local_lights,
                                    self.local_lights.counters(),
                                    self.placed_lights.live_count(),
                                );
                                lamp_shadows_panel(
                                    ui,
                                    &mut self.lighting.lamp_shadows,
                                    &self.lamp_shadow_cache.stats,
                                    self.lamp_atlas_preview,
                                );
                            });

                        egui::CollapsingHeader::new("Water")
                            .default_open(false)
                            .show(ui, |ui| {
                                water_panel(ui, self.water_stage.settings_mut());
                            });

                        egui::CollapsingHeader::new("Grass")
                            .default_open(false)
                            .show(ui, |ui| {
                                let residency = self.grass.residency();
                                grass_panel(
                                    ui,
                                    &GrassPanelState {
                                        available: self.grass.available(),
                                        stats: self.grass.stats(),
                                        residency,
                                        fade_limits: self.grass.fade_limits(),
                                    },
                                    self.grass.controls_mut(),
                                );
                            });

                        characters_section(
                            ui,
                            &mut self.anim_panel,
                            &mut self.characters,
                            &self.sim,
                            &self.camera,
                        );
                    });
                },
            );
        }

        drop(egui_span);
        if input_mode_toggled {
            self.toggle_input_mode();
        }
        if let Some(request) = preview_request {
            self.open_requested_loading_screen(&request);
        }
        if !memory_section_open {
            // Drop the cached report so a reopened header refreshes at once
            // instead of showing a stale reading.
            self.vram_text.clear();
        }
        self.memory_section_open = memory_section_open;
        let frame_capture = self.begin_frame_capture(&mut encoder, &output.texture);
        let shot_capture = self.begin_shot_capture(&mut encoder, &output.texture);
        self.texture_feedback.encode_readback(
            &mut encoder,
            Instant::now(),
            self.texture_residency.recycle_epoch(),
        );
        self.gpu_profiler.end_frame(&mut encoder);

        // Split so the profile shows whether command validation/encoding
        // (`finish`) or staging flush + resource tracking (`submit`) dominates.
        let command_buffer = {
            let _span = tracing::info_span!("encoder_finish").entered();
            encoder.finish()
        };
        {
            let _span = tracing::info_span!("submit").entered();
            self.queue.submit(std::iter::once(command_buffer));
        }
        self.finish_frame_capture(frame_capture);
        self.finish_shot_capture(shot_capture);
        let post_submit_span = tracing::info_span!("post_submit").entered();
        self.cull_stats.post_submit();
        self.texture_feedback.post_submit();
        self.post.post_submit();
        self.shadow_renderer.post_submit();
        self.local_lights.post_submit();
        self.gpu_profiler.post_submit();
        drop(post_submit_span);
        if let Some(perf_log) = self.perf_log.as_mut().filter(|log| log.is_due()) {
            let _span = tracing::info_span!("perf_log").entered();
            perf_log.emit_if_due(&PerfFrame {
                fps: self.fps_utils.fps(),
                profiler: &self.gpu_profiler,
                lights_loaded: self.placed_lights.live_count(),
                local_lights: *self.local_lights.counters(),
                shadow_draws: self.shadow_renderer.draw_stats(),
                cascade_refreshes: self.lighting.shadows.cascade_refreshes(),
                lamp_shadows: &self.lamp_shadow_cache.stats,
                exposure: self.lighting.exposure.readout,
                textures: {
                    let mut textures = self.texture_residency.stats;
                    textures.live_slots = self.texture_array.live_slots();
                    textures.feedback_age_ms = self.texture_feedback.age_ms();
                    textures
                },
                world_draws: self.cull_stats.latest.objects_total()
                    + self.cull_stats.latest.terrain,
                object_slots: self.object_instances.dispatch_count(),
                object_live: self.object_instances.live_count(),
                grass: self.grass.stats(),
                navmesh: self.streamer.nav_world().stats(),
                device: &self.device,
            });
        }
        // The pyramid now holds this frame's depth: next frame may occlusion-cull.
        self.hiz_valid = !skip.skips(DebugPass::Hiz);
        {
            let _span = tracing::info_span!("present").entered();
            self.queue.present(output);
        }

        self.limit_frame_rate(frame_start);

        Ok(())
    }

    /// Build the GPU-resource bundle the streamer needs (with a fresh per-frame
    /// upload budget) and run `f` against it. A closure rather than a returned
    /// `StreamTargets` because the bundle borrows many `self` fields mutably
    /// while the streamer is borrowed mutably alongside it — the borrow checker
    /// permits that only as disjoint field borrows within one body, which a
    /// returned struct cannot express. Both streaming entry points (the
    /// worldspace switch and the per-frame update) route through here so the
    /// bundle is constructed in exactly one place.
    fn with_stream_targets<R>(
        &mut self,
        asset_server: &mut AssetServer,
        f: impl FnOnce(&mut WorldStreamer, &mut StreamTargets) -> R,
    ) -> R {
        self.with_stream_targets_and_objects(asset_server, |streamer, targets, _| {
            f(streamer, targets)
        })
    }

    /// [`Self::with_stream_targets`], with the animated objects lent beside the bundle.
    fn with_stream_targets_and_objects<R>(
        &mut self,
        asset_server: &mut AssetServer,
        f: impl FnOnce(&mut WorldStreamer, &mut StreamTargets, &AnimatedObjects) -> R,
    ) -> R {
        let limit = self.streamer.upload_budget_limit();
        let mut targets = StreamTargets {
            object_instances: &mut self.object_instances,
            placed_lights: &mut self.placed_lights,
            terrain_instances: &mut self.terrain_instances,
            object_mega: &mut self.object_mega,
            terrain_mega: &mut self.terrain_mega,
            texture_array: &mut self.texture_array,
            residency: &mut self.texture_residency,
            splatmaps: &mut self.splatmaps,
            material_registry: &mut self.material_registry,
            cube_array: &mut self.cube_array,
            grass: &mut self.grass,
            asset_server,
            device: &self.device,
            queue: &self.queue,
            upload_budget: UploadBudget::new(limit),
        };
        f(&mut self.streamer, &mut targets, &self.animated_objects)
    }

    /// Feeds the reveal texture check this frame's draws, now that the material bind group is
    /// final for the frame, and logs its report once a fade ends.
    fn check_reveal_textures(&mut self) {
        let fading = self.flow.phase() == Phase::Revealing;
        let mut check = std::mem::take(&mut self.reveal_texture_check);
        let report = check.frame(fading, || self.draws_with_unready_textures());
        self.reveal_texture_check = check;
        match report {
            Some(report) if report.is_clean() => tracing::info!("REVEAL_TEXTURE_CHECK {report}"),
            Some(report) => tracing::warn!(
                "REVEAL_TEXTURE_CHECK {report}: the fade showed meshes whose textures were not ready"
            ),
            None => {}
        }
    }

    fn draws_with_unready_textures(&self) -> Vec<Draw> {
        let residency = &self.texture_residency;
        let array = &self.texture_array;
        let mut draws =
            self.streamer
                .drawn_cells_with_unready_textures(residency, array, &self.grass);
        draws.extend(
            self.characters
                .characters()
                .iter()
                .filter(|character| !character.is_faulted())
                .filter(|character| {
                    character
                        .rig()
                        .meshes
                        .iter()
                        .flat_map(GpuSkinnedMesh::texture_refs)
                        .any(|handle| {
                            TextureReadiness::of_handle(residency, array, handle)
                                != TextureReadiness::Ready
                        })
                })
                .map(|character| Draw::Skinned(character.rig().name.clone())),
        );
        draws
    }

    /// Finish a streamer teardown+load (worldspace switch or interior enter):
    /// apply the queued `RemoveCellColliders` and fold the broad phase BEFORE
    /// teleporting, then move the camera and request the player spawn at
    /// `start`. The remove-before-teleport order is load-bearing — otherwise the
    /// spawn's ground-snap can latch onto the old content's still-resident
    /// terrain at a grid that numerically aliases the new start.
    fn apply_stream_teleport(&mut self, start: Vec3) {
        stream_settle::apply_teardown(&mut self.sim, self.streamer.take_sim_commands());
        self.walk_in.rearm();
        self.hud.forget_quick_loot_placement();
        self.camera.eye = start;
        self.sim.apply(SimCommand::SpawnPlayer { pos: start });
    }

    /// Prepares the effect stage's draws for the frame `update` computed. A translated effect
    /// shader missing from the install is fatal, and so is a failed background validation of the
    /// effect shaders; draws that merely lack a texture or a compiled pipeline are skipped by
    /// the stage.
    fn prepare_effects(&mut self) -> anyhow::Result<()> {
        Self::check_effect_validation()?;
        let Some(frame) = self.latest_frame else {
            return Ok(());
        };
        let streamer = &self.streamer;
        let light_anim = &self.light_anim;
        let elapsed_seconds = self.world_seconds;
        let result = self.effect_stage.prepare(
            &EffectFrameInputs {
                frame: &frame,
                near_plane: self.camera.znear,
                elapsed_seconds,
            },
            &mut self.cube_array,
            |visit| streamer.for_each_effect_instance(visit),
            |lights| {
                streamer.for_each_placed_light(|key, light| {
                    lights.push(light_anim.pickable(key, light));
                });
            },
        );
        self.refraction_stage.prepare(
            &RefractionFrameInputs {
                frame: &frame,
                near_plane: self.camera.znear,
                elapsed_seconds,
            },
            |visit| streamer.for_each_refraction_instance(visit),
        );
        result.map_err(anyhow::Error::from)
    }

    /// Fails with the validation error once the background validation of the effect shader
    /// family has finished and found a module the GPU compiler would reject.
    fn check_effect_validation() -> anyhow::Result<()> {
        match shaders::startup::effect_validation().and_then(EffectValidation::failure) {
            Some(error) => Err(anyhow::anyhow!("effect shader validation failed: {error}")),
            None => Ok(()),
        }
    }

    /// Animates the model-driven lights and runs the addon and placed-model particle systems.
    fn update_fire_effects(&mut self, dt: f32) {
        let elapsed = self.world_seconds;
        self.light_anim.update(
            &self.streamer,
            elapsed,
            self.camera.eye,
            &self.placed_lights,
            &self.queue,
        );
        self.addon_fx.sync(&self.streamer, self.camera.eye);
        self.addon_fx.update(dt, self.camera.eye);
        let camera = CameraBasis::from_camera_to_world(self.camera.view_matrix().inverse());
        let planes = frustum::clip_planes(&self.cached_vp);
        self.addon_fx
            .submit(&camera, &planes, &mut self.effect_stage);
    }

    /// Register newly streamed animated objects, advance the playing clips and
    /// aim their kinematic bodies for this frame's physics step. Does nothing
    /// (no allocation, no sim command) while no clip plays. Clips follow the world's
    /// time `world_dt` capped like the player's animation, except the lids the container screen
    /// set moving, which follow the frame's own time `frame_dt` until their clip ends (see
    /// [`container_menu::LidClock`]).
    fn tick_animated_objects(&mut self, world_dt: f32, frame_dt: f32) {
        let container_menu = &mut self.container_menu;
        script_link::advance_animated_objects(
            self.streamer.take_animated_events(),
            &mut self.sim,
            &mut self.animated_objects,
            &mut self.scripts,
            &mut self.auto_anim,
            self.flow.world_revealed(),
            FrameTimes {
                world: world_dt,
                frame: frame_dt,
            },
            |animated_objects, times| container_menu.advance_clips(animated_objects, times),
        );
    }

    /// Poses the skinned ragdolls from the sim and swaps their static rows out.
    fn update_ragdolls(&mut self, asset_server: &mut AssetServer) {
        let events = self.streamer.take_ragdoll_events();
        let row_ops = self.ragdoll_objects.update(
            events,
            &mut self.sim,
            &mut self.characters,
            &mut CharacterGpuContext {
                device: &self.device,
                queue: &self.queue,
                texture_array: &mut self.texture_array,
                residency: &mut self.texture_residency,
                material_registry: &mut self.material_registry,
                cube_array: &mut self.cube_array,
            },
        );
        if !row_ops.is_empty() {
            self.with_stream_targets(asset_server, |streamer, targets| {
                streamer.apply_animated_poses(&row_ops, targets);
            });
        }
    }

    /// Write the poses `tick_animated_objects` produced into the instance rows.
    /// Runs after the streamer update so a repack already ran.
    fn write_animated_rows(&mut self, asset_server: &mut AssetServer) {
        if !self.animated_objects.has_updates() {
            return;
        }
        self.with_stream_targets_and_objects(asset_server, |streamer, targets, objects| {
            streamer.apply_animated_poses(&objects.poses(), targets);
        });
    }

    fn play_footsteps(&mut self) -> Result<(), AudioError> {
        let events = self.sim.drain_footsteps();
        if self.input_mode == InputMode::Fly {
            return Ok(());
        }
        let Some(audio) = &mut self.audio else {
            return Ok(());
        };
        let worldspace =
            (!self.streamer.in_interior()).then_some(self.streamer.worldspace.as_str());
        for event in events {
            let material = self
                .foot_surface
                .material_hash(worldspace, event.surface)
                .map_err(AudioError::FootSurface)?;
            audio.play_footstep(event, material)?;
        }
        Ok(())
    }

    /// Runs the `OPENFO4_QUESTS` commands that are due this frame.
    fn tick_quest_debug(&mut self, dt: f32, world_shown: bool) {
        quest_debug::tick_quest_debug_runner(
            &mut self.quest_debug,
            &mut self.sim,
            &self.scripts,
            dt,
            world_shown,
        );
    }

    /// The only reader of the quest notice queue: `update` drains it once per frame, before the
    /// menu return and so also while a menu is open, and calls this with the whole batch in
    /// production order. Every consumer of quest notices (the HUD lines, later sound) is one call
    /// in this body that takes the same `notices` slice; none drains the queue itself, so none
    /// can use up or reorder what another reads. A consumer decides itself when to show or play a
    /// notice (the HUD feedback holds its lines while the world is hidden). Called every frame,
    /// also with no notices. `world_shown` is whether the player can see the world this frame.
    fn dispatch_quest_notices(&mut self, notices: &[QuestNotice], world_shown: bool) {
        let hud = &mut self.hud;
        self.quest_feedback.dispatch(
            notices,
            &self.sim,
            world_shown,
            |line| hud.show_message(line),
            self.audio.as_mut(),
        );
    }

    fn play_animation_sounds(&mut self) -> Result<(), AudioError> {
        let sounds = self.sim.drain_player_sounds();
        play_player_sounds(
            &sounds,
            self.input_mode != InputMode::Fly,
            self.audio.as_mut(),
        )
    }

    /// Starts or stops the menu video with the menu and uploads the newest frame. A video that
    /// fails is given up for the run and the menu stays black; the game goes on.
    fn sync_menu_video(&mut self) {
        if let Err(error) = self.try_sync_menu_video() {
            self.menu_video.abandon(&error);
            self.menu.clear_video();
        }
    }

    fn try_sync_menu_video(&mut self) -> Result<(), VideoError> {
        let command = self.menu_video.update(self.flow.phase().shows_menu())?;
        if command == Some(VideoCommand::Stop) {
            self.menu.clear_video();
        }
        if let Some(frame) = self.menu_video.take_frame() {
            self.menu.upload_video(&self.device, &self.queue, &frame);
        }
        Ok(())
    }

    fn sync_audio(&mut self, dt: f32) -> Result<(), AudioError> {
        self.play_footsteps()?;
        self.play_animation_sounds()?;
        if !self.flow.phase().in_world() {
            self.scripts.sounds_cut();
        }
        if self.audio.is_none() {
            return Ok(());
        }
        let phase = self.flow.phase();
        let dt = Duration::from_secs_f32(dt.max(0.0));
        let place = (!phase.shows_menu() && self.music_poll.due(dt))
            .then(|| self.streamer.music_place(self.camera.eye));
        let weather = (!phase.shows_menu())
            .then(|| {
                self.weather
                    .audio_input(self.sim.weather_snapshot(), !self.streamer.in_interior())
            })
            .flatten();
        let frame = AudioFrame {
            phase,
            dt,
            time: {
                let clock = self.sim.world_clock();
                GameTime::new(clock.hour(), clock.days_passed())
            },
            place,
            weather,
            listener: Some(crate::bethesda_space::position_from_engine(self.camera.eye)),
            menu_open: voice_lines::audio_menu_open(phase, self.pipboy_open()),
        };
        match &mut self.audio {
            Some(audio) => audio.sync(frame),
            None => Ok(()),
        }
    }

    pub fn record_perf_frame(&mut self, update: std::time::Duration, render: std::time::Duration) {
        if let Some(perf_log) = &mut self.perf_log {
            perf_log.record_frame(update, render);
        }
    }

    #[tracing::instrument(skip_all, name = "update")]
    pub fn update(
        &mut self,
        asset_server: &mut AssetServer,
        scripts: Option<&mut crate::papyrus::ScriptVm>,
    ) -> Result<(), FatalRuntimeError> {
        self.device_loss.check()?;
        let frame_start = Instant::now();
        self.fps_utils.tick();
        let dt = self.replay_frame(self.fps_utils.dt().unwrap_or(0.0));
        self.flow.tick(dt);
        self.sync_menu_video();
        if let Some(runner) = new_game::begin_when_ready(
            &mut self.new_game_pending,
            &mut self.scripts,
            scripts.as_deref(),
            &mut self.sim,
        ) {
            self.start_arming.begin(runner.leading_unrun());
            self.quest_debug = Some(runner);
        }
        let world_shown = self.world_is_shown();
        self.tick_quest_debug(dt, world_shown);
        // Drained every frame, also in the menu, so the queue stays short.
        let quest_notices = self.sim.drain_quest_notices();
        self.dispatch_quest_notices(&quest_notices, world_shown);
        // Nothing is loaded and nothing simulates until the player picks a spawn.
        if self.flow.phase().shows_menu() {
            self.drive_pipboy_capture(dt);
            self.streamer.suspend_frame_meter();
            self.sync_audio(dt)?;
            let frame = voice_lines::line_frame(
                self.flow.phase(),
                self.scripts.is_released(),
                self.pipboy_open(),
                0.0,
            );
            voice_lines::drive_line_frame(
                self.scripts.line_waits_mut(),
                frame,
                self.voice_data.as_ref(),
                self.audio.as_mut(),
                self.sound_timing
                    .as_mut()
                    .map(script_link::SoundTiming::resolver_mut),
                &mut self.line_failure_log,
            );
            return Ok(());
        }

        self.apply_pipboy_env();
        self.drive_pipboy_capture(dt);
        let open_menu = self.sim.open_menu();
        let menu_open = open_menu.is_some();
        self.sync_menu_session();
        // The world stands still behind a pausing menu: render-side clocks get no time.
        let world_dt = self.sim.world_dt(dt);
        self.world_seconds += world_dt;
        self.sim.advance_world_clock(ClockFrame {
            in_game: self.flow.phase() == Phase::InGame,
            world_dt,
        });
        // The audio reads the strikes of the step the clock has just taken.
        self.sync_audio(dt)?;

        // Apply a debug-UI worldspace selection before anything reads the
        // camera this frame: the streamer tears the old content down and reports
        // the new start. The input-mode block below recomputes camera.target
        // from the controller, so only eye is set here (in apply_stream_teleport).
        if let Some(ws) =
            self.take_pending_transition(|state| &mut state.pending_worldspace, "worldspace pick")
        {
            // Re-picking the current worldspace is a no-op — unless we're in an
            // interior, where it is the way back out and must reload.
            if ws != self.streamer.worldspace || self.streamer.in_interior() {
                let leaving_interior = self.streamer.in_interior();
                // Start cell was resolved at boot (no DB query on this frame).
                let start_cell = self
                    .worldspaces
                    .iter()
                    .find(|w| w.form_key == ws)
                    .map_or((0, 0), |w| w.start_cell);
                let plan = self.plan_transition(Destination::picked(
                    crate::loading_screen::Place::Exterior {
                        worldspace: ws.clone(),
                    },
                    "",
                    start_cell,
                ));
                let start = self.with_stream_targets(asset_server, |streamer, targets| {
                    streamer.switch_worldspace(&ws, start_cell, targets)
                });
                self.begin_transition(&plan);
                if leaving_interior {
                    // Restore terrain-gated walking for the worldspace spawn.
                    self.sim.apply(SimCommand::SetInteriorMode(false));
                    self.input_mode = InputMode::Walk;
                }
                self.apply_stream_teleport(start);
            }
        }

        // Apply a debug-UI interior selection: drop the worldspace cells and
        // load the single interior cell as a walkable unit (sim interior mode on
        // so the player grounds on its object-mesh floors).
        if let Some(fk) =
            self.take_pending_transition(|state| &mut state.pending_interior, "interior pick")
        {
            // Copy out grid + start (Copy) so the &self.interiors borrow ends
            // before with_stream_targets takes &mut self.
            let target = self
                .interiors
                .iter()
                .find(|i| i.form_key == fk)
                .map(|i| (i.grid, i.start_pos, i.north_rotation_degrees));
            if let Some((grid, start_pos, north_rotation_degrees)) = target {
                let plan = self.plan_transition(Destination::picked(
                    crate::loading_screen::Place::Interior,
                    &fk,
                    grid,
                ));
                let start = self.with_stream_targets(asset_server, |streamer, targets| {
                    streamer.enter_interior(&fk, grid, start_pos, targets)
                })?;
                self.begin_transition(&plan);
                self.sim.apply(SimCommand::SetInteriorMode(true));
                self.sim.apply(SimCommand::SetInteriorNorthRotation {
                    degrees: north_rotation_degrees,
                });
                self.input_mode = InputMode::Walk;
                self.apply_stream_teleport(start);
            } else {
                tracing::warn!("interior {fk} not in dropdown list; ignoring");
            }
        }

        self.drive_auto_activate(dt);

        self.tick_walk_in_hook();

        // Not while a load covers the world, so a place the load passes through reports nothing.
        if world_shown {
            self.sim
                .observe_player_place(&self.streamer.player_place(self.camera.eye));
        }

        // Before a teleport tears the world down, so a dropped item lands in the world the
        // player dropped it in.
        self.drain_inventory_events()?;
        self.play_queued_sounds()?;

        // Apply a load-door activation (E): the same teardown + teleport path as
        // the debug pickers, but the arrival position, grid and facing all come
        // from the door's XTEL. `switch_worldspace`'s returned default start is
        // intentionally discarded — we always arrive at the door's destination.
        if let Some(t) =
            self.take_pending_transition(|state| &mut state.pending_teleport, "load door teleport")
        {
            let plan = self.plan_transition(t.destination());
            self.with_stream_targets(asset_server, |streamer, targets| {
                if t.is_interior {
                    streamer
                        .enter_interior(&t.cell_form_key, t.grid, t.start_pos, targets)
                        .map(drop)
                } else {
                    streamer.switch_worldspace(&t.worldspace, t.grid, targets);
                    Ok(())
                }
            })?;
            self.begin_transition(&plan);
            self.sim.apply(SimCommand::SetInteriorMode(t.is_interior));
            self.sim.apply(SimCommand::SetInteriorNorthRotation {
                degrees: self.interior_north_rotation_degrees(&t),
            });
            self.input_mode = InputMode::Walk;
            if let Some(yaw) = t.yaw {
                self.camera_controller.set_look(yaw, 0.0);
            }
            self.apply_stream_teleport(t.start_pos);
            // Keep the debug picker in sync with where we now are. Crucially, the
            // Worldspace dropdown auto-arms `pending_worldspace` while `in_interior`
            // (its "flip to exit" affordance); leaving world_mode on Worldspace
            // after entering an interior would bounce the player straight back out.
            self.world_mode = if t.is_interior {
                DebugWorldMode::Interior
            } else {
                DebugWorldMode::Worldspace
            };
        }

        self.begin_unstarted_initial_load();
        self.sync_load_screen(dt);

        self.tick_animated_objects(world_dt, dt);
        self.tick_scripts(scripts, world_dt);
        let frame = voice_lines::line_frame(
            self.flow.phase(),
            self.scripts.is_released(),
            self.pipboy_open(),
            world_dt,
        );
        voice_lines::drive_line_frame(
            self.scripts.line_waits_mut(),
            frame,
            self.voice_data.as_ref(),
            self.audio.as_mut(),
            self.sound_timing
                .as_mut()
                .map(script_link::SoundTiming::resolver_mut),
            &mut self.line_failure_log,
        );
        self.container_menu.advance(dt);

        let sim_tick_span = tracing::info_span!("sim_tick").entered();
        if self.freeze_camera {
            self.input_mode = InputMode::Fly;
        }
        pipboy_key::follow(
            self,
            PipboyKeyInput::Frame(Duration::from_secs_f32(dt.max(0.0))),
        );
        if !self.carry_controls_live() {
            self.release_carry_input();
        }
        match self.input_mode {
            InputMode::Fly => {
                if self.freeze_camera {
                    self.camera.target = self.camera.eye + self.camera_controller.forward();
                } else {
                    self.camera_controller.update_camera(&mut self.camera, dt);
                }
                // Keep dynamic clutter simulating around the free camera. No movement
                // so stale held keys don't drift the parked player (it is
                // teleported back to the camera on the fly->walk handoff anyway); the
                // view still goes in, for the compass and the Pip-Boy arrow.
                self.sim
                    .apply(SimCommand::SetPlayerInput(PlayerInput::looking(
                        self.camera_controller.yaw(),
                        self.camera_controller.pitch(),
                    )));
                self.sim.tick(dt);
            }
            InputMode::Walk => {
                self.sim
                    .apply(SimCommand::SetPlayerInput(self.player_input()));
                // Before the tick, after this frame's key events, with this frame's view: the
                // frame counts towards E's hold at its start.
                self.advance_carry_input(frame_start);
                self.sim.tick(dt);
                self.sample_walk_in(menu_open, dt);
                // Until the player has spawned onto the ground the camera
                // holds its last position (initial load, teleports).
                if let Some(eye) = self.sim.player_eye() {
                    self.camera.eye = eye;
                }
                self.camera.target = self.camera.eye + self.camera_controller.forward();
            }
        }

        drop(sim_tick_span);
        let look = (self.input_mode == InputMode::Walk)
            .then(|| (self.camera_controller.yaw(), self.camera_controller.pitch()));
        let followed = self.first_person.sync(
            &mut self.characters,
            &mut self.sim,
            &mut CharacterGpuContext {
                device: &self.device,
                queue: &self.queue,
                texture_array: &mut self.texture_array,
                residency: &mut self.texture_residency,
                material_registry: &mut self.material_registry,
                cube_array: &mut self.cube_array,
            },
            look,
        );
        self.advance_fov_adjust(dt);
        self.follow_pipboy_wrist(followed);
        self.follow_carry_outcome();
        self.trace_frame_diagnostics(dt, world_dt);
        // After the camera follows the player: placement needs this frame's eye and look direction.
        self.auto_characters.tick(
            || self.sim.player_eye().is_some(),
            &mut self.characters,
            &self.sim,
            &self.camera,
        );
        let hud_span = tracing::info_span!("hud").entered();
        // Build the HUD overlay for this frame. The crosshair state is selected
        // here (render-side): door-aim depends on the camera, which the sim does
        // not own — the sim only supplies the Standard spread radius.
        let aimed_hit = self.aimed_hit();
        let aimed_ref = aimed_hit.as_ref().and_then(|hit| hit.ref_id.clone());
        let aim = self.aim_target_of(aimed_ref.as_deref());
        if tracing::enabled!(target: aim_log::AIM_TRACE_TARGET, tracing::Level::TRACE)
            && let Some(line) = self.aim_trace.observe(aimed_hit.as_ref(), aim)
        {
            tracing::trace!(target: aim_log::AIM_TRACE_TARGET, "{line}");
        }
        self.aimed_interactible = aim.is_interactible();
        let entrance = self.entrance_near_player(menu_open);
        self.sync_aimed_container(aim);
        let ordinary = match aim {
            AimTarget::Item { entity, .. } => self.item_prompt_of(entity),
            AimTarget::Container(entity) => self.locked_container_prompt_of(entity),
            _ => {
                self.prompt_cache.clear();
                self.door_prompts.prompt_for(
                    aimed_ref
                        .as_deref()
                        .filter(|ref_id| self.scripts.shows_prompt(ref_id)),
                    |ref_id| self.teleports.contains_key(ref_id),
                    |ref_id| self.animated_objects.door(refr_entity_id(ref_id)),
                )
            }
        };
        let aim_hud = aim_hud(self.aimed_interactible, ordinary, entrance.as_ref());
        // The quick-loot list stands in for every rollover prompt while it shows.
        let quick_loot = self.sim.quick_loot();
        let aimed_hud = hud::AimedHud {
            prompt: aim_hud.prompt.as_ref().filter(|_| quick_loot.is_none()),
            quick_loot,
        };
        let mut hud_snapshot = self.sim.hud_snapshot();
        hud_snapshot.visible = self.hud_shown(&hud_snapshot);
        match open_menu {
            // Assumption, unmeasured, pending vanilla capture: over the container screen the HUD
            // holds what it holds over the Pip-Boy.
            Some(Menu::PipBoy | Menu::Container) => {
                self.hud.update_over_pipboy(
                    &hud_snapshot,
                    dt,
                    self.config.width,
                    self.config.height,
                )?;
            }
            None => self.hud.update(
                &hud_snapshot,
                aim_hud.activate,
                aimed_hud,
                world_dt,
                dt,
                self.config.width,
                self.config.height,
            )?,
        }

        drop(hud_span);
        let lighting_frame_span = tracing::info_span!("lighting_frame").entered();
        self.lighting.sync_environment(
            self.streamer.current_interior(),
            self.interior_lighting.as_ref(),
        );
        self.sync_weather(world_dt);
        let mut water_entries = Vec::new();
        if self.water_stage.wants_water_entries() {
            self.sim.drain_water_entries(&mut water_entries);
        }
        let wading_player = matches!(self.input_mode, InputMode::Walk)
            .then(|| self.sim.player_body())
            .flatten();
        self.rain.sync(
            &RainFrame {
                weather: &self.weather,
                water: &self.water_stage,
                controls: self.weather_panel.rain,
                tint: self.lighting.horizon_radiance(),
                indoors: self.streamer.in_interior(),
                world_dt,
                origin: wading_player.map_or(self.camera.eye, |body| body.feet),
            },
            &mut water_entries,
        );
        self.water_stage.update_displacement(
            &self.queue,
            world_dt,
            self.camera.eye,
            wading_player,
            &water_entries,
        );
        self.water_stage
            .set_camera_surroundings(match self.streamer.current_interior() {
                Some(_) => Surroundings::Interior {
                    clip_distance: self
                        .lighting
                        .interior_clip_distance()
                        .map(|distance| distance * crate::bethesda_space::UNITS_FROM_ENGINE),
                },
                None => Surroundings::Exterior,
            });
        let water_scope = match self.streamer.current_interior() {
            Some(cell) => WaterScope::Interior(cell),
            None => WaterScope::Exterior(&self.streamer.worldspace),
        };
        self.water_stage.collect(
            &self.camera,
            water_scope,
            |visit| self.streamer.for_each_placed_water(visit),
            |visit| self.streamer.for_each_loaded_cell(visit),
        );
        let rendered_cascades = self.shadow_renderer.take_rendered_cascades();
        let mut shadow_cascades = self
            .lighting
            .shadow_cascades(&self.camera, rendered_cascades);
        let frame_uniform = self.lighting.frame_uniform(&FrameInputs {
            camera: &self.camera,
            cascades: shadow_cascades.as_ref(),
            viewport: UVec2::new(self.config.width, self.config.height),
            max_anisotropy: self.max_anisotropy,
            texture_feedback: self
                .texture_feedback
                .frame_params(self.texture_residency.policy().global_skip),
            elapsed_seconds: self.world_seconds,
            camera_water: self.water_stage.camera_water(),
        });
        self.cached_vp = frame_uniform.view_proj;
        self.latest_frame = Some(frame_uniform);
        self.water_stage
            .set_debug_output(&self.device, self.lighting.debug_view.water_output());
        self.water_stage.prepare(
            &self.device,
            &self.queue,
            &frame_uniform,
            if self.streamer.in_interior() {
                WaterSetting::Interior
            } else {
                WaterSetting::Exterior {
                    water_multiplier: self
                        .lighting
                        .exterior_weather()
                        .map(|weather| weather.water_multiplier),
                }
            },
        );
        drop(lighting_frame_span);
        let gpu_poll_span = tracing::info_span!("gpu_poll").entered();
        escalate_device_loss(self.cull_stats.poll(&self.device, &self.device_loss))?;
        let mip_view_shown = self.lighting.debug_view.is_mip_view();
        escalate_device_loss(self.texture_feedback.poll(
            &self.device,
            &self.device_loss,
            &mut self.texture_residency,
            &mut self.texture_array,
            mip_view_shown,
        ))?;
        if mip_view_shown {
            self.texture_array.upload_slot_mips(&self.queue);
        }
        escalate_device_loss(self.gpu_profiler.poll(&self.device, &self.device_loss))?;
        match self.post.poll_exposure(&self.device, &self.device_loss) {
            Ok(Some(readout)) => self.lighting.exposure.readout = readout,
            Ok(None) => {}
            Err(error) => escalate_device_loss(Err(error))?,
        }
        escalate_device_loss(self.local_lights.poll(&self.device, &self.device_loss))?;
        drop(gpu_poll_span);
        // The resident potential must bound every bucket's actual draw count.
        // The readback is a few frames stale, but capacities only ever grow, so
        // a past count was produced under an equal-or-smaller cap — a clean
        // check. Trips loudly if the CPU routing mirror ever drifts from the
        // shader (the shader's arrayLength guard is the production fail-safe).
        #[cfg(debug_assertions)]
        for bucket in 0..gpu_driven::DRAW_BUCKET_COUNT {
            debug_assert!(
                self.cull_stats.latest.object_buckets[bucket]
                    <= self.object_indirect.capacity(bucket),
                "bucket {bucket} drew {} > capacity {} — per-bucket potential bound violated",
                self.cull_stats.latest.object_buckets[bucket],
                self.object_indirect.capacity(bucket),
            );
        }
        let frame_uniform_write_span = tracing::info_span!("frame_uniform_write").entered();
        self.frame_binding.write(&self.queue, &frame_uniform);
        let viewmodel_pose = viewmodel_view::viewmodel_pose(
            &self.camera,
            self.wrist_camera.followed.as_ref().map(|view| &view.pose),
        );
        let viewmodel_frame = viewmodel_view::viewmodel_frame_uniform(
            &frame_uniform,
            &self.camera,
            &viewmodel_pose,
            self.wrist_camera.viewmodel_vertical_fov_degrees,
        );
        self.frame_binding
            .write_viewmodel(&self.queue, &viewmodel_frame);
        let exposure = self.lighting.exposure.gpu_params(dt);
        let exposure = if self.shot_adapts_at_once() {
            exposure.adapted_at_once()
        } else {
            exposure
        };
        self.post.write_exposure_params(&self.queue, &exposure);
        self.post
            .grade_with(&self.queue, &self.lighting.tonemap.lut);

        drop(frame_uniform_write_span);
        let eye = self.camera.eye;
        self.streamer.set_screen(pipboy_frame::streaming_screen(
            beth_fov_to_vertical(self.world_fov_beth),
            self.camera.fovy,
            (self.config.width, self.config.height),
        ));
        self.streamer
            .set_player_level(self.sim.pipboy_snapshot().model.character.progression.level);
        let stream = self.with_stream_targets(asset_server, |streamer, targets| {
            streamer.update_gpu_driven(eye, targets)
        })?;
        if self.streamer.has_pending_light_writes() {
            self.with_stream_targets(asset_server, |streamer, targets| {
                streamer.apply_light_writes(targets);
            });
        }
        self.update_fire_effects(dt);

        let full_ring_complete = stream.full_ring_complete;
        let world_complete = stream.world_complete;
        if let Some(report) = &stream.spawn_complete {
            self.toast_queue.push((
                format!(
                    "{}: {:.1}s total — detail {:.1}s ({} cells), LOD {:.1}s ({} cells)",
                    spawn_report_title(self.load_screens.history.current()),
                    report.total.as_secs_f32(),
                    report.full.as_secs_f32(),
                    report.full_cells,
                    report.lod.as_secs_f32(),
                    report.lod_cells,
                ),
                ToastType::Info,
            ));
        }

        // Collider lifecycle follows the streamer's collision ring. The fold
        // into the broad phase is deferred to the next fixed tick (see
        // `flush_colliders_per_frame`). No-op (and no span) on clean frames. The load
        // readiness follows the settled colliders and is fed here, nowhere else.
        let settled = stream_settle::settle_colliders(
            &mut self.sim,
            stream.sim_commands,
            crate::sim::COLLIDER_APPLY_BUDGET,
        );
        self.feed_load_readiness(settled, full_ring_complete, world_complete);

        // Rewrite moving dynamic clutter into the instance buffer. Runs after
        // the streamer's update_gpu_driven (so any repack already ran) and after
        // the sim-command fold (so newly-promoted bodies are live). The CPU
        // mirror is updated too, so a later repack preserves the moved pose.
        let dynamic_poses_span = tracing::info_span!("dynamic_poses").entered();
        let mut dyn_poses = std::mem::take(&mut self.dynamic_poses);
        self.sim.dynamic_poses(&mut dyn_poses);
        if !dyn_poses.is_empty() {
            self.with_stream_targets(asset_server, |streamer, targets| {
                streamer.apply_dynamic_poses(&dyn_poses, targets);
            });
        }
        self.dynamic_poses = dyn_poses;
        if self.streamer.has_pending_hides() {
            self.with_stream_targets(asset_server, |streamer, targets| {
                streamer.apply_pending_hides(targets);
            });
        }
        self.write_animated_rows(asset_server);
        self.update_ragdolls(asset_server);

        drop(dynamic_poses_span);
        let characters_span = tracing::info_span!("characters").entered();
        self.characters.update(
            world_dt,
            CullViews {
                world: &self.cached_vp,
                viewmodel: &viewmodel_frame.view_proj,
            },
            &mut CharacterGpuContext {
                device: &self.device,
                queue: &self.queue,
                texture_array: &mut self.texture_array,
                residency: &mut self.texture_residency,
                material_registry: &mut self.material_registry,
                cube_array: &mut self.cube_array,
            },
        );
        FramePinnedTextures {
            characters: &self.characters,
            grass: &self.grass,
            pipboy: &self.pipboy,
        }
        .note_demand(&mut self.texture_residency);
        drop(characters_span);
        let collision_wireframe_span = tracing::info_span!("collision_wireframe").entered();
        if self.collision_wireframe {
            self.refresh_collision_wireframe();
        } else if self.collision_lines.is_allocated() {
            // Toggled off (key or checkbox): release the line buffer.
            self.collision_lines.release();
        }
        self.navmesh_overlay
            .update(&self.device, &self.queue, self.streamer.nav_world());

        drop(collision_wireframe_span);
        self.skeleton_overlay.update(
            &self.device,
            &self.queue,
            || OverlayView {
                eye: self.camera.eye,
                planes: frustum::clip_planes(&self.cached_vp),
            },
            &self.animated_objects,
            &self.characters,
            viewmodel_pose.eye,
        );
        // The object slab uploads per-cell ranges inside the streamer; here we
        // only learn whether its buffer handle moved (growth). Terrain and
        // materials keep the whole-buffer upload path (tiny).
        let buffer_uploads_span = tracing::info_span!("buffer_uploads").entered();
        let object_realloc = self.object_instances.take_reallocated();
        let placed_lights_realloc = self.placed_lights.take_reallocated();
        let terrain_realloc = self.terrain_instances.upload(&self.device, &self.queue);
        let material_realloc = self.material_registry.upload(&self.device, &self.queue);

        drop(buffer_uploads_span);
        // Resize the per-bucket indirect draw buffers to the resident per-bucket
        // potential — a hard upper bound on the draws the cull shader can append
        // to each bucket (see potential_buckets). Each bucket is sized
        // independently from its own potential, so a near-empty decal bucket no
        // longer mirrors the whole object pool; only the buckets that grew are
        // reallocated.
        let indirect_resize_span = tracing::info_span!("indirect_resize").entered();
        let object_indirect_resized =
            self.object_indirect
                .resize(&self.device, self.streamer.bucket_potential(), "object");
        if object_indirect_resized {
            let caps = self.object_indirect.capacities();
            let total_kib =
                caps.iter().map(|&c| u64::from(c)).sum::<u64>() * gpu_driven::DRAW_STRIDE / 1024;
            tracing::info!(
                "object indirect resized: live={} caps={:?} total={} KiB",
                self.object_instances.live_count(),
                caps,
                total_kib,
            );
        }
        let mut terrain_indirect_resized = false;
        let terrain_count = self.terrain_instances.len();
        if terrain_count > self.terrain_indirect.max_draws() {
            self.terrain_indirect
                .resize(&self.device, terrain_count * 2);
            terrain_indirect_resized = true;
        }

        drop(indirect_resize_span);
        // Rebuild only the bind groups whose resources actually changed; the
        // material bind group in particular holds up to 8192 texture views,
        // and beyond its creation cost every rebuilt bind group pays a
        // first-use re-track of all those views in that frame's queue.submit.
        // During streaming bursts the slot table changes on nearly every
        // integrate frame, so rebuilds are debounced: at most one per
        // `MATERIAL_BG_DEBOUNCE` while dirt accumulates. The visible artifact
        // is bounded and benign — a texture acquired into a *recycled* slot
        // samples the slot's previous texture for up to the debounce window,
        // on geometry that just streamed in at the ring edge. Two cases are
        // never debounced: a material-buffer realloc (the live bind group
        // references a dead buffer) and slot high-water growth (indexing an
        // unbound entry of a partially-bound array is UB).
        let material_bind_group_span = tracing::info_span!("material_bind_group").entered();
        self.pending_slot_changes.merge(stream.slot_changes);
        let new_alpha_slots = self.texture_array.take_new_alpha_slots();
        if self.shadow_material_bind_group.is_some() {
            self.pending_alpha_slots.extend(new_alpha_slots);
        }
        let cube_added = self.cube_array.take_changed();
        let dirt = MaterialDirt {
            slots_changed: !self.pending_slot_changes.is_empty()
                || !self.pending_alpha_slots.is_empty()
                || cube_added,
            views_unbound: self.texture_array.has_unbound_views(),
            buffer_reallocated: material_realloc,
            array_grew: self.texture_array.bind_group_len() > self.material_bg_built_len,
            views_wanted_now: self.streamer.wants_views_bound_now(),
        };
        self.material_bg_dirty |= dirt.is_dirty();
        if material_rebuild::rebuild_due(
            self.material_bg_dirty,
            dirt,
            self.material_bg_last_rebuild.elapsed(),
        ) {
            (self.material_bind_group, self.shadow_material_bind_group) =
                Self::build_material_bind_groups(
                    &self.device,
                    &self.world_pass_layout.material_bind_group_layout,
                    &self.texture_array,
                    &self.cube_array,
                    &self.material_sampler,
                    &self.terrain_sampler,
                    &self.shadow_sampler,
                    &self.material_registry.buffer,
                    &self.splatmaps.view,
                );
            self.texture_array.upload_slot_mips(&self.queue);
            self.texture_array.mark_views_bound();
            self.material_bg_dirty = false;
            self.material_bg_last_rebuild = Instant::now();
            self.material_bg_built_len = self.texture_array.bind_group_len();

            // Recycled slots showed another texture and resolved placeholders
            // showed a stand-in (white alpha) in shadows drawn before this
            // rebind; resolution swaps and releases cannot have.
            let mut changes = std::mem::take(&mut self.pending_slot_changes);
            // Shadows drawn before this rebuild sampled the stand-in for
            // these newly alpha-tested slots, exactly like a placeholder.
            changes
                .placeholder_resolved_slots
                .append(&mut self.pending_alpha_slots);
            let stats = &mut self.texture_residency.stats;
            stats.bind_group_rebuilds += 1;
            stats.slots_recycled += changes.recycled_slots.len() as u64;
            self.streamer.on_materials_rebound(
                !changes.recycled_slots.is_empty(),
                &changes.placeholder_resolved_slots,
            );
        }

        drop(material_bind_group_span);
        self.check_reveal_textures();
        let lamp_shadows_span = tracing::info_span!("lamp_shadows").entered();
        let mut shadow_invalidations = self.streamer.take_shadow_invalidations();
        self.characters
            .invalidate_shadows(&mut shadow_invalidations);
        self.lighting
            .shadows
            .note_invalidations(&shadow_invalidations, shadow_cascades.as_mut());
        if self.lighting.local_lights.enabled {
            self.streamer
                .shadow_lamp_candidates(&mut self.lamp_candidates);
        } else {
            self.lamp_candidates.clear();
            self.streamer.invalidate_lamp_candidates();
        }
        let camera_planes = frustum::clip_planes(&frame_uniform.view_proj);
        let (overflowed_lamps, lamp_regions_grew) = match self
            .shadow_renderer
            .poll_overflow(&self.device, &self.device_loss)
        {
            Ok(polled) => polled,
            Err(ReadbackError::DeviceLost(lost)) => return Err(lost.into()),
            Err(recoverable) => {
                tracing::error!("{recoverable}");
                Default::default()
            }
        };
        self.lamp_shadow_cache.redirty(&overflowed_lamps.tiles);
        let lamp_shadows = &mut self.lighting.lamp_shadows;
        let lamp_frame = self.lamp_shadow_cache.update(
            &self.lamp_candidates,
            &SelectionView {
                eye: self.camera.eye,
                planes: &camera_planes,
                light_fade: self.lighting.local_lights.fade,
                shadow_fade_end: lamp_shadows.config.fade_end,
            },
            &shadow_invalidations,
            &lamp_shadows.config,
            &mut lamp_shadows.settings,
            self.world_seconds,
            world_dt,
        );
        self.shadow_renderer
            .prepare(&self.queue, shadow_cascades.as_ref(), &lamp_frame.views);
        self.frame_binding
            .write_lamp_shadows(&self.queue, &lamp_frame.table);
        self.lamp_cull_slots = lamp_frame.cull_slots;

        drop(lamp_shadows_span);
        let rebind_buffers_span = tracing::info_span!("rebind_buffers").entered();
        let shadow_draws_resized = self.shadow_renderer.resize_draws(
            &self.device,
            caster_potentials(self.streamer.bucket_potential(), terrain_count),
        ) | lamp_regions_grew;

        self.rebind_reallocated_buffers(&BufferReallocations {
            object_instances: object_realloc,
            terrain_instances: terrain_realloc,
            object_indirect: object_indirect_resized,
            terrain_indirect: terrain_indirect_resized,
            shadow_draws: shadow_draws_resized,
            placed_lights: placed_lights_realloc,
        });
        drop(rebind_buffers_span);
        self.drive_shot()?;
        Ok(())
    }

    /// Rebuilds exactly the bind groups that reference a reallocated buffer.
    fn rebind_reallocated_buffers(&mut self, reallocated: &BufferReallocations) {
        let instances = reallocated.object_instances || reallocated.terrain_instances;
        if instances {
            self.instance_bind_group = Self::build_instance_bind_group(
                &self.device,
                &self.world_pass_layout.instance_bind_group_layout,
                &self.object_instances.buffer,
                &self.terrain_instances.buffer,
            );
        }

        if reallocated.object_instances || reallocated.object_indirect {
            self.object_cull_bg = self.object_cull.create_bind_group(
                &self.device,
                &self.object_instances.buffer,
                &self.object_indirect,
                self.hiz_pipeline.pyramid_view(),
            );
        }

        if reallocated.terrain_instances || reallocated.terrain_indirect {
            self.terrain_cull_bg = self.terrain_cull.create_bind_group(
                &self.device,
                &self.terrain_instances.buffer,
                &self.terrain_indirect,
            );
        }

        if instances || reallocated.shadow_draws {
            self.shadow_renderer.rebind(
                &self.device,
                &self.object_instances.buffer,
                &self.terrain_instances.buffer,
            );
        }

        if reallocated.placed_lights {
            self.local_lights.rebind_cull(
                &self.device,
                &self.placed_lights.buffer,
                self.hiz_pipeline.pyramid_view(),
            );
        }
    }

    pub fn is_surface_configured(&self) -> bool {
        self.is_surface_configured
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.config.width = width;
            self.config.height = height;
            self.camera.fit_viewport(width, height);

            self.surface.configure(&self.device, &self.config);
            self.is_surface_configured = true;

            self.depth_texture =
                Texture::create_depth_texture(&self.device, &self.config, "depth_texture");
            self.viewmodel_depth =
                Texture::create_depth_texture(&self.device, &self.config, "viewmodel_depth");

            self.post.resize(&self.device, width, height);
            self.pipboy.set_window_size(width, height);
            self.container_menu.set_window_size(width, height);
            self.scene_copy.resize(&self.device, width, height);
            self.skeleton_overlay
                .resize(&self.device, &self.depth_texture.view);

            self.hiz_pipeline
                .resize(&self.device, &self.depth_texture.view, width, height);

            // The pyramid was recreated: rebind it and skip occlusion until it
            // holds a rendered frame again.
            self.hiz_valid = false;
            self.object_cull_bg = self.object_cull.create_bind_group(
                &self.device,
                &self.object_instances.buffer,
                &self.object_indirect,
                self.hiz_pipeline.pyramid_view(),
            );
            self.local_lights.rebind_cull(
                &self.device,
                &self.placed_lights.buffer,
                self.hiz_pipeline.pyramid_view(),
            );
        }
    }

    /// The menu that owns the keyboard and mouse, if any.
    pub fn open_menu(&self) -> Option<Menu> {
        self.sim.open_menu()
    }

    /// Whether the Pip-Boy is up and owns the keyboard and mouse.
    /// Whether the walk keys must follow the keyboard although a menu takes it.
    pub fn menu_keeps_walk_keys_current(&self) -> bool {
        key_routes::menu_keeps_walk_keys_current(self.sim.open_menu())
    }

    pub fn pipboy_open(&self) -> bool {
        self.open_menu() == Some(Menu::PipBoy)
    }

    /// Offers a window event to `menu`, the open one; `true` when it consumed the event.
    pub fn handle_menu_event(&mut self, menu: Menu, event: &winit::event::WindowEvent) -> bool {
        match menu {
            Menu::PipBoy => self.handle_pipboy_event(event),
            Menu::Container => self.handle_container_menu_event(event),
        }
    }

    /// Lets the Pip-Boy track the cursor while it is closed, so it opens knowing the pointer.
    pub fn observe_pipboy_event(&mut self, event: &winit::event::WindowEvent) {
        self.pipboy.observe_window_event(event);
    }

    /// Offers a pointer or wheel event to the container screen; key events are left to
    /// [`Self::handle_key`], which takes them the same way from the window and from a replay.
    fn handle_container_menu_event(&mut self, event: &winit::event::WindowEvent) -> bool {
        let mut world = container_menu::ScreenWorld {
            sim: &mut self.sim,
            lids: &mut self.animated_objects,
        };
        let (consumed, feedback) = self.container_menu.handle_window_event(event, &mut world);
        self.take_container_menu_feedback(feedback);
        consumed
    }

    fn open_container_menu(&mut self) {
        let mut world = container_menu::ScreenWorld {
            sim: &mut self.sim,
            lids: &mut self.animated_objects,
        };
        let feedback = self.container_menu.open(&mut world);
        self.take_container_menu_feedback(feedback);
    }

    fn take_container_menu_feedback(&mut self, feedback: container_menu::ScreenFeedback) {
        self.queued_sounds.extend(feedback.sounds);
        for message in feedback.messages {
            self.hud.show_message(message);
        }
    }

    /// Plays the queued sound records once each. An audio error is fatal, as for item sounds.
    fn play_queued_sounds(&mut self) -> Result<(), AudioError> {
        let queued = std::mem::take(&mut self.queued_sounds);
        let Some(audio) = &mut self.audio else {
            return Ok(());
        };
        for descriptor in queued {
            audio.play_sound_once(&descriptor)?;
        }
        Ok(())
    }

    fn handle_pipboy_event(&mut self, event: &winit::event::WindowEvent) -> bool {
        let consumed = self
            .pipboy
            .handle_window_event(event, &self.sim.pipboy_snapshot());
        self.flush_pipboy_actions();
        consumed
    }

    /// Applies the Pip-Boy's actions one by one; the refusal of each goes to the HUD message list
    /// before the next action can replace it.
    fn flush_pipboy_actions(&mut self) {
        let actions = self.pipboy.take_actions();
        apply_each(
            &mut self.sim,
            actions,
            |sim, action| {
                sim.apply(SimCommand::PipBoy(action));
            },
            |sim| {
                if let Some(text) = self.refusal_messages.next_of(sim) {
                    self.hud.show_message(text);
                }
            },
        );
    }

    /// A key event of the window: whether it was Tab and the Pip-Boy key took it.
    pub fn route_tab_key(
        &mut self,
        code: KeyCode,
        is_pressed: bool,
        is_repeat: bool,
        is_synthetic: bool,
    ) -> bool {
        let event = TabEvent {
            is_pressed,
            is_repeat,
            is_synthetic,
        };
        pipboy_key::route_tab(self, code, event)
    }

    /// The developer window consumed a key event: a Tab press whose release it may take too is
    /// forgotten.
    pub fn developer_window_took_key(&mut self, code: KeyCode) {
        pipboy_key::developer_window_took(self, code);
    }

    fn open_pipboy(&mut self, key: OpenKey) {
        if !script_controls::pipboy_open_allowed(self.disabled_controls, key) {
            return;
        }
        if self.sim.ignores_pipboy_press(&PipBoyAction::Open) {
            return;
        }
        if let OpenKey::Page(page) = key {
            self.pipboy.screen_mut().show_page(page);
        }
        self.sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
    }

    /// Opens the screen named by the capture hooks once the player exists.
    fn apply_pipboy_env(&mut self) {
        if self.pipboy_env.open.is_none() || self.sim.player_eye().is_none() {
            return;
        }
        let env = std::mem::take(&mut self.pipboy_env);
        if let Some(screen) = env.open {
            self.pipboy.screen_mut().show(screen, env.select_row);
            self.sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        }
    }

    /// Drops the movement and carry keys the player holds, as if they were let go, in both camera
    /// modes, and with them the carried body. The spin buttons keep their physical state.
    fn release_held_movement(&mut self) {
        self.walk_keys.release_held();
        self.release_carry_and_fly_keys();
    }

    fn release_carry_and_fly_keys(&mut self) {
        self.release_carry_input();
        for code in FLY_CAMERA_KEYS {
            self.camera_controller.handle_key(code, false);
        }
    }

    /// Follows the open menu: opening one frees the mouse, drops the carried body, the fly
    /// camera's keys and the developer menu's keyboard focus, closing the last restores the capture
    /// the player had. The walking keys stay: the sim holds the player still until the arm is
    /// down, and the Pip-Boy's key events keep them current meanwhile (`track_walk_key`).
    fn sync_menu_session(&mut self) {
        let change = self
            .menu_session
            .sync(self.sim.open_menu(), self.mouse_capture.is_locked());
        let Some(change) = change else {
            return;
        };
        pipboy_key::follow(self, PipboyKeyInput::MenuChanged);
        match change {
            MenuChange::Opened => {
                self.mouse_capture.set_locked(false);
                self.debug_ui.release_keyboard_focus();
                self.walk_keys.release_modifier_edges();
                self.release_carry_and_fly_keys();
            }
            MenuChange::Closed { restore_capture } => {
                self.mouse_capture.set_locked(restore_capture);
            }
        }
        self.mouse_capture.apply(&self.window);
    }

    /// `is_synthetic`: the platform made the event up across a focus change.
    pub fn handle_key(
        &mut self,
        code: KeyCode,
        is_pressed: bool,
        is_repeat: bool,
        is_synthetic: bool,
    ) {
        let press = KeyPress {
            pressed: is_pressed,
            repeat: is_repeat,
        };
        if self.loading_screen_preview_open() {
            self.handle_preview_key(code, is_pressed, is_repeat);
            self.trace_key_press(code, press, &ActivateOutcome::Preview);
            return;
        }
        if !self.flow.gameplay_input_enabled() {
            self.handle_menu_key(code, is_pressed, is_repeat);
            self.trace_key_press(code, press, &ActivateOutcome::InputOff);
            return;
        }
        let pipboy_key = pipboy::input::open_key_press(code, is_pressed, is_repeat);
        match key_routes::menu_route(self.sim.open_menu(), pipboy_key) {
            Some(key_routes::MenuRoute::ContainerScreen) => {
                let event = container_menu::input::KeyEvent {
                    code,
                    pressed: is_pressed,
                    repeat: is_repeat,
                    synthetic: is_synthetic,
                };
                let mut world = container_menu::ScreenWorld {
                    sim: &mut self.sim,
                    lids: &mut self.animated_objects,
                };
                let feedback = self.container_menu.handle_key(event, &mut world);
                self.take_container_menu_feedback(feedback);
                self.trace_key_press(code, press, &ActivateOutcome::ContainerScreen);
                return;
            }
            Some(key_routes::MenuRoute::OpenPipBoy(open)) => {
                self.open_pipboy(open);
                return;
            }
            None => {}
        }
        let transfer_or_throw = key_routes::transfer_or_throw(
            self.transfer_keys.contains(&code),
            quick_loot_input::opens_transfer(
                quick_loot_input::KeyEvent {
                    pressed: is_pressed,
                    repeat: is_repeat,
                    synthetic: is_synthetic,
                },
                self.sim.carried().is_some(),
                self.quick_loot_takes_input(),
            ),
            code == KeyCode::KeyR && self.input_mode == InputMode::Walk,
        );
        if code == KeyCode::Escape && is_pressed && !is_repeat {
            self.mouse_capture.toggle();
            self.mouse_capture.apply(&self.window);
        } else if code == KeyCode::KeyF && is_pressed {
            // Hotkey twin of the debug-UI "Show FX" checkbox.
            self.show_fx = !self.show_fx;
        } else if code == KeyCode::KeyB && is_pressed {
            // Hotkey twin of the debug-UI "Decal depth bias" checkbox.
            self.decal_bias_enabled = !self.decal_bias_enabled;
        } else if code == KeyCode::KeyC && is_pressed {
            // Hotkey twin of the debug-UI "Collision wireframe" checkbox;
            // update() handles buffer build/release on the transition.
            self.collision_wireframe = !self.collision_wireframe;
        } else if code == KeyCode::KeyN && is_pressed {
            // Hotkey twin of the debug-UI "Navmesh overlay" checkbox.
            self.navmesh_overlay.enabled = !self.navmesh_overlay.enabled;
        } else if code == KeyCode::KeyV && is_pressed {
            // Hotkey twin of the debug-UI "Free-fly camera" checkbox.
            self.toggle_input_mode();
        } else if code == KeyCode::KeyE && self.input_mode == InputMode::Walk {
            // Activate the load door under the crosshair, or grab the loose body. Record intent
            // only; the teleport (streamer teardown + player move) needs `asset_server` and runs
            // in `update`, like the debug pickers.
            self.handle_activate_key(is_pressed, is_repeat, is_synthetic);
        } else if let Some(route) = transfer_or_throw {
            match route {
                key_routes::TransferOrThrow::OpenTransfer => self.open_container_menu(),
                key_routes::TransferOrThrow::Throw => {
                    self.handle_throw_key(is_pressed, is_repeat, is_synthetic);
                }
            }
        } else {
            // Both key maps stay fresh regardless of mode (same physical
            // keys, different meanings), so neither holds stale pressed
            // state across a toggle. Only the active mode's map drives.
            self.camera_controller.handle_key(code, is_pressed);
            match code {
                KeyCode::KeyW | KeyCode::KeyS | KeyCode::KeyA | KeyCode::KeyD | KeyCode::Space => {
                    self.walk_keys.follow_direction_key(code, is_pressed);
                }
                KeyCode::ShiftLeft => {
                    if is_pressed && !self.walk_keys.sprint_held {
                        if self.walk_keys.sprint_active {
                            self.walk_keys.sprint_active = false;
                        } else if self.walk_keys.forward
                            && !(self.walk_keys.backward
                                || self.walk_keys.left
                                || self.walk_keys.right)
                        {
                            self.walk_keys.sprint_active = true;
                            // Sprinting from sneak stands the player up.
                            self.walk_keys.crouch_active = false;
                        }
                    }
                    self.walk_keys.sprint_held = is_pressed;
                }
                KeyCode::ControlLeft => {
                    if is_pressed && !self.walk_keys.crouch_held {
                        self.walk_keys.crouch_active = !self.walk_keys.crouch_active;
                        // Sneaking exits sprint (sprint had cleared crouch, so
                        // this toggle always lands on crouched-not-sprinting).
                        self.walk_keys.sprint_active = false;
                    }
                    self.walk_keys.crouch_held = is_pressed;
                }
                _ => {}
            }
        }
    }

    /// Switch between the walking player and the free-fly debug camera.
    /// Fly -> walk hands the camera position to the sim, which re-snaps the
    /// capsule to the ground below it.
    fn toggle_input_mode(&mut self) {
        self.input_mode = match self.input_mode {
            InputMode::Walk => InputMode::Fly,
            InputMode::Fly => {
                self.teleport_player(self.camera.eye);
                InputMode::Walk
            }
        };
    }

    /// Rebuild the collision wireframe line buffer when stale: the collider
    /// set changed, the camera strayed from the last build point, or the
    /// radius was adjusted. Generation-triggered rebuilds are debounced —
    /// streaming bursts bump the generation every frame for seconds at a
    /// time, and tessellation + upload per frame on top of streaming load
    /// would turn the overlay into a slideshow.
    fn refresh_collision_wireframe(&mut self) {
        const GENERATION_DEBOUNCE: Duration = Duration::from_millis(300);

        // The built region is an AABB of half-extent = radius around the
        // build point; the staleness slop must stay well inside it or the
        // camera can exit the region while the cache still reads fresh.
        let rebuild_distance = (self.collision_wire_radius * 0.25).min(60.0);

        let generation = self.sim.collider_generation();
        let gen_changed = generation != self.collision_wire_gen
            && self.collision_wire_last_rebuild.elapsed() >= GENERATION_DEBOUNCE;
        let moved = self.camera.eye.distance(self.collision_wire_center) >= rebuild_distance;
        #[allow(
            clippy::float_cmp,
            reason = "change detection: the built radius is a verbatim copy of the setting"
        )]
        let radius_changed = self.collision_wire_built_radius != self.collision_wire_radius;
        if self.collision_lines.is_allocated() && !gen_changed && !moved && !radius_changed {
            return;
        }

        let (lines, truncated) = self
            .sim
            .debug_wireframe(self.camera.eye, self.collision_wire_radius);
        self.collision_wire_truncated = truncated;
        self.collision_wire_gen = generation;
        self.collision_wire_center = self.camera.eye;
        self.collision_wire_built_radius = self.collision_wire_radius;
        self.collision_wire_last_rebuild = Instant::now();

        let vertices: Vec<LineVertex> = lines
            .into_iter()
            .map(|position| LineVertex::new(position, COLLISION_WIREFRAME_COLOR))
            .collect();
        self.collision_lines
            .upload(&self.device, &self.queue, &vertices);
    }

    /// Snapshot the walk keys, the camera look and the carry spin into the sim's input format.
    fn player_input(&self) -> PlayerInput {
        let move_dir = glam::Vec2::new(
            (i32::from(self.walk_keys.right) - i32::from(self.walk_keys.left)) as f32,
            (i32::from(self.walk_keys.forward) - i32::from(self.walk_keys.backward)) as f32,
        );
        let wanted = PlayerInput {
            move_dir: move_dir.normalize_or_zero(),
            yaw: self.camera_controller.yaw(),
            pitch: self.camera_controller.pitch(),
            spin: self.grab_input.spin(spin_gate_open(
                self.carry_controls_live(),
                self.mouse_capture.is_locked(),
                self.sim.carried().is_some(),
            )),
            jump: self.walk_keys.jump,
            sprint: self.walk_keys.sprint_active,
            crouch: self.walk_keys.crouch_active,
        };
        script_controls::permitted_player_input(wanted, self.disabled_controls)
    }
}

#[cfg(test)]
mod walk_keys_tests {
    use super::WalkKeys;
    use winit::keyboard::KeyCode;

    #[test]
    fn releasing_held_keys_keeps_the_sprint_and_crouch_toggles() {
        let mut keys = WalkKeys {
            forward: true,
            jump: true,
            sprint_held: true,
            crouch_held: true,
            sprint_active: true,
            crouch_active: true,
            ..WalkKeys::default()
        };

        keys.release_held();

        assert!(!keys.forward && !keys.jump && !keys.sprint_held && !keys.crouch_held);
        assert!(keys.sprint_active && keys.crouch_active);
    }

    #[test]
    fn what_the_pipboy_session_forgets_is_only_the_shift_and_ctrl_edges() {
        let mut keys = WalkKeys {
            forward: true,
            left: true,
            jump: true,
            sprint_held: true,
            crouch_held: true,
            sprint_active: true,
            crouch_active: true,
            ..WalkKeys::default()
        };

        keys.release_modifier_edges();

        assert!(keys.forward && keys.left && keys.jump);
        assert!(!keys.sprint_held && !keys.crouch_held);
        assert!(keys.sprint_active && keys.crouch_active);
    }

    #[test]
    fn a_walk_key_followed_from_the_pipboy_s_events_is_held_or_released_as_the_player_left_it() {
        let mut keys = WalkKeys {
            forward: true,
            sprint_active: true,
            ..WalkKeys::default()
        };

        keys.follow_direction_key(KeyCode::KeyD, true);
        assert!(keys.forward && keys.right);
        assert!(!keys.sprint_active, "a strafe ends the sprint");

        keys.follow_direction_key(KeyCode::KeyW, false);
        keys.follow_direction_key(KeyCode::KeyD, false);
        assert!(!keys.forward && !keys.right);
    }
}

#[cfg(test)]
mod sprint_fov_tests {
    use super::{InputMode, SPRINT_FOV_ADJUST, sprint_fov_target};
    use crate::sim::commands::PlayerInput;
    use crate::sim::pipboy::PipBoyAction;
    use crate::sim::test_world::{SPAWN_AT, flat_world, hold, running, spawned_at};
    use crate::sim::{FIXED_DT, SimCommand};

    /// The sprint keys stay held through the Pip-Boy; the widening follows the player, who stops
    /// with the open, not the keys.
    #[test]
    fn the_view_widens_for_a_walking_sprint_and_not_while_the_pipboy_stills_the_player() {
        let mut sim = spawned_at(flat_world(), SPAWN_AT);
        hold(
            &mut sim,
            PlayerInput {
                sprint: true,
                ..running(0.0)
            },
        );
        sim.tick(FIXED_DT);
        assert_eq!(sprint_fov_target(InputMode::Walk, &sim), SPRINT_FOV_ADJUST);
        assert_eq!(sprint_fov_target(InputMode::Fly, &sim), 0.0);

        sim.apply(SimCommand::PipBoy(PipBoyAction::Open));
        assert_eq!(sprint_fov_target(InputMode::Walk, &sim), 0.0);
    }
}

#[cfg(test)]
mod destination_tests {
    use super::*;
    use crate::loading_screen::Place;

    fn door(is_interior: bool, no_load_screen: bool) -> ResolvedTarget {
        ResolvedTarget {
            is_interior,
            worldspace: "00003C:Fallout4.esm".to_string(),
            cell_form_key: "001234:Fallout4.esm".to_string(),
            start_pos: Vec3::ZERO,
            grid: (7, -2),
            yaw: None,
            no_load_screen,
        }
    }

    #[test]
    fn a_door_that_skips_its_screen_says_so() {
        assert!(door(true, true).destination().no_load_screen);
        assert!(door(false, true).destination().no_load_screen);
        assert!(!door(true, false).destination().no_load_screen);
    }

    #[test]
    fn an_interior_door_arrives_in_its_cell() {
        let destination = door(true, false).destination();
        assert_eq!(destination.place, Place::Interior);
        assert_eq!(destination.cell, "001234:Fallout4.esm");
        assert_eq!(destination.grid, (7, -2));
    }

    #[test]
    fn an_exterior_door_arrives_in_its_worldspace_without_a_cell() {
        let destination = door(false, false).destination();
        assert_eq!(
            destination.place,
            Place::Exterior {
                worldspace: "00003C:Fallout4.esm".to_string()
            }
        );
        assert_eq!(destination.cell, "");
    }
}

impl PipboyKeyHost for State {
    fn pipboy_key_mut(&mut self) -> &mut PipboyKey {
        &mut self.pipboy_key
    }

    fn menu_open(&self) -> bool {
        self.pipboy_open()
    }

    /// Whether the keyboard drives the game: no menu, loading screen or preview takes it.
    fn menu_takes_tab_press(&self) -> bool {
        self.sim.open_menu() == Some(Menu::Container)
    }

    fn keyboard_live(&self) -> bool {
        self.flow.gameplay_input_enabled() && !self.loading_screen_preview_open()
    }

    fn open_menu(&mut self) {
        self.open_pipboy(OpenKey::Last);
    }

    fn close_menu(&mut self) {
        self.pipboy.request_close(&self.sim.pipboy_snapshot());
        self.flush_pipboy_actions();
    }

    fn give_to_open_pipboy(&mut self, code: KeyCode, pressed: bool) {
        self.track_walk_key(code, pressed);
        self.pipboy
            .handle_key(code, pressed, &self.sim.pipboy_snapshot());
        self.flush_pipboy_actions();
    }

    fn give_to_game(&mut self, code: KeyCode, pressed: bool) {
        self.handle_key(code, pressed, false, false);
    }
}

#[cfg(test)]
mod spawn_target_tests {
    use super::*;

    const DOOR_HEADING: f64 = 1.25;

    fn arrival(heading: Option<f64>) -> SpawnCellTarget {
        SpawnCellTarget {
            cell_form_key: "0001A2:Fallout4.esm".to_owned(),
            position: [10.0, 20.0, 30.0],
            heading,
        }
    }

    #[test]
    fn a_door_arrival_faces_the_door_heading_without_an_explicit_spawn_look() {
        let target = ResolvedTarget::interior_spawn(arrival(Some(DOOR_HEADING)), None);
        assert_eq!(
            target.yaw,
            Some(crate::bethesda_space::yaw_from_rotation_z(
                DOOR_HEADING as f32
            ))
        );
    }

    #[test]
    #[allow(
        clippy::float_cmp,
        reason = "the heading is rounded to one decimal, so the expected literals are exact"
    )]
    fn a_spawn_at_a_heading_marker_reads_that_heading_on_the_compass() {
        for degrees in [0.0_f32, 90.0, 180.0, 270.0, 273.4] {
            let yaw = crate::bethesda_space::yaw_from_rotation_z(degrees.to_radians());
            assert_eq!(crate::bethesda_space::compass_heading_degrees(yaw), degrees);
        }
    }

    #[test]
    fn an_explicit_spawn_look_wins_over_the_door_heading() {
        let target = ResolvedTarget::interior_spawn(arrival(Some(DOOR_HEADING)), Some((0.5, -0.3)));
        assert_eq!(target.yaw, None);
    }

    #[test]
    fn a_spawn_without_a_stored_heading_keeps_the_current_look() {
        assert_eq!(
            ResolvedTarget::interior_spawn(arrival(None), None).yaw,
            None
        );
        assert_eq!(
            ResolvedTarget::interior_spawn(arrival(None), Some((0.5, -0.3))).yaw,
            None
        );
    }
}

#[cfg(test)]
mod freeze_camera_tests {
    use super::*;

    fn lookup_with(set: &'static str, value: bool) -> impl Fn(&str, bool) -> bool {
        move |name, default| if name == set { value } else { default }
    }

    #[test]
    fn the_camera_is_frozen_when_the_freeze_variable_is_set() {
        assert!(camera_frozen(lookup_with("OPENFO4_FREEZE_CAMERA", true)));
    }

    #[test]
    fn the_camera_is_not_frozen_when_the_freeze_variable_is_unset_or_off() {
        assert!(!camera_frozen(|_, default| default));
        assert!(!camera_frozen(lookup_with("OPENFO4_FREEZE_CAMERA", false)));
    }

    #[test]
    fn only_the_freeze_variable_freezes_the_camera() {
        assert!(!camera_frozen(lookup_with("OPENFO4_SPAWN_LOOK", true)));
    }

    #[test]
    fn a_frozen_camera_starts_with_the_mouse_capture_released() {
        let frozen = MouseCapture::new(camera_frozen(lookup_with("OPENFO4_FREEZE_CAMERA", true)));
        let free = MouseCapture::new(camera_frozen(|_, default| default));
        assert!(!frozen.is_locked());
        assert!(free.is_locked());
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use crate::assets::ini::GameIni;

    /// Every INI setting the engine reads, with values unlike any vanilla default so a test sees
    /// a setting that was not read from the INI.
    pub const FULL_INI: &str = "\
[Display]
iShadowMapResolution=2048
fDirShadowDistance=12000.0
iDirShadowSplits=2
fBlendSplitDirShadow=30.0
uiOrthoShadowFilter=2
fShadowBiasScale=0.75
iMaxFocusShadows=6
uiShadowFilter=1
fLocalShadowMapHalveEveryXUnit=900.0
fShadowLODMaxStartFade=1200.0
fLightLODMaxStartFade=4000.0
iTexMipMapSkip=1
iMaxAnisotropy=8
[Imagespace]
bScreenSpaceBokeh=0
[Water]
bUseWaterReflections=0
[TerrainManager]
fBlockMaximumDistance=120000.0
[Interface]
fDefault1stPersonFOV=85
fDefaultWorldFOV=75
fSafeZoneXWide=50.0
bShowCompass=0
iHUDColorR=51
iHUDColorG=229
iHUDColorB=77
[Pipboy]
fPipboyEffectColorR=0.2
fPipboyEffectColorG=0.9
fPipboyEffectColorB=0.3
[MAIN]
fHUDOpacity=0.8
[General]
uGridsToLoad=7
[Grass]
iMinGrassSize=30
fGrassStartFadeDistance=3000.0
fGrassMinStartFadeDistance=500.0
fGrassMaxStartFadeDistance=8000.0
[Controls]
fMouseHeadingXScale=.03
fMouseHeadingYScale=.025
fMouseHeadingSensitivity=0.05
";

    /// [`FULL_INI`] with the settings in `overrides` (INI text) replaced.
    pub fn ini_with(overrides: &str) -> GameIni {
        GameIni::from_texts([FULL_INI, overrides])
    }
}
