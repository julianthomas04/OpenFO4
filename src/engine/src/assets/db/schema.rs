use std::sync::Once;

use rusqlite::Connection;

static MISSING_GROUPS_LOGGED: Once = Once::new();

const LIGHT_COLUMNS: &[&str] = &[
    "constant",
    "scalar",
    "exponent",
    "fov",
    "near_clip",
    "flicker_period",
    "flicker_intensity_amplitude",
    "flicker_movement_amplitude",
    "gobo",
    "lens",
    "god_rays",
    "god_rays_near_clip",
];

const PLACED_OBJECT_LIGHT_COLUMNS: &[&str] = &[
    "radius_override",
    "light_fov_pm",
    "light_fade_pm",
    "light_end_distance_cap",
    "light_shadow_depth_bias",
    "light_near_clip",
    "light_volumetric_intensity",
    "record_flags",
];

const PLACED_OBJECT_RAGDOLL_POSE_COLUMNS: &[&str] = &["ragdoll_pose"];
const PLACED_OBJECT_ITEM_COLUMNS: &[&str] = &["item_count", "owner", "leveled_item"];
const PLACED_OBJECT_LOCK_COLUMNS: &[&str] = &["lock_level", "lock_key", "lock_flags"];
const PLACED_OBJECT_OWNER_RANK_COLUMNS: &[&str] = &["owner_rank"];
const CONTAINER_COLUMNS: &[&str] = &["take_all_sound", "filter_list"];
const LEVELED_ITEM_COLUMNS: &[&str] = &["chance_none_global", "max_count"];
const ITEM_MARKER_COLUMNS: &[&str] = &["is_marker"];
const MISC_COMPONENT_COLUMNS: &[&str] = &["form_key", "component", "count"];
const NPC_FACTION_COLUMNS: &[&str] = &["npc", "faction", "rank"];
const MATERIAL_SWAP_COLUMNS: &[&str] = &["material_name"];
const WORLDSPACE_WEATHER_COLUMNS: &[&str] = &["climate"];
const WEATHER_COLUMNS: &[&str] = &["directional_ambient"];
const WEATHER_FOG_COLUMNS: &[&str] = &["fog"];
const WEATHER_FOG_SCALES_COLUMNS: &[&str] = &["fog_scales"];
const WEATHER_LIBRARY_COLUMNS: &[&str] = &["clouds", "data"];
const CLIMATE_VOLATILITY_COLUMNS: &[&str] = &["volatility"];
const PARTICLE_GEOMETRY_COLUMNS: &[&str] = &["data", "particle_texture", "particle_material"];
const PARTICLE_MATERIAL_DATA_COLUMNS: &[&str] = &["particle_material_data"];
const CELL_WATER_COLUMNS: &[&str] = &[
    "has_water",
    "no_lod_water",
    "water_height",
    "water_type",
    "water_environment_map",
    "water_currents",
];
const WORLDSPACE_WATER_COLUMNS: &[&str] = &[
    "water_type",
    "lod_water_type",
    "lod_water_height",
    "default_land_height",
    "default_water_height",
    "water_environment_map",
    "parent_flags",
];
const ACTIVATOR_WATER_COLUMNS: &[&str] = &["water_type"];
const MATERIAL_TYPE_COLUMNS: &[&str] = &["material_hash", "buoyancy"];
const PERK_PIPBOY_COLUMNS: &[&str] = &["level", "playable", "hidden", "swf_path", "first_rank"];
const PERK_CHART_COLUMNS: &[&str] = &["perk", "special", "required_special"];
const SPECIAL_ATTRIBUTE_COLUMNS: &[&str] = &["special", "name", "description"];
const MAP_MARKER_COLUMNS: &[&str] = &[
    "form_key",
    "worldspace",
    "name",
    "marker_type",
    "flags",
    "position_x",
    "position_y",
    "position_z",
];
const WORLDSPACE_MAP_IMAGE_COLUMNS: &[&str] = &["map_image"];

/// The installer command that fills the weather fog scales.
const WEATHER_FOG_SCALES_TABLES_FIX: &str = "esm-only --tables weather";

/// The installer command that fills the weather library columns.
pub const WEATHER_LIBRARY_TABLES_FIX: &str =
    "esm-only --tables weather,climates,shader_particle_geometries";

/// The installer command that fills the cell names and the region map entries.
const CELL_AND_REGION_TABLES_FIX: &str = "esm-only --tables cells,regions";

/// The installer command that fills the Pip-Boy tables and columns.
const PIPBOY_TABLES_FIX: &str =
    "esm-only --tables worldspaces,map_markers,perks,perk_chart,special_attributes";
/// The installer command that fills the quest tables.
const QUEST_TABLES_FIX: &str =
    "esm-only --tables quests,locations,messages,placed_location_ref_types";
const SCENE_QUEST_COLUMNS: &[&str] = &["quest"];
/// The installer command that fills the scene quest column.
const SCENE_QUEST_TABLES_FIX: &str = "esm-only --tables scenes";
/// `dialog_topics.quest` (DIAL QNAM) and the `topic_infos` table (each INFO with its DIAL).
const TOPIC_QUEST_COLUMNS: &[&str] = &["quest"];
const TOPIC_INFO_COLUMNS: &[&str] = &["form_key", "topic"];
/// The installer command that fills the topic quest column and the topic infos.
const TOPIC_INFO_TABLES_FIX: &str = "esm-only --tables dialog_topics,topic_infos";
/// `packages.owner_quest` (PACK QNAM).
const PACKAGE_OWNER_QUEST_COLUMNS: &[&str] = &["owner_quest"];
/// The installer command that fills the package owner quest column.
const PACKAGE_OWNER_QUEST_TABLES_FIX: &str = "esm-only --tables packages";
/// `globals.constant` (GLOB record flag 0x40).
const GLOBAL_CONSTANT_COLUMNS: &[&str] = &["constant"];
/// The installer command that fills the global constant column.
const GLOBAL_CONSTANT_TABLES_FIX: &str = "esm-only --tables globals";
/// The installer command that fills the placed primitive table.
const PLACED_PRIMITIVES_TABLES_FIX: &str = "esm-only --tables placed_primitives";
/// `npcs.template` and `npcs.template_flags` (TPLT and the template use flags).
const NPC_TEMPLATE_COLUMNS: &[&str] = &["template", "template_flags"];
/// `npc_template_actors`: the template actor of each template use (TPTA).
const NPC_TEMPLATE_ACTOR_COLUMNS: &[&str] = &["npc", "slot", "template"];
/// `npcs.keywords` (KWDA).
const NPC_KEYWORD_COLUMNS: &[&str] = &["keywords"];
/// `placed_linked_refs`: the linked references of placed references (XLKR).
const PLACED_LINKED_REF_COLUMNS: &[&str] = &["ref", "ord", "keyword", "target"];
/// `placed_primitives`: the XPRM volume of placed references, the columns the trigger volumes read.
const PLACED_PRIMITIVE_COLUMNS: &[&str] = &["ref", "type", "bounds_x", "bounds_y", "bounds_z"];
/// `placed_primitives.collision_layer`: the XTRI collision layer of the primitive.
const PLACED_PRIMITIVE_LAYER_COLUMNS: &[&str] = &["collision_layer"];
const WEAPON_DEFAULT_MODS_COLUMNS: &[&str] = &["default_mods"];
const OBJECT_MOD_MODEL_COLUMNS: &[&str] = &["model_path", "attach_point_name", "properties"];
const LOAD_SCREEN_COLUMNS: &[&str] = &[
    "tip",
    "model",
    "flags",
    "transform",
    "rotation_min",
    "rotation_max",
    "zoom_min",
    "zoom_max",
];
const LOAD_SCREEN_CONDITION_COLUMNS: &[&str] = &[
    "screen",
    "ord",
    "function",
    "compare_op",
    "or_flag",
    "flags",
    "compare_value",
    "compare_global",
    "run_on",
    "reference",
    "param1_num",
    "param1_record",
    "param1_string",
    "param2_num",
    "param2_record",
    "param2_string",
    "param3",
];
const TRANSFORM_COLUMNS: &[&str] = &[
    "pos_x", "pos_y", "pos_z", "rot_x", "rot_y", "rot_z", "scale", "flags", "zoom_min", "zoom_max",
];
const WORLDSPACE_LOCATION_COLUMNS: &[&str] = &["location"];
const CELL_NAME_COLUMNS: &[&str] = &["name"];
/// `regions.name` exists in every schema; only the map priority arrived later.
const REGION_MAP_COLUMNS: &[&str] = &["map_priority"];
const TELEPORT_FLAGS_COLUMNS: &[&str] = &["flags"];
const COLLISION_LAYER_COLUMNS: &[&str] = &["layer_index", "flags", "collides_with"];
const NAVMESH_COLUMNS: &[&str] = &[
    "form_id",
    "cell",
    "worldspace",
    "grid_x",
    "grid_y",
    "record_flags",
    "format_version",
    "vertex_count",
    "triangle_count",
    "edge_link_count",
    "door_link_count",
    "vertices",
    "triangles",
    "edge_links",
    "door_links",
];

