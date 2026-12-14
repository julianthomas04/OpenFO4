use crate::anim::actor::first_person::FirstPersonAnimationError;
use crate::anim::character_assets::CharacterAssetsError;
use crate::anim::first_person_eye::FirstPersonEyeError;
use crate::assets::ini::IniError;
use crate::assets::pipboy_art::ArtManifestError;
use crate::audio::AudioError;
use crate::game_flow::spawn_locations::SpawnLocationError;
use crate::rendering::first_person::body::BodyError;
use crate::rendering::container_menu::ContainerMenuError;
use crate::rendering::hud::HudArtError;
use crate::rendering::menu::MenuError;
use crate::rendering::pipboy::perk_grid::PerkGridError;
use crate::rendering::pipboy::world_map_texture::WorldMapTextureError;
use crate::rendering::scene_overrides::SceneOverrideError;
use crate::rendering::shaders::startup::ShaderStartupError;
use crate::rendering::shot::ShotConfigError;
use crate::rendering::ui_fonts::UiFontError;
use crate::rendering::version_overlay::VersionOverlayError;
use crate::sim::EyeHeightsError;
use crate::sim::dev_equip::DevEquipError;
use crate::spawn_cell::SpawnCellError;
use crate::ui_layout::UiLayoutError;

#[derive(Debug, thiserror::Error)]
pub enum StartupError {
    #[error("cannot create the window: {0}")]
    Window(#[from] winit::error::OsError),
    #[error("cannot create the window surface: {0}")]
    Surface(#[from] wgpu::CreateSurfaceError),
    #[error("no suitable GPU adapter: {0}")]
    Adapter(#[from] wgpu::RequestAdapterError),
    #[error("cannot create the GPU device: {0:#}")]
    Device(anyhow::Error),
    #[error("shader startup failed: {0}")]
    Shaders(#[from] ShaderStartupError),
    #[error("invalid game settings: {0}")]
    Settings(#[from] IniError),
    #[error("spawn override: {0}")]
    SpawnOverride(#[from] SpawnCellError),
    #[error("scene override: {0}")]
    SceneOverride(#[from] SceneOverrideError),
    #[error("screenshot mode: {0}")]
    Shot(#[from] ShotConfigError),
    #[error("spawn locations: {0}")]
    SpawnLocations(#[from] SpawnLocationError),
    #[error("user interface fonts: {0}")]
    Fonts(#[from] UiFontError),
    #[error("main menu: {0}")]
    Menu(#[from] MenuError),
    #[error("version overlay: {0}")]
    VersionOverlay(#[from] VersionOverlayError),
    #[error("audio: {0}")]
    Audio(#[from] AudioError),
    #[error("UI layout: {0}")]
    UiLayout(#[from] UiLayoutError),
    #[error("cannot open the asset database: {0:#}")]
    Database(anyhow::Error),
    #[error("cannot start the world streamer: {0:#}")]
    Streamer(anyhow::Error),
    #[error("footsteps: {0:#}")]
    Footsteps(anyhow::Error),
    #[error("first-person animations: {0}")]
    FirstPersonAssets(CharacterAssetsError),
    #[error("first-person camera: {0}")]
    FirstPersonCamera(#[from] FirstPersonEyeError),
    #[error("player eye heights: {0}")]
    EyeHeights(#[from] EyeHeightsError),
    #[error("first-person animation: {0}")]
    FirstPersonAnimation(#[from] FirstPersonAnimationError),
    #[error("dev equip: {0}")]
    DevEquip(#[from] DevEquipError),
    #[error("cannot read the weapon keywords: {0:#}; re-run the installer")]
    WeaponKeywords(anyhow::Error),
    #[error("cannot read the weapon equip sounds: {0:#}; re-run the installer")]
    WeaponEquipSounds(anyhow::Error),
    #[error("cannot read the weapons' editor ids: {0:#}; re-run the installer")]
    WeaponEditorIds(anyhow::Error),
    #[error(transparent)]
    FirstPersonBody(#[from] BodyError),
    #[error("cannot create the HUD: {0:#}")]
    Hud(anyhow::Error),
    #[error("HUD art: {0}")]
    HudArt(#[from] HudArtError),
    #[error("cannot create the Pip-Boy: {0:#}")]
    Pipboy(anyhow::Error),
    #[error("cannot create the container screen: {0}")]
    ContainerMenu(#[from] ContainerMenuError),
    #[error("cannot load the containers: {0:#}")]
    Containers(anyhow::Error),
    #[error("cannot start the world clock: {0:#}")]
    WorldClock(anyhow::Error),
    #[error("cannot load the sky's game settings: {0:#}")]
    SkySettings(anyhow::Error),
    #[error("cannot load the door prompt settings: {0:#}")]
    DoorPromptSettings(anyhow::Error),
    #[error("cannot load the item prompt settings: {0:#}")]
    ItemPromptSettings(anyhow::Error),
    #[error("cannot load the lock prompt settings: {0:#}")]
    LockPromptSettings(anyhow::Error),
    #[error("cannot load the drop refusal texts: {0:#}")]
    RefusalTextSettings(anyhow::Error),
    #[error("cannot load the too-heavy message: {0:#}")]
    TooHeavyText(anyhow::Error),
    #[error("cannot load the player's owner keys: {0:#}")]
    PlayerOwners(anyhow::Error),
    #[error("cannot load the walk-in entrance settings: {0:#}")]
    WalkInSettings(anyhow::Error),
    #[error("cannot load the compass settings: {0:#}")]
    CompassSettings(anyhow::Error),
    #[error("Pip-Boy world map: {0}")]
    PipboyWorldMap(#[from] WorldMapTextureError),
    #[error("Pip-Boy map marker art: {0}")]
    PipboyMarkerArt(#[from] ArtManifestError),
    #[error("Pip-Boy perk chart poster: {0}")]
    PipboyPerkGrid(#[from] PerkGridError),
    #[error("cannot start the startup worker thread: {0}")]
    WorkerSpawn(std::io::Error),
    #[error("the startup worker panicked: {0}")]
    WorkerPanicked(String),
    #[error("the startup worker ended without a result")]
    WorkerDisconnected,
    #[error("startup was cancelled")]
    Cancelled,
}

impl StartupError {
    /// Whether the user ended startup on purpose, so nothing went wrong.
    pub fn is_cancellation(&self) -> bool {
        matches!(self, Self::Cancelled)
    }
}
