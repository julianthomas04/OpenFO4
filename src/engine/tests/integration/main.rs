//! The engine's single integration-test binary. Each file in this folder is a module of it, so the
//! engine is linked once instead of once per file. A test file added to `tests/` directly would
//! still build as a binary of its own; move it here and declare it below.

mod common;

mod audio_probe_real_install;
mod db_accessors;
mod footstep_audio_real_install;
mod footstep_catalog_real_install;
mod grass_real_cell;
mod ini_real_install;
mod item_sound_real_install;
mod loading_screens_real_install;
mod menu_music_audio;
mod menu_video_real_install;
mod music_catalog_real_install;
mod navmesh_real_data;
mod papyrus_real_install;
mod pipboy_real_install;
mod quest_catalog_real_install;
mod spawn_locations_real_install;
mod teleports_real_install;
mod weapon_assembly_real_data;
mod weather_audio_real_install;
mod weather_library;
mod weather_library_real_install;
mod world_music_real_install;
mod world_music_replay;