/// The tables of the quest catalog. `quests` is listed by the column the installer added to the
/// older stub table, so a database from before the export reads as absent instead of half converted.
const QUEST_TABLES: &[(&str, &[&str])] = &[
    ("quests", &["event"]),
    ("quest_text_globals", &["quest", "ord", "global"]),
    ("quest_stages", &["quest", "stage", "flags"]),
    (
        "quest_log_entries",
        &[
            "id",
            "quest",
            "stage",
            "entry_index",
            "flags",
            "text",
            "next_quest",
        ],
    ),
    ("quest_objectives", &["quest", "objective", "flags", "text"]),
    (
        "quest_objective_targets",
        &[
            "id",
            "quest",
            "objective",
            "ord",
            "alias",
            "flags",
            "keyword",
        ],
    ),
    (
        "quest_aliases",
        &[
            "id",
            "quest",
            "alias_id",
            "ord",
            "kind",
            "name",
            "flags",
            "fill_type",
            "forced_ref",
            "unique_actor",
            "specific_location",
            "location_alias",
            "location_keyword",
            "ref_type",
            "near_alias",
            "near_type",
            "event",
            "event_data",
            "external_quest",
            "external_alias",
            "create_object",
            "create_alias",
            "create_mode",
            "create_level",
            "closest_to_alias",
            "force_into_alias",
            "display_name",
            "max_initial_fill",
        ],
    ),
    (
        "quest_alias_forms",
        &["alias_row", "kind", "ord", "form", "count"],
    ),
    (
        "quest_alias_linked_aliases",
        &["alias_row", "ord", "keyword", "linked_alias"],
    ),
    ("placed_location_ref_types", &["ref", "ord", "ref_type"]),
    (
        "location_ref_entries",
        &[
            "id",
            "location",
            "list",
            "ord",
            "is_actor",
            "ref",
            "ref_type",
            "at_location",
            "grid_x",
            "grid_y",
            "actor_base",
        ],
    ),
];

/// The five condition tables of the quest catalog and the column each names its owner by.
const QUEST_CONDITION_TABLES: &[(&str, &str)] = &[
    ("quest_dialogue_conditions", "quest"),
    ("quest_event_conditions", "quest"),
    ("quest_log_entry_conditions", "entry"),
    ("quest_objective_target_conditions", "target"),
    ("quest_alias_conditions", "alias_row"),
];

/// The condition columns every condition table has besides its owner column.
const QUEST_CONDITION_VALUE_COLUMNS: &[&str] = &[
    "ord",
    "function",
    "compare_op",
    "or_flag",
    "flags",
    "compare_value",
    "compare_global",
    "run_on",
    "reference",
    "param1_num",
    "param1_record",
    "param1_string",
    "param2_num",
    "param2_record",
    "param2_string",
    "param3",
];

/// The tables of the Story Manager tree.
const STORY_MANAGER_TABLES: &[(&str, &[&str])] = &[
    (
        "story_manager_nodes",
        &[
            "form_key",
            "editor_id",
            "kind",
            "parent",
            "previous_sibling",
            "flags",
            "quest_flags",
            "max_concurrent_quests",
            "max_quests_to_run",
            "hours_until_reset",
            "event",
        ],
    ),
    (
        "story_manager_node_quests",
        &["node", "ord", "quest", "flags", "hours_until_reset"],
    ),
];

/// The condition table of the Story Manager nodes and the column it names its owner by.
const STORY_MANAGER_CONDITION_TABLE: (&str, &str) = ("story_manager_node_conditions", "node");
/// The installer command that fills the Story Manager tables.
const STORY_MANAGER_TABLES_FIX: &str =
    "esm-only --tables story_manager_nodes,story_manager_node_quests,story_manager_node_conditions";

/// The scene tables of the scene catalog. `scenes` is listed by the columns the installer added to the
/// older table, so a database from before the export reads as absent instead of half converted.
const SCENE_TABLES: &[(&str, &[&str])] = &[
    (
        "scenes",
        &["flags", "quest_stage_on_begin", "quest_stage_on_end"],
    ),
    (
        "scene_phases",
        &[
            "scene",
            "phase_index",
            "flags",
            "stage_on_start",
            "stage_on_completion",
        ],
    ),
    (
        "scene_actions",
        &[
            "scene",
            "ord",
            "type",
            "alias_id",
            "flags",
            "start_phase",
            "end_phase",
            "topic",
            "loop_max",
            "loop_min",
            "audio_output_override",
            "timer_max",
            "timer_min",
            "timer_stage",
        ],
    ),
    (
        "scene_action_start_scenes",
        &["scene", "action_ord", "ord", "target_scene", "phase_index"],
    ),
];
/// The dialogue the scene lines read: the topic infos by the columns added to the older table, and
/// their responses.
const SCENE_DIALOGUE_TABLES: &[(&str, &[&str])] = &[
    ("topic_infos", &["ord", "flags"]),
    (
        "info_responses",
        &[
            "info",
            "response_number",
            "ord",
            "speaker",
            "output_override",
            "stop_on_scene_end",
        ],
    ),
];
/// The condition tables of the scene catalog and the column each names its owner by.
const SCENE_CONDITION_TABLES: &[(&str, &str)] = &[
    ("scene_conditions", "scene"),
    ("scene_phase_conditions", "scene"),
    ("scene_action_start_scene_conditions", "scene"),
];
const SCENE_DIALOGUE_CONDITION_TABLE: (&str, &str) = ("topic_info_conditions", "info");
/// The installer command that fills the scene tables.
const SCENE_TABLES_FIX: &str = "esm-only --tables scenes";
/// The installer command that fills the topic info order, flags, conditions and responses.
const SCENE_DIALOGUE_TABLES_FIX: &str = "esm-only --tables dialog_topics";

const SCRIPT_ATTACHMENT_COLUMNS: &[&str] = &[
    "owner_form_key",
    "owner_kind",
    "alias_id",
    "ord",
    "script_name",
    "flags",
    "properties",
];
const SCRIPT_FRAGMENT_COLUMNS: &[&str] = &[
    "owner_form_key",
    "kind",
    "ord",
    "stage",
    "stage_index",
    "fragment_index",
    "flags",
    "script_name",
    "function_name",
];
const LINKED_REF_COLUMNS: &[&str] = &["ref", "ord", "keyword", "target"];
const FORM_KEYWORD_COLUMNS: &[&str] = &["form_key", "keyword_form_key"];

/// The installer command that fills the script tables of an existing install.
pub const SCRIPT_TABLES_FIX: &str = "scripts-only";

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum ColumnGroup {
    Light,
    PlacedObjectLight,
    PlacedObjectRagdollPose,
    PlacedObjectItem,
    PlacedObjectLock,
    PlacedObjectOwnerRank,
    Container,
    LeveledItem,
    ItemMarker,
    MiscComponent,
    NpcFaction,
    MaterialSwap,
    WorldspaceWeather,
    Weather,
    WeatherFog,
    WeatherFogScales,
    WeatherLibrary,
    ClimateVolatility,
    ParticleGeometry,
    ParticleMaterialData,
    CellWater,
    WorldspaceWater,
    ActivatorWater,
    MaterialType,
    PerkPipboy,
    PerkChart,
    SpecialAttribute,
    MapMarker,
    WorldspaceMapImage,
    WeaponDefaultMods,
    ObjectModModel,
    Navmesh,
    CollisionLayer,
    Quest,
    StoryManager,
    Scene,
    SceneDialogue,
    SceneQuest,
    TopicQuest,
    TopicInfo,
    PackageOwnerQuest,
    GlobalConstant,
    LoadScreen,
    LoadScreenCondition,
    Transform,
    TeleportFlags,
    WorldspaceLocation,
    CellName,
    RegionMap,
    NpcTemplate,
    NpcKeywords,
    PlacedLinkedRefs,
    PlacedPrimitives,
    PlacedPrimitiveLayer,
    ScriptAttachment,
    ScriptFragment,
    LinkedRef,
    FormKeyword,
}

impl std::fmt::Display for ColumnGroup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Light => "light",
            Self::PlacedObjectLight => "placed object light",
            Self::PlacedObjectRagdollPose => "placed object ragdoll pose",
            Self::PlacedObjectItem => "placed object item",
            Self::PlacedObjectLock => "placed object lock",
            Self::PlacedObjectOwnerRank => "placed object owner rank",
            Self::Container => "container",
            Self::LeveledItem => "leveled item",
            Self::ItemMarker => "item marker",
            Self::MiscComponent => "misc component",
            Self::NpcFaction => "NPC faction",
            Self::MaterialSwap => "material swap",
            Self::WorldspaceWeather => "worldspace weather",
            Self::Weather => "weather",
            Self::WeatherFog => "weather fog",
            Self::WeatherFogScales => "weather fog scales",
            Self::WeatherLibrary => "weather library",
            Self::ClimateVolatility => "climate volatility",
            Self::ParticleGeometry => "particle geometry",
            Self::ParticleMaterialData => "particle material data",
            Self::CellWater => "cell water",
            Self::WorldspaceWater => "worldspace water",
            Self::ActivatorWater => "activator water",
            Self::MaterialType => "material type",
            Self::PerkPipboy => "perk Pip-Boy",
            Self::PerkChart => "perk chart",
            Self::SpecialAttribute => "special attribute",
            Self::MapMarker => "map marker",
            Self::WorldspaceMapImage => "worldspace map image",
            Self::WeaponDefaultMods => "weapon default mods",
            Self::ObjectModModel => "object modification model",
            Self::Navmesh => "navmesh",
            Self::CollisionLayer => "collision layer",
            Self::Quest => "quest",
            Self::StoryManager => "Story Manager",
            Self::Scene => "scene",
            Self::SceneDialogue => "scene dialogue",
            Self::SceneQuest => "scene quest",
            Self::TopicQuest => "topic quest",
            Self::TopicInfo => "topic info",
            Self::PackageOwnerQuest => "package owner quest",
            Self::GlobalConstant => "global constant",
            Self::LoadScreen => "load screen",
            Self::LoadScreenCondition => "load screen condition",
            Self::Transform => "transform",
            Self::TeleportFlags => "teleport flags",
            Self::WorldspaceLocation => "worldspace location",
            Self::CellName => "cell name",
            Self::RegionMap => "region map",
            Self::NpcTemplate => "NPC template",
            Self::NpcKeywords => "NPC keywords",
            Self::PlacedLinkedRefs => "placed linked references",
            Self::PlacedPrimitives => "placed primitives",
            Self::PlacedPrimitiveLayer => "placed primitive layer",
            Self::ScriptAttachment => "script attachment",
            Self::ScriptFragment => "script fragment",
            Self::LinkedRef => "linked reference",
            Self::FormKeyword => "form keyword",
        })
    }
}

const MUSIC_TABLES: &[(&str, &[&str])] = &[
    (
        "music_types",
        &[
            "form_key",
            "editor_id",
            "flags",
            "priority",
            "ducking_centidb",
            "fade_seconds",
        ],
    ),
    ("music_type_tracks", &["music_type", "ord", "track"]),
    (
        "music_tracks",
        &[
            "form_key",
            "editor_id",
            "track_type",
            "duration",
            "fade_out",
            "file_key",
        ],
    ),
    (
        "music_track_layers",
        &["track", "layer", "ord", "sub_track"],
    ),
    (
        "music_track_conditions",
        &[
            "track",
            "ord",
            "function",
            "compare_op",
            "or_flag",
            "compare_value",
            "compare_global",
            "run_on",
            "reference",
            "param1_num",
            "param1_record",
            "param1_string",
            "param2_num",
            "param2_record",
            "param2_string",
            "param3",
        ],
    ),
    ("cell_places", &["cell", "music_type", "location"]),
    ("location_music", &["location", "music_type"]),
    ("worldspace_music", &["worldspace", "music_type"]),
    (
        "region_music",
        &[
            "region",
            "music_type",
            "priority",
            "override",
            "record_order",
        ],
    ),
    ("region_areas", &["region", "area", "points"]),
    (
        "sound_categories",
        &["form_key", "editor_id", "parent", "static_attenuation"],
    ),
    ("regions", &["form_key", "worldspace"]),
    ("globals", &["form_key", "editor_id", "value"]),
    (
        "cells",
        &["form_key", "worldspace", "grid_x", "grid_y", "is_interior"],
    ),
];

/// The footstep tables besides the sound ones.
const FOOTSTEP_TABLES: &[(&str, &[&str])] = &[
    ("default_object_slots", &["manager", "slot", "target"]),
    ("footstep_sets", &["form_key", "editor_id"]),
    (
        "footstep_set_entries",
        &["set_key", "gait", "ord", "footstep"],
    ),
    (
        "footsteps",
        &["form_key", "editor_id", "tag", "impact_data_set"],
    ),
    ("impact_data_sets", &["form_key", "editor_id"]),
    (
        "impact_data_set_entries",
        &["set_key", "ord", "material", "impact"],
    ),
    ("impacts", &["form_key", "editor_id", "player_sound"]),
    (
        "material_types",
        &["form_key", "editor_id", "material_hash", "parent"],
    ),
    ("landscape_textures", &["form_key", "material_type"]),
];

/// The sound descriptors, their output models and the sound categories: what a sound that plays
/// from a descriptor reads, footsteps and weather alike.
const SOUND_TABLES: &[(&str, &[&str])] = &[
    (
        "sound_descriptors",
        &[
            "form_key",
            "editor_id",
            "descriptor_type",
            "base_descriptor",
            "freq_shift_pct",
            "freq_variance_pct",
            "priority",
            "db_variance",
            "static_attenuation_centidb",
            "looping_flags",
            "category",
            "output_model",
            "sound_files",
        ],
    ),
    ("sound_descriptor_children", &["descriptor", "ord", "child"]),
    (
        "sound_descriptor_conditions",
        &[
            "descriptor",
            "ord",
            "function",
            "compare_op",
            "or_flag",
            "compare_value",
            "compare_global",
            "run_on",
            "reference",
            "param1_num",
            "param1_record",
            "param1_string",
            "param2_num",
            "param2_record",
            "param2_string",
            "param3",
        ],
    ),
    (
        "sound_output_models",
        &[
            "form_key",
            "editor_id",
            "output_type",
            "static_attenuation_db",
        ],
    ),
    (
        "sound_output_channels",
        &["model", "ord", "speaker", "percent"],
    ),
    (
        "sound_categories",
        &["form_key", "editor_id", "parent", "static_attenuation"],
    ),
];

#[derive(Debug, thiserror::Error)]
pub enum SchemaError {
    #[error("table `{table}` lacks the footstep columns {}; the database predates footstep extraction, re-run the installer", missing.join(", "))]
    FootstepColumnsMissing {
        table: &'static str,
        missing: Vec<&'static str>,
    },
    #[error("table `{table}` lacks the sound columns {}; the database predates sound extraction, re-run the installer", missing.join(", "))]
    WeatherSoundColumnsMissing {
        table: &'static str,
        missing: Vec<&'static str>,
    },
    #[error("table `{table}` lacks the sound file loop columns {}; the database predates the loop points of sound files, re-run the installer", missing.join(", "))]
    SoundFileLoopsMissing {
        table: &'static str,
        missing: Vec<&'static str>,
    },
    #[error("table `{table}` lacks the voice file columns {}; re-run the installer", missing.join(", "))]
    VoiceFilesMissing {
        table: &'static str,
        missing: Vec<&'static str>,
    },
    #[error("table `{table}` lacks the ambient music columns {}; the database predates music extraction, re-run the installer", missing.join(", "))]
    MusicColumnsMissing {
        table: &'static str,
        missing: Vec<&'static str>,
    },
    #[error("the load screen data is present in some tables but missing from the {} columns; the database is half converted, re-run the installer", missing.iter().map(ToString::to_string).collect::<Vec<_>>().join(" and "))]
    PartialLoadScreenTables { missing: Vec<ColumnGroup> },
    #[error("the quest data is present in some tables but missing from {}; the database is half converted, re-run the installer", missing.join(", "))]
    PartialQuestTables { missing: Vec<&'static str> },
    #[error("the Story Manager data is present in some tables but missing from {}; the database is half converted, re-run the installer", missing.join(", "))]
    PartialStoryManagerTables { missing: Vec<&'static str> },
    #[error("the scene data is present in some tables but missing from {}; the database is half converted, re-run the installer with `{SCENE_TABLES_FIX}`", missing.join(", "))]
    PartialSceneTables { missing: Vec<&'static str> },
    #[error("the scene dialogue data is present in some tables but missing from {}; the database is half converted, re-run the installer with `{SCENE_DIALOGUE_TABLES_FIX}`", missing.join(", "))]
    PartialSceneDialogueTables { missing: Vec<&'static str> },
    #[error("the script data is present in some tables but missing from the {} tables; the database is half converted, re-run the installer with `{SCRIPT_TABLES_FIX}`", missing.iter().map(ToString::to_string).collect::<Vec<_>>().join(" and "))]
    PartialScriptTables { missing: Vec<ColumnGroup> },
    #[error("table `{table}` has only some of its {group} columns; missing: {}", missing.join(", "))]
    PartialColumnGroup {
        group: ColumnGroup,
        table: &'static str,
        missing: Vec<&'static str>,
    },
}

/// Which optional column groups the opened database carries. A group is absent
/// for databases converted before the installer extracted it; its fields then
/// read as `None` because the value is unknown.
#[derive(Debug, Clone, Copy)]
pub struct DbSchema {
    pub light_columns_present: bool,
    pub placed_object_light_columns_present: bool,
    pub placed_object_ragdoll_pose_column_present: bool,
    /// `placed_objects.item_count`, `owner` and `leveled_item`, all or none.
    pub placed_object_item_columns_present: bool,
    /// `placed_objects.lock_level`, `lock_key` and `lock_flags`, all or none.
    pub placed_object_lock_columns_present: bool,
    /// `placed_objects.owner_rank`.
    pub placed_object_owner_rank_column_present: bool,
    /// `containers.take_all_sound` and `filter_list`, both or none.
    pub container_columns_present: bool,
    /// `leveled_items.chance_none_global` and `max_count`, both or none.
    pub leveled_item_columns_present: bool,
    pub item_marker_column_present: bool,
    pub misc_components_table_present: bool,
    pub npc_factions_table_present: bool,
    pub material_swap_name_column_present: bool,
    pub weather_columns_present: bool,
    pub weather_fog_column_present: bool,
    pub weather_fog_scales_column_present: bool,
    /// The weather clouds and data, the climate volatility and the particle geometry
    /// columns the weather library needs, all or none.
    pub weather_library_columns_present: bool,
    /// The material data of the particle geometries, which the weather library reads when present.
    pub particle_material_data_column_present: bool,
    pub cell_water_columns_present: bool,
    pub worldspace_water_columns_present: bool,
    pub activator_water_column_present: bool,
    pub material_type_columns_present: bool,
    pub perk_pipboy_columns_present: bool,
    pub perk_chart_columns_present: bool,
    pub special_attribute_columns_present: bool,
    pub map_marker_columns_present: bool,
    pub worldspace_map_image_column_present: bool,
    pub weapon_default_mods_column_present: bool,
    pub object_mod_model_columns_present: bool,
    pub navmesh_columns_present: bool,
    pub collision_layer_columns_present: bool,
    /// The load screen, load screen condition and transform tables the loading screen catalog
    /// reads, all or none.
    pub load_screen_columns_present: bool,
    /// The quest, alias, location reference and placed reference type tables the quest catalog
    /// reads, all or none.
    pub quest_tables_present: bool,
    /// The Story Manager node, node quest and node condition tables, all or none.
    pub story_manager_tables_present: bool,
    /// The scene, phase, action and condition tables the scene catalog reads, all or none.
    pub scene_tables_present: bool,
    /// The topic info order, flags, conditions and responses the scene lines read, all or none.
    pub scene_dialogue_tables_present: bool,
    /// `scenes.quest`, the parent quest of a scene.
    pub scene_quest_column_present: bool,
    /// `dialog_topics.quest` and `topic_infos`, which link a topic info to its quest.
    pub topic_info_quest_columns_present: bool,
    /// `packages.owner_quest`.
    pub package_owner_quest_column_present: bool,
    /// `globals.constant`.
    pub global_constant_column_present: bool,
    pub teleport_flags_column_present: bool,
    pub worldspace_location_column_present: bool,
    pub cell_name_column_present: bool,
    pub region_map_column_present: bool,
    /// `npcs.template`, `npcs.template_flags` and `npc_template_actors`, which say which NPC
    /// traits come from a template.
    pub npc_template_columns_present: bool,
    /// `npcs.keywords`.
    pub npc_keyword_column_present: bool,
    /// `placed_linked_refs`.
    pub placed_linked_refs_table_present: bool,
    /// `placed_primitives`.
    pub placed_primitives_table_present: bool,
    /// `placed_primitives.collision_layer`.
    pub placed_primitive_layer_column_present: bool,
    /// The script attachment, script fragment, linked reference and form keyword tables, all or
    /// none. Without them scripts stay off.
    pub script_tables_present: bool,
}

impl DbSchema {
    pub fn detect(conn: &Connection) -> anyhow::Result<Self> {
        Ok(Self {
            light_columns_present: column_group_present(
                conn,
                ColumnGroup::Light,
                "lights",
                LIGHT_COLUMNS,
            )?,
            placed_object_light_columns_present: column_group_present(
                conn,
                ColumnGroup::PlacedObjectLight,
                "placed_objects",
                PLACED_OBJECT_LIGHT_COLUMNS,
            )?,
            placed_object_ragdoll_pose_column_present: column_group_present(
                conn,
                ColumnGroup::PlacedObjectRagdollPose,
                "placed_objects",
                PLACED_OBJECT_RAGDOLL_POSE_COLUMNS,
            )?,
            placed_object_item_columns_present: column_group_present(
                conn,
                ColumnGroup::PlacedObjectItem,
                "placed_objects",
                PLACED_OBJECT_ITEM_COLUMNS,
            )?,
            placed_object_lock_columns_present: column_group_present(
                conn,
                ColumnGroup::PlacedObjectLock,
                "placed_objects",
                PLACED_OBJECT_LOCK_COLUMNS,
            )?,
            placed_object_owner_rank_column_present: column_group_present(
                conn,
                ColumnGroup::PlacedObjectOwnerRank,
                "placed_objects",
                PLACED_OBJECT_OWNER_RANK_COLUMNS,
            )?,
            container_columns_present: column_group_present(
                conn,
                ColumnGroup::Container,
                "containers",
                CONTAINER_COLUMNS,
            )?,
            leveled_item_columns_present: column_group_present(
                conn,
                ColumnGroup::LeveledItem,
                "leveled_items",
                LEVELED_ITEM_COLUMNS,
            )?,
            item_marker_column_present: column_group_present(
                conn,
                ColumnGroup::ItemMarker,
                "items",
                ITEM_MARKER_COLUMNS,
            )?,
            misc_components_table_present: column_group_present(
                conn,
                ColumnGroup::MiscComponent,
                "misc_components",
                MISC_COMPONENT_COLUMNS,
            )?,
            npc_factions_table_present: column_group_present(
                conn,
                ColumnGroup::NpcFaction,
                "npc_factions",
                NPC_FACTION_COLUMNS,
            )?,
            material_swap_name_column_present: column_group_present(
                conn,
                ColumnGroup::MaterialSwap,
                "material_swap_entries",
                MATERIAL_SWAP_COLUMNS,
            )?,
            weather_columns_present: column_group_present(
                conn,
                ColumnGroup::WorldspaceWeather,
                "worldspaces",
                WORLDSPACE_WEATHER_COLUMNS,
            )? && column_group_present(
                conn,
                ColumnGroup::Weather,
                "weather",
                WEATHER_COLUMNS,
            )?,
            weather_fog_column_present: column_group_present(
                conn,
                ColumnGroup::WeatherFog,
                "weather",
                WEATHER_FOG_COLUMNS,
            )?,
            weather_fog_scales_column_present: column_group_present(
                conn,
                ColumnGroup::WeatherFogScales,
                "weather",
                WEATHER_FOG_SCALES_COLUMNS,
            )?,
            weather_library_columns_present: column_group_present(
                conn,
                ColumnGroup::WeatherLibrary,
                "weather",
                WEATHER_LIBRARY_COLUMNS,
            )? & column_group_present(
                conn,
                ColumnGroup::ClimateVolatility,
                "climates",
                CLIMATE_VOLATILITY_COLUMNS,
            )? & column_group_present(
                conn,
                ColumnGroup::ParticleGeometry,
                "shader_particle_geometries",
                PARTICLE_GEOMETRY_COLUMNS,
            )?,
            particle_material_data_column_present: column_group_present(
                conn,
                ColumnGroup::ParticleMaterialData,
                "shader_particle_geometries",
                PARTICLE_MATERIAL_DATA_COLUMNS,
            )?,
            cell_water_columns_present: column_group_present(
                conn,
                ColumnGroup::CellWater,
                "cells",
                CELL_WATER_COLUMNS,
            )?,
            worldspace_water_columns_present: column_group_present(
                conn,
                ColumnGroup::WorldspaceWater,
                "worldspaces",
                WORLDSPACE_WATER_COLUMNS,
            )?,
            activator_water_column_present: column_group_present(
                conn,
                ColumnGroup::ActivatorWater,
                "activators",
                ACTIVATOR_WATER_COLUMNS,
            )?,
            material_type_columns_present: column_group_present(
                conn,
                ColumnGroup::MaterialType,
                "material_types",
                MATERIAL_TYPE_COLUMNS,
            )?,
            perk_pipboy_columns_present: column_group_present(
                conn,
                ColumnGroup::PerkPipboy,
                "perks",
                PERK_PIPBOY_COLUMNS,
            )?,
            perk_chart_columns_present: column_group_present(
                conn,
                ColumnGroup::PerkChart,
                "perk_chart",
                PERK_CHART_COLUMNS,
            )?,
            special_attribute_columns_present: column_group_present(
                conn,
                ColumnGroup::SpecialAttribute,
                "special_attributes",
                SPECIAL_ATTRIBUTE_COLUMNS,
            )?,
            map_marker_columns_present: column_group_present(
                conn,
                ColumnGroup::MapMarker,
                "map_markers",
                MAP_MARKER_COLUMNS,
            )?,
            worldspace_map_image_column_present: column_group_present(
                conn,
                ColumnGroup::WorldspaceMapImage,
                "worldspaces",
                WORLDSPACE_MAP_IMAGE_COLUMNS,
            )?,
            weapon_default_mods_column_present: column_group_present(
                conn,
                ColumnGroup::WeaponDefaultMods,
                "weapons",
                WEAPON_DEFAULT_MODS_COLUMNS,
            )?,
            object_mod_model_columns_present: column_group_present(
                conn,
                ColumnGroup::ObjectModModel,
                "object_modifications",
                OBJECT_MOD_MODEL_COLUMNS,
            )?,
            navmesh_columns_present: column_group_present(
                conn,
                ColumnGroup::Navmesh,
                "navigation_meshes",
                NAVMESH_COLUMNS,
            )?,
            collision_layer_columns_present: column_group_present(
                conn,
                ColumnGroup::CollisionLayer,
                "collision_layers",
                COLLISION_LAYER_COLUMNS,
            )?,
            load_screen_columns_present: load_screen_tables_present(conn)?,
            quest_tables_present: quest_tables_present(conn)?,
            story_manager_tables_present: story_manager_tables_present(conn)?,
            scene_tables_present: scene_tables_present(conn)?,
            scene_dialogue_tables_present: scene_dialogue_tables_present(conn)?,
            scene_quest_column_present: column_group_present(
                conn,
                ColumnGroup::SceneQuest,
                "scenes",
                SCENE_QUEST_COLUMNS,
            )?,
            topic_info_quest_columns_present: column_group_present(
                conn,
                ColumnGroup::TopicQuest,
                "dialog_topics",
                TOPIC_QUEST_COLUMNS,
            )? & column_group_present(
                conn,
                ColumnGroup::TopicInfo,
                "topic_infos",
                TOPIC_INFO_COLUMNS,
            )?,
            package_owner_quest_column_present: column_group_present(
                conn,
                ColumnGroup::PackageOwnerQuest,
                "packages",
                PACKAGE_OWNER_QUEST_COLUMNS,
            )?,
            global_constant_column_present: column_group_present(
                conn,
                ColumnGroup::GlobalConstant,
                "globals",
                GLOBAL_CONSTANT_COLUMNS,
            )?,
            teleport_flags_column_present: column_group_present(
                conn,
                ColumnGroup::TeleportFlags,
                "placed_teleports",
                TELEPORT_FLAGS_COLUMNS,
            )?,
            worldspace_location_column_present: column_group_present(
                conn,
                ColumnGroup::WorldspaceLocation,
                "worldspaces",
                WORLDSPACE_LOCATION_COLUMNS,
            )?,
            cell_name_column_present: column_group_present(
                conn,
                ColumnGroup::CellName,
                "cells",
                CELL_NAME_COLUMNS,
            )?,
            region_map_column_present: column_group_present(
                conn,
                ColumnGroup::RegionMap,
                "regions",
                REGION_MAP_COLUMNS,
            )?,
            npc_template_columns_present: column_group_present(
                conn,
                ColumnGroup::NpcTemplate,
                "npcs",
                NPC_TEMPLATE_COLUMNS,
            )? & column_group_present(
                conn,
                ColumnGroup::NpcTemplate,
                "npc_template_actors",
                NPC_TEMPLATE_ACTOR_COLUMNS,
            )?,
            npc_keyword_column_present: column_group_present(
                conn,
                ColumnGroup::NpcKeywords,
                "npcs",
                NPC_KEYWORD_COLUMNS,
            )?,
            placed_linked_refs_table_present: column_group_present(
                conn,
                ColumnGroup::PlacedLinkedRefs,
                "placed_linked_refs",
                PLACED_LINKED_REF_COLUMNS,
            )?,
            placed_primitives_table_present: column_group_present(
                conn,
                ColumnGroup::PlacedPrimitives,
                "placed_primitives",
                PLACED_PRIMITIVE_COLUMNS,
            )?,
            placed_primitive_layer_column_present: column_group_present(
                conn,
                ColumnGroup::PlacedPrimitiveLayer,
                "placed_primitives",
                PLACED_PRIMITIVE_LAYER_COLUMNS,
            )?,
            script_tables_present: script_tables_present(conn)?,
        })
    }

    /// Whether placed weapons can be assembled from their default mods.
    pub fn weapon_assembly_available(&self) -> bool {
        self.weapon_default_mods_column_present && self.object_mod_model_columns_present
    }

    /// Logs once per process: the database is opened by several subsystems.
    pub fn log_missing_groups(&self) {
        MISSING_GROUPS_LOGGED.call_once(|| self.warn_missing_groups());
    }

    fn warn_missing_groups(&self) {
        if !self.light_columns_present {
            tracing::warn!(
                "lights light-data columns missing (database predates light data conversion); light attenuation, cone and flicker fields are unavailable"
            );
        }
        if !self.placed_object_light_columns_present {
            tracing::warn!(
                "placed_objects light columns missing (database predates light data conversion); light radius overrides, XLIG data and record flags are unavailable"
            );
        }
        if !self.placed_object_ragdoll_pose_column_present {
            tracing::warn!(
                "placed_objects.ragdoll_pose column missing (database predates ragdoll pose conversion); ragdoll props show and collide in their model's rest pose"
            );
        }
        if !self.placed_object_item_columns_present {
            tracing::warn!(
                "placed_objects.item_count/owner/leveled_item columns missing (database predates item pickup conversion); every placed item counts as one unit and none is owned"
            );
        }
        if !self.placed_object_lock_columns_present {
            tracing::warn!(
                "placed_objects.lock_level/lock_key/lock_flags columns missing (database predates lock conversion); every placed container counts as unlocked"
            );
        }
        if !self.placed_object_owner_rank_column_present {
            tracing::warn!(
                "placed_objects.owner_rank column missing (database predates owner rank conversion); no faction rank is required to use an owned container"
            );
        }
        if !self.container_columns_present {
            tracing::warn!(
                "containers.take_all_sound/filter_list columns missing (database predates container extras conversion); containers play no take-all sound and accept any item"
            );
        }
        if !self.leveled_item_columns_present {
            tracing::warn!(
                "leveled_items.chance_none_global/max_count columns missing (database predates leveled list extras conversion); no list has a chance none global or a maximum count"
            );
        }
        if !self.item_marker_column_present {
            tracing::warn!(
                "items.is_marker column missing (database predates item pickup conversion); whether an item is a CK-only marker is unknown, so no non-weapon item spawns in the world"
            );
        }
        if !self.misc_components_table_present {
            tracing::warn!(
                "misc_components table missing (database predates item pickup conversion); no miscellaneous item is listed as junk"
            );
        }
        if !self.npc_factions_table_present {
            tracing::warn!(
                "npc_factions table missing (database predates item pickup conversion); NPC faction memberships are unknown, so faction-owned items read as not belonging to the player"
            );
        }
        if !(self.cell_water_columns_present
            && self.worldspace_water_columns_present
            && self.activator_water_column_present)
        {
            tracing::warn!(
                "water columns missing (database predates water extraction); cell and worldspace water planes and placed water meshes cannot name their water type"
            );
        }
        if !self.weather_fog_scales_column_present {
            tracing::warn!(
                "weather.fog_scales column missing (database predates the NAM4 export); every weather's far fog colours take the factors of a NAM4 of 1.0. Fix: run the installer with `{WEATHER_FOG_SCALES_TABLES_FIX}`"
            );
        }
        if !self.material_swap_name_column_present {
            tracing::warn!(
                "material_swap_entries.material_name column missing (database predates material data conversion); material swaps render matte with plain texture fields"
            );
        }
        if !self.material_type_columns_present {
            tracing::warn!(
                "material_types.material_hash/buoyancy columns missing (database predates material type conversion); every dynamic body gets the default buoyancy of 1.0"
            );
        }
        for (present, what) in [
            (self.perk_pipboy_columns_present, "perks"),
            (self.perk_chart_columns_present, "perk chart"),
            (
                self.special_attribute_columns_present,
                "SPECIAL descriptions",
            ),
            (self.map_marker_columns_present, "map markers"),
            (
                self.worldspace_map_image_column_present,
                "the world map image",
            ),
        ] {
            if !present {
                tracing::warn!(
                    "Pip-Boy {what} data missing (database predates the Pip-Boy extraction); the Pip-Boy shows none of it. Fix: run the installer with `{PIPBOY_TABLES_FIX}`"
                );
            }
        }
        if !self.weapon_assembly_available() {
            tracing::warn!(
                "weapons.default_mods / object_modifications model and properties columns missing (database predates weapon assembly); placed weapons are not drawn and carried weapons keep their own keywords, reinstall"
            );
        }
        if !self.navmesh_columns_present {
            tracing::warn!(
                "navigation_meshes geometry columns missing (database predates navmesh extraction); no navigation meshes are loaded"
            );
        }
        if !self.load_screen_columns_present {
            tracing::warn!(
                "load screen columns missing (database predates the load screen extraction); large loading screens fall back to the small one"
            );
        }
        if !self.quest_tables_present {
            tracing::warn!(
                "quest tables missing (database predates the quest export); no quest starts and quest conditions read as unknown. Fix: run the installer with `{QUEST_TABLES_FIX}`"
            );
        }
        if !self.scene_tables_present {
            tracing::warn!(
                "scene tables missing (database predates the scene export); no scene plays. Fix: run the installer with `{SCENE_TABLES_FIX}`"
            );
        }
        if !self.scene_dialogue_tables_present {
            tracing::warn!(
                "scene dialogue tables missing (database predates the INFO export); no scene line is said. Fix: run the installer with `{SCENE_DIALOGUE_TABLES_FIX}`"
            );
        }
        if !self.story_manager_tables_present {
            tracing::warn!(
                "Story Manager tables missing (database predates the Story Manager export); no story event starts a quest. Fix: run the installer with `{STORY_MANAGER_TABLES_FIX}`"
            );
        }
        if !self.scene_quest_column_present {
            tracing::warn!(
                "scenes.quest column missing (database predates the scene quest export); scenes have no known parent quest. Fix: run the installer with `{SCENE_QUEST_TABLES_FIX}`"
            );
        }
        if !self.topic_info_quest_columns_present {
            tracing::warn!(
                "dialog_topics.quest / topic_infos missing (database predates the topic info export); no topic info has a known owning quest. Fix: run the installer with `{TOPIC_INFO_TABLES_FIX}`"
            );
        }
        if !self.package_owner_quest_column_present {
            tracing::warn!(
                "packages.owner_quest column missing (database predates the package owner export); no package has a known owning quest. Fix: run the installer with `{PACKAGE_OWNER_QUEST_TABLES_FIX}`"
            );
        }
        if !self.global_constant_column_present {
            tracing::warn!(
                "globals.constant column missing (database predates the global constant export); scripts may set every global. Fix: run the installer with `{GLOBAL_CONSTANT_TABLES_FIX}`"
            );
        }
        if !self.worldspace_location_column_present {
            tracing::warn!(
                "worldspaces.location column missing (database predates the worldspace location export); exterior cells without a location of their own are in no location"
            );
        }
        if !self.teleport_flags_column_present {
            tracing::warn!(
                "placed_teleports.flags column missing (database predates the teleport flags export); every load door shows its loading screen"
            );
        }
        if !self.cell_name_column_present {
            tracing::warn!(
                "cells.name column missing (database predates the cell name export); doors into interior cells show no name. Fix: run the installer with `{CELL_AND_REGION_TABLES_FIX}`"
            );
        }
        if !self.script_tables_present {
            tracing::warn!(
                "script tables missing (database predates the script data export); scripts stay off. Fix: run the installer with `{SCRIPT_TABLES_FIX}`"
            );
        }
        if !self.region_map_column_present {
            tracing::warn!(
                "regions.map_priority column missing (database predates the region map export); doors into the open world show the worldspace name instead of the map region. Fix: run the installer with `{CELL_AND_REGION_TABLES_FIX}`"
            );
        }
        if !self.npc_template_columns_present {
            tracing::warn!(
                "npcs.template/template_flags or npc_template_actors missing (database predates the NPC template export); the race, sex, voice type, factions and keywords of NPCs are unknown to quest conditions"
            );
        }
        if !self.npc_keyword_column_present {
            tracing::warn!(
                "npcs.keywords column missing (database predates the NPC keyword export); quest conditions cannot tell an actor's keywords"
            );
        }
        if !self.placed_linked_refs_table_present {
            tracing::warn!(
                "placed_linked_refs table missing (database predates the linked reference export); quest conditions cannot tell linked references"
            );
        }
        if !self.placed_primitives_table_present {
            tracing::warn!(
                "placed_primitives table missing (database predates the placed primitive export); no primitive is a trigger volume. Fix: run the installer with `{PLACED_PRIMITIVES_TABLES_FIX}`"
            );
        } else if !self.placed_primitive_layer_column_present {
            tracing::warn!(
                "placed_primitives.collision_layer column missing (database predates the primitive collision layer export); every collision marker box is solid, whatever its layer. Fix: run the installer with `{PLACED_PRIMITIVES_TABLES_FIX}`"
            );
        }
    }
}

/// Select expressions for a column group: each column when the group is present,
/// otherwise `NULL AS <column>` so row mappers keep fixed positions.
fn select_list(columns: &[&str], present: bool, prefix: &str) -> String {
    columns
        .iter()
        .map(|column| {
            if present {
                format!("{prefix}{column}")
            } else {
                format!("NULL AS {column}")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn placed_primitive_layer_select_list(schema: DbSchema) -> String {
    select_list(
        PLACED_PRIMITIVE_LAYER_COLUMNS,
        schema.placed_primitive_layer_column_present,
        "",
    )
}

pub fn light_select_list(schema: DbSchema) -> String {
    select_list(LIGHT_COLUMNS, schema.light_columns_present, "")
}

pub fn material_swap_select_list(schema: DbSchema) -> String {
    select_list(
        MATERIAL_SWAP_COLUMNS,
        schema.material_swap_name_column_present,
        "",
    )
}

pub fn placed_object_ragdoll_pose_select_list(schema: DbSchema, prefix: &str) -> String {
    select_list(
        PLACED_OBJECT_RAGDOLL_POSE_COLUMNS,
        schema.placed_object_ragdoll_pose_column_present,
        prefix,
    )
}

pub fn placed_object_item_select_list(schema: DbSchema, prefix: &str) -> String {
    select_list(
        PLACED_OBJECT_ITEM_COLUMNS,
        schema.placed_object_item_columns_present,
        prefix,
    )
}

pub fn placed_object_lock_select_list(schema: DbSchema, prefix: &str) -> String {
    select_list(
        PLACED_OBJECT_LOCK_COLUMNS,
        schema.placed_object_lock_columns_present,
        prefix,
    )
}

pub fn placed_object_owner_rank_select_list(schema: DbSchema, prefix: &str) -> String {
    select_list(
        PLACED_OBJECT_OWNER_RANK_COLUMNS,
        schema.placed_object_owner_rank_column_present,
        prefix,
    )
}

pub fn container_select_list(schema: DbSchema) -> String {
    select_list(CONTAINER_COLUMNS, schema.container_columns_present, "")
}

pub fn leveled_item_select_list(schema: DbSchema) -> String {
    select_list(
        LEVELED_ITEM_COLUMNS,
        schema.leveled_item_columns_present,
        "",
    )
}

pub fn item_marker_select_list(schema: DbSchema, prefix: &str) -> String {
    select_list(
        ITEM_MARKER_COLUMNS,
        schema.item_marker_column_present,
        prefix,
    )
}

pub fn cell_water_select_list(schema: DbSchema) -> String {
    select_list(CELL_WATER_COLUMNS, schema.cell_water_columns_present, "")
}

pub fn worldspace_water_select_list(schema: DbSchema) -> String {
    select_list(
        WORLDSPACE_WATER_COLUMNS,
        schema.worldspace_water_columns_present,
        "",
    )
}

pub fn activator_water_select_list(schema: DbSchema, prefix: &str) -> String {
    select_list(
        ACTIVATOR_WATER_COLUMNS,
        schema.activator_water_column_present,
        prefix,
    )
}

pub fn teleport_flags_select_list(schema: DbSchema, prefix: &str) -> String {
    select_list(
        TELEPORT_FLAGS_COLUMNS,
        schema.teleport_flags_column_present,
        prefix,
    )
}

pub fn cell_name_select_list(schema: DbSchema, prefix: &str) -> String {
    select_list(CELL_NAME_COLUMNS, schema.cell_name_column_present, prefix)
}

pub fn placed_object_light_select_list(schema: DbSchema, prefix: &str) -> String {
    select_list(
        PLACED_OBJECT_LIGHT_COLUMNS,
        schema.placed_object_light_columns_present,
        prefix,
    )
}

/// Every table and column the ambient music catalog reads; a missing table reads as all its columns missing.
pub fn require_music_tables(conn: &Connection) -> anyhow::Result<()> {
    for &(table, columns) in MUSIC_TABLES {
        let existing = table_columns(conn, table)?;
        let missing: Vec<&'static str> = columns
            .iter()
            .copied()
            .filter(|column| !existing.iter().any(|name| name == column))
            .collect();
        if !missing.is_empty() {
            return Err(SchemaError::MusicColumnsMissing { table, missing }.into());
        }
    }
    Ok(())
}

/// Every table and column the footstep catalog reads; a missing table reads as all its columns missing.
pub fn require_footstep_tables(conn: &Connection) -> anyhow::Result<()> {
    match first_table_with_missing_columns(conn, FOOTSTEP_TABLES.iter().chain(SOUND_TABLES))? {
        Some((table, missing)) => {
            Err(SchemaError::FootstepColumnsMissing { table, missing }.into())
        }
        None => Ok(()),
    }
}

/// Every table and column the weather sounds read; a missing table reads as all its columns
/// missing. The footstep tables are not needed.
pub fn require_weather_sound_tables(conn: &Connection) -> anyhow::Result<()> {
    match first_table_with_missing_columns(conn, SOUND_TABLES)? {
        Some((table, missing)) => {
            Err(SchemaError::WeatherSoundColumnsMissing { table, missing }.into())
        }
        None => Ok(()),
    }
}

/// The loop points of the sound files; errors when the database predates their extraction.
pub fn require_sound_file_loops(conn: &Connection) -> anyhow::Result<()> {
    match first_table_with_missing_columns(conn, &[("sound_file_loops", SOUND_FILE_LOOPS_COLUMNS)])?
    {
        Some((table, missing)) => Err(SchemaError::SoundFileLoopsMissing { table, missing }.into()),
        None => Ok(()),
    }
}

pub fn require_voice_files(conn: &Connection) -> anyhow::Result<()> {
    match first_table_with_missing_columns(
        conn,
        &[
            ("voice_files", VOICE_FILES_COLUMNS),
            ("voice_types", VOICE_TYPES_COLUMNS),
        ],
    )? {
        Some((table, missing)) => Err(SchemaError::VoiceFilesMissing { table, missing }.into()),
        None => Ok(()),
    }
}

const VOICE_FILES_COLUMNS: &[&str] = &["info", "voice_type", "response_number", "file_key"];
const VOICE_TYPES_COLUMNS: &[&str] = &["form_key", "editor_id"];

const SOUND_FILE_LOOPS_COLUMNS: &[&str] = &[
    "file_key",
    "loop_start",
    "loop_end",
    "play_count",
    "sample_rate",
];

/// The first of `tables` that lacks columns, with the columns it lacks.
fn first_table_with_missing_columns<'a>(
    conn: &Connection,
    tables: impl IntoIterator<Item = &'a (&'static str, &'static [&'static str])>,
) -> anyhow::Result<Option<(&'static str, Vec<&'static str>)>> {
    for &(table, columns) in tables {
        let missing = missing_columns(conn, table, columns)?;
        if !missing.is_empty() {
            return Ok(Some((table, missing)));
        }
    }
    Ok(None)
}

fn missing_columns(
    conn: &Connection,
    table: &str,
    columns: &[&'static str],
) -> anyhow::Result<Vec<&'static str>> {
    let existing = table_columns(conn, table)?;
    Ok(columns
        .iter()
        .copied()
        .filter(|column| !existing.iter().any(|name| name == column))
        .collect())
}

pub(super) fn table_columns(conn: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?)")?;
    stmt.query_map([table], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()
}

/// Whether the script tables are all complete. Absent everywhere is a database from before the
/// script data export; a mix means a half converted database.
fn script_tables_present(conn: &Connection) -> anyhow::Result<bool> {
    let (present, missing) = partition_groups(
        conn,
        &[
            (
                ColumnGroup::ScriptAttachment,
                "script_attachments",
                SCRIPT_ATTACHMENT_COLUMNS,
            ),
            (
                ColumnGroup::ScriptFragment,
                "script_fragments",
                SCRIPT_FRAGMENT_COLUMNS,
            ),
            (
                ColumnGroup::LinkedRef,
                "placed_linked_refs",
                LINKED_REF_COLUMNS,
            ),
            (
                ColumnGroup::FormKeyword,
                "form_keywords",
                FORM_KEYWORD_COLUMNS,
            ),
        ],
    )?;
    if present.is_empty() || missing.is_empty() {
        Ok(missing.is_empty())
    } else {
        Err(SchemaError::PartialScriptTables { missing }.into())
    }
}

/// The groups of `groups` that are complete and those that are absent; a partial group is an error.
fn partition_groups(
    conn: &Connection,
    groups: &[(ColumnGroup, &'static str, &[&'static str])],
) -> anyhow::Result<(Vec<ColumnGroup>, Vec<ColumnGroup>)> {
    let mut present = Vec::new();
    let mut missing = Vec::new();
    for &(group, table, columns) in groups {
        if column_group_present(conn, group, table, columns)? {
            present.push(group);
        } else {
            missing.push(group);
        }
    }
    Ok((present, missing))
}

/// Whether the load screen, load screen condition and transform tables are all complete. Absent
/// everywhere is a database from before the export; a mix means a half converted database.
fn load_screen_tables_present(conn: &Connection) -> anyhow::Result<bool> {
    let (present, missing) = partition_groups(
        conn,
        &[
            (ColumnGroup::LoadScreen, "load_screens", LOAD_SCREEN_COLUMNS),
            (
                ColumnGroup::LoadScreenCondition,
                "load_screen_conditions",
                LOAD_SCREEN_CONDITION_COLUMNS,
            ),
            (ColumnGroup::Transform, "transforms", TRANSFORM_COLUMNS),
        ],
    )?;
    if present.is_empty() || missing.is_empty() {
        Ok(missing.is_empty())
    } else {
        Err(SchemaError::PartialLoadScreenTables { missing }.into())
    }
}

/// Which of a group of tables the database has, each judged by its columns.
struct TableCensus {
    any_present: bool,
    missing: Vec<&'static str>,
}

impl TableCensus {
    /// Absent everywhere is a database from before the export; a mix means a half converted
    /// database, which `partial` names as an error.
    fn complete(
        self,
        partial: impl FnOnce(Vec<&'static str>) -> SchemaError,
    ) -> anyhow::Result<bool> {
        if !self.any_present || self.missing.is_empty() {
            Ok(self.missing.is_empty())
        } else {
            Err(partial(self.missing).into())
        }
    }
}

fn census(
    conn: &Connection,
    group: ColumnGroup,
    tables: impl IntoIterator<Item = (&'static str, Vec<&'static str>)>,
) -> anyhow::Result<TableCensus> {
    let mut census = TableCensus {
        any_present: false,
        missing: Vec::new(),
    };
    for (table, columns) in tables {
        if column_group_present(conn, group, table, &columns)? {
            census.any_present = true;
        } else {
            census.missing.push(table);
        }
    }
    Ok(census)
}

/// The condition table's owner column followed by the columns every condition table has.
fn condition_table(
    (table, owner): (&'static str, &'static str),
) -> (&'static str, Vec<&'static str>) {
    let columns = std::iter::once(owner)
        .chain(QUEST_CONDITION_VALUE_COLUMNS.iter().copied())
        .collect();
    (table, columns)
}

/// Whether every quest catalog table is complete.
fn quest_tables_present(conn: &Connection) -> anyhow::Result<bool> {
    let tables = QUEST_TABLES
        .iter()
        .map(|&(table, columns)| (table, columns.to_vec()))
        .chain(QUEST_CONDITION_TABLES.iter().copied().map(condition_table));
    census(conn, ColumnGroup::Quest, tables)?
        .complete(|missing| SchemaError::PartialQuestTables { missing })
}

/// Whether every Story Manager table is complete.
fn story_manager_tables_present(conn: &Connection) -> anyhow::Result<bool> {
    let tables = STORY_MANAGER_TABLES
        .iter()
        .map(|&(table, columns)| (table, columns.to_vec()))
        .chain(std::iter::once(condition_table(
            STORY_MANAGER_CONDITION_TABLE,
        )));
    census(conn, ColumnGroup::StoryManager, tables)?
        .complete(|missing| SchemaError::PartialStoryManagerTables { missing })
}

/// Whether every scene catalog table is complete.
fn scene_tables_present(conn: &Connection) -> anyhow::Result<bool> {
    let tables = SCENE_TABLES
        .iter()
        .map(|&(table, columns)| (table, columns.to_vec()))
        .chain(SCENE_CONDITION_TABLES.iter().copied().map(condition_table));
    census(conn, ColumnGroup::Scene, tables)?
        .complete(|missing| SchemaError::PartialSceneTables { missing })
}

/// Whether every scene dialogue table is complete.
fn scene_dialogue_tables_present(conn: &Connection) -> anyhow::Result<bool> {
    let tables = SCENE_DIALOGUE_TABLES
        .iter()
        .map(|&(table, columns)| (table, columns.to_vec()))
        .chain(std::iter::once(condition_table(
            SCENE_DIALOGUE_CONDITION_TABLE,
        )));
    census(conn, ColumnGroup::SceneDialogue, tables)?
        .complete(|missing| SchemaError::PartialSceneDialogueTables { missing })
}

fn column_group_present(
    conn: &Connection,
    group: ColumnGroup,
    table: &'static str,
    columns: &[&'static str],
) -> anyhow::Result<bool> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?)")?;
    let existing = stmt
        .query_map([table], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;

    let missing: Vec<&'static str> = columns
        .iter()
        .copied()
        .filter(|column| !existing.iter().any(|name| name == column))
        .collect();

    if missing.is_empty() {
        Ok(true)
    } else if missing.len() == columns.len() {
        Ok(false)
    } else {
        Err(SchemaError::PartialColumnGroup {
            group,
            table,
            missing,
        }
        .into())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn voice_schema_rejects_missing_column() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE voice_types (form_key TEXT, editor_id TEXT);
             CREATE TABLE voice_files (info TEXT, voice_type TEXT, response_number INTEGER);",
        )
        .unwrap();

        assert!(
            matches!(super::require_voice_files(&conn), Err(error) if error.to_string().contains("file_key"))
        );
    }

    use super::*;
    use crate::assets::db::test_support::{database_with, open_database_with};
    use crate::audio::test_support::SharedBuffer;

    #[test]
    fn the_installer_schema_has_the_placed_primitives_table() {
        let db = database_with("");

        let schema = DbSchema::detect(&db.conn).unwrap();

        assert!(schema.placed_primitives_table_present);
    }

    #[test]
    fn a_database_without_the_placed_primitives_table_reports_it_missing() {
        let db = database_with("DROP TABLE placed_primitives;");

        let schema = DbSchema::detect(&db.conn).unwrap();

        assert!(!schema.placed_primitives_table_present);
    }

    #[test]
    fn the_installer_schema_has_the_placed_primitive_layer_column() {
        let db = database_with("");

        let schema = DbSchema::detect(&db.conn).unwrap();

        assert!(schema.placed_primitive_layer_column_present);
    }

    #[test]
    fn a_database_converted_before_the_primitive_layer_reports_the_column_missing_and_still_opens()
    {
        let db = database_with("ALTER TABLE placed_primitives DROP COLUMN collision_layer;");

        let schema = DbSchema::detect(&db.conn).unwrap();

        assert!(schema.placed_primitives_table_present);
        assert!(!schema.placed_primitive_layer_column_present);
    }

    #[test]
    fn a_database_without_the_primitive_layer_column_warns_with_the_fix_command() {
        let log = SharedBuffer::default();
        let _capture = log.capture("warn");
        let missing = database_with("ALTER TABLE placed_primitives DROP COLUMN collision_layer;");
        let complete = database_with("");

        DbSchema::detect(&complete.conn)
            .unwrap()
            .warn_missing_groups();
        let without_warning = log.drain();
        DbSchema::detect(&missing.conn)
            .unwrap()
            .warn_missing_groups();
        let warnings = log.drain();

        assert!(
            !without_warning.contains("collision_layer"),
            "{without_warning}"
        );
        assert!(
            warnings.contains("placed_primitives.collision_layer column missing")
                && warnings.contains(PLACED_PRIMITIVES_TABLES_FIX),
            "{warnings}"
        );
    }

    #[test]
    fn a_placed_primitives_table_missing_a_column_the_engine_reads_is_an_error() {
        let error = open_database_with("ALTER TABLE placed_primitives DROP COLUMN bounds_z;")
            .err()
            .expect("a torn placed_primitives table must not open");

        assert!(format!("{error:#}").contains("bounds_z"), "{error:#}");
    }

    #[test]
    fn the_installer_schema_turns_off_the_npc_template_and_keyword_warnings() {
        let db = database_with("");

        let schema = DbSchema::detect(&db.conn).unwrap();

        assert!(schema.npc_template_columns_present);
        assert!(schema.npc_keyword_column_present);
    }

    #[test]
    fn a_database_without_the_npc_template_and_keyword_columns_reports_them_missing() {
        let db = database_with(
            "DROP TABLE npc_template_actors;
             ALTER TABLE npcs DROP COLUMN template;
             ALTER TABLE npcs DROP COLUMN template_flags;
             ALTER TABLE npcs DROP COLUMN keywords;",
        );

        let schema = DbSchema::detect(&db.conn).unwrap();

        assert!(!schema.npc_template_columns_present);
        assert!(!schema.npc_keyword_column_present);
    }
}
