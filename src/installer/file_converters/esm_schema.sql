-- ============================================
-- DATABASE CONFIGURATION (run at connection)
-- ============================================
PRAGMA foreign_keys = ON;
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA cache_size = -64000;  -- 64MB cache
PRAGMA temp_store = MEMORY;

-- ============================================
-- CORE TABLES
-- ============================================

-- Master registry of all records
CREATE TABLE IF NOT EXISTS records (
    form_key TEXT PRIMARY KEY,          -- e.g., '03C0F0:Fallout4.esm'
    record_type TEXT NOT NULL,          -- e.g., 'NPC_', 'WEAP', 'CELL'
    editor_id TEXT,
    source_plugin TEXT NOT NULL
);

-- ============================================
-- WORLD STRUCTURE
-- ============================================

-- Worldspaces (open world areas)
CREATE TABLE IF NOT EXISTS worldspaces (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    parent_worldspace TEXT REFERENCES worldspaces(form_key),
    flags TEXT,                         -- JSON
    world_map_data TEXT,                -- JSON
    climate TEXT REFERENCES climates(form_key),
    water_type TEXT,                    -- NAM2: default WATR form_key of the worldspace
    lod_water_type TEXT,                -- NAM3: WATR form_key used by distant LOD water
    lod_water_height REAL,              -- NAM4: LOD water plane height, NULL when absent
    default_land_height REAL,           -- DNAM: land height of cells without LAND data
    default_water_height REAL,          -- DNAM: water plane height of cells without an XCLW override
    water_environment_map TEXT,         -- XWEM: water cubemap path
    parent_flags INTEGER,               -- PNAM raw u16: which data the worldspace inherits from parent_worldspace (0x01 land, 0x02 LOD, 0x04 map, 0x08 water, 0x10 climate, 0x40 sky cell)
    map_image TEXT,                     -- ICON: world map texture path relative to Textures, NULL when the worldspace has none
    location TEXT                       -- XLCN: LCTN form_key of the worldspace's location, NULL when it names none
);

-- Map-marker references of a worldspace's persistent cell (Pip-Boy MAP).
CREATE TABLE IF NOT EXISTS map_markers (
    form_key TEXT PRIMARY KEY,
    worldspace TEXT NOT NULL REFERENCES worldspaces(form_key),
    name TEXT,                          -- FULL, resolved
    marker_type INTEGER NOT NULL,       -- TNAM raw u16
    flags INTEGER NOT NULL,             -- FNAM raw u8
    position_x REAL NOT NULL,           -- game units
    position_y REAL NOT NULL,
    position_z REAL NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_map_markers_worldspace ON map_markers(worldspace);

-- Distant-LOD water: one row per 4096-unit quad of the level-4 terrain LOD (BTR) water shapes, read from the
-- game archives by LodWaterStage (not from the ESM). Height is the baked vertex z in game units.
CREATE TABLE IF NOT EXISTS lod_water_quads (
    worldspace TEXT NOT NULL REFERENCES worldspaces(form_key),
    cell_x INTEGER NOT NULL,
    cell_y INTEGER NOT NULL,
    height REAL NOT NULL,
    PRIMARY KEY (worldspace, cell_x, cell_y)
) WITHOUT ROWID;

-- Cells (interior/exterior locations)
CREATE TABLE IF NOT EXISTS cells (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,                          -- display name (FULL); NULL when the cell has none
    worldspace TEXT REFERENCES worldspaces(form_key),
    grid_x INTEGER,
    grid_y INTEGER,
    is_interior INTEGER DEFAULT 0,      -- Boolean: 0 or 1
    is_worldspace_persistent_cell INTEGER DEFAULT 0,  -- 1 = WRLD.TopCell (holds worldspace-wide persistent refs, not a real grid cell)
    flags TEXT,                         -- JSON
    lighting TEXT,                      -- JSON: Mutagen CellLighting (XCLL)
    lighting_template TEXT,             -- FormKey string ("0300E2:Fallout4.esm") of the LTMP lighting template; NULL when unset
    encounter_zone TEXT,
    has_water INTEGER DEFAULT 0,        -- cell flag HasWater (0x2): the CK "Has Water" checkbox; interiors only carry water when it is set
    no_lod_water INTEGER DEFAULT 0,     -- cell flag NoLodWater: no distant LOD water over this cell
    water_height REAL,                  -- XCLW raw: 3.4028235E+38 (float max, 0x7F7FFFFF) is the "no value" sentinel; NULL = no XCLW subrecord
    water_type TEXT,                    -- XCWT: WATR form_key overriding the worldspace water type
    water_environment_map TEXT,         -- XWEM: water cubemap path
    water_currents TEXT                 -- JSON [[x,y,z,w],...]: XWCN count + XWCU entries (16 B each), NULL when absent
);

CREATE INDEX IF NOT EXISTS idx_cells_worldspace ON cells(worldspace);
CREATE INDEX IF NOT EXISTS idx_cells_grid ON cells(grid_x, grid_y);
CREATE INDEX IF NOT EXISTS idx_cells_ws_grid ON cells(worldspace, grid_x, grid_y);
CREATE INDEX IF NOT EXISTS idx_cells_wpc ON cells(is_worldspace_persistent_cell);

-- Placed objects in cells
CREATE TABLE IF NOT EXISTS placed_objects (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    cell_form_key TEXT REFERENCES cells(form_key),
    base_object TEXT NOT NULL,          -- What object is placed
    object_type TEXT NOT NULL,          -- Type of placement (PlacedNpc, PlacedObject, etc.)
    is_persistent INTEGER DEFAULT 0,
    position_x REAL,
    position_y REAL,
    position_z REAL,
    rotation_x REAL,
    rotation_y REAL,
    rotation_z REAL,
    scale REAL DEFAULT 1.0,
    is_initially_disabled INTEGER DEFAULT 0,
    enable_parent TEXT,
    enable_parent_opposite INTEGER DEFAULT 0,
    initially_hidden INTEGER DEFAULT 0,  -- resolved initial enable state (InitiallyDisabled + XESP chain); the engine's spawn filter
    is_in_precombined INTEGER DEFAULT 0,
    has_primitive INTEGER DEFAULT 0,    -- REFR has an XPRM subrecord: trigger volume / sound zone / fog volume
    material_swap TEXT,                 -- XMSP: MSWP form_key overriding the base record's swap
    radius_override REAL,               -- XRDS: radius of a light ref, NULL when absent
    light_fov_pm REAL,                  -- XLIG: FOV 90 +/-, NULL when the ref has no XLIG
    light_fade_pm REAL,                 -- XLIG: fade 1 +/-
    light_end_distance_cap REAL,        -- XLIG: end distance cap
    light_shadow_depth_bias REAL,       -- XLIG: shadow depth bias
    light_near_clip REAL,               -- XLIG: near clip
    light_volumetric_intensity REAL,    -- XLIG: volumetric intensity
    record_flags INTEGER,               -- raw major record flags (CastsShadows 0x200, NeverFades 0x10000, ...)
    ragdoll_pose BLOB,                  -- XRGD: raw N x 28-byte ragdoll pose, NULL when absent
    water_currents TEXT,                -- JSON [[x,y,z,w],...]: XWCN count + XWCU entries (16 B each), NULL when absent
    item_count INTEGER,                 -- XCNT: stack count of the reference, NULL when absent
    owner TEXT,                         -- effective owner form_key (NPC or faction): the ref's XOWN, else the cell's; NULL when unowned
    leveled_item TEXT,                  -- XLIB: leveled item form_key the ref stands for, NULL when absent
    lock_level INTEGER,                 -- XLOC: raw lock level byte, NULL when the ref has no XLOC
    lock_key TEXT,                      -- XLOC: key form_key, NULL when the ref has no XLOC or names no key
    lock_flags INTEGER,                 -- XLOC: flag byte as the record library numbers it (LeveledLock is 0x1 there, raw leveled locks hold 4), NULL when the ref has no XLOC
    owner_rank INTEGER,                 -- XRNK: faction rank the owner requires (the ref's own, else its cell's when the ref has no XOWN), NULL when absent
    extra_data TEXT                     -- JSON
);

CREATE INDEX IF NOT EXISTS idx_placed_cell ON placed_objects(cell_form_key);
CREATE INDEX IF NOT EXISTS idx_placed_base ON placed_objects(base_object);

-- Teleport-door destinations (REFR XTEL). One row per source door REFR. Read only on
-- door activation (cold path), never during cell streaming -- a side table so the hot
-- placed_objects read stays narrow. destination_ref resolves to placed_objects.cell_form_key
-- -> cells (is_interior / worldspace) at load time. destination_ref is intentionally NOT a
-- foreign key: it is resolved across separate CellProcessor passes (the destination door
-- usually lives in a different cell, inserted by a later pass), and may be a deleted/absent
-- ref the engine then simply drops. The dest position/rotation are always written (Mutagen
-- P3Float, never null), so they are NOT NULL.
CREATE TABLE IF NOT EXISTS placed_teleports (
    source_ref      TEXT PRIMARY KEY REFERENCES placed_objects(form_key),
    destination_ref TEXT NOT NULL,
    dest_position_x REAL NOT NULL,
    dest_position_y REAL NOT NULL,
    dest_position_z REAL NOT NULL,
    dest_rotation_x REAL NOT NULL,
    dest_rotation_y REAL NOT NULL,
    dest_rotation_z REAL NOT NULL,
    flags           INTEGER NOT NULL DEFAULT 0   -- XTEL flags: 1 no alarm, 2 no load screen, 4 relative position
);

CREATE INDEX IF NOT EXISTS idx_teleports_dest ON placed_teleports(destination_ref);

-- ============================================
-- CHARACTERS
-- ============================================

-- NPCs
CREATE TABLE IF NOT EXISTS npcs (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    race TEXT,
    class TEXT,
    voice_type TEXT,
    health INTEGER,
    magicka INTEGER,
    stamina INTEGER,
    level INTEGER,
    disposition INTEGER,
    aggression INTEGER,
    confidence INTEGER,
    flags TEXT,                         -- JSON
    appearance TEXT,                    -- JSON: Face morphs, hair, etc.
    ai_data TEXT,                       -- JSON
    template TEXT,                      -- TPLT: NPC_ or LVLN form_key the actor takes data from
    template_flags INTEGER,             -- ACBS template flags: which slots the actor inherits (Traits 0x1, Stats 0x2, Factions 0x4, Spell list 0x8, AI data 0x10, AI packages 0x20, Model or animation 0x40, Base data 0x80, Inventory 0x100, Script 0x200, Default package list 0x400, Attack data 0x800, Keywords 0x1000)
    keywords TEXT                       -- JSON: KWDA form_keys
);

CREATE INDEX IF NOT EXISTS idx_npcs_race ON npcs(race);
CREATE INDEX IF NOT EXISTS idx_npcs_class ON npcs(class);

-- Faction memberships of an NPC (its faction list)
CREATE TABLE IF NOT EXISTS npc_factions (
    npc TEXT NOT NULL,                  -- npcs.form_key
    faction TEXT NOT NULL,              -- factions.form_key
    rank INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_npc_factions_npc ON npc_factions(npc);

-- TPTA: the actor each template slot of an NPC names; slots whose entry is null have no row.
-- npcs.template_flags decides whether a slot is inherited, and the entry here gives the template for that slot.
-- Open question: whether a slot flagged as inherited with a null entry falls back to npcs.template (TPLT). Decide from real data.
-- slot: 0 Traits, 1 Stats, 2 Factions, 3 Spell list, 4 AI data, 5 AI packages, 6 Model or animation, 7 Base data,
-- 8 Inventory, 9 Script, 10 Default package list, 11 Attack data, 12 Keywords; slot n is flag bit 1 << n.
CREATE TABLE IF NOT EXISTS npc_template_actors (
    npc TEXT NOT NULL,                  -- npcs.form_key
    slot INTEGER NOT NULL,
    template TEXT NOT NULL,             -- NPC_ or LVLN form_key
    PRIMARY KEY (npc, slot)
);
-- Factions
CREATE TABLE IF NOT EXISTS factions (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    flags TEXT,                         -- JSON
    ranks TEXT                          -- JSON
);

-- ============================================
-- RACES & CHARACTER CUSTOMIZATION
-- ============================================

CREATE TABLE IF NOT EXISTS races (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    description TEXT,
    spells TEXT,                        -- JSON
    skin TEXT,
    body_data TEXT,                     -- JSON
    flags TEXT,                         -- JSON
    starting_stats TEXT,                -- JSON
    size TEXT,                          -- JSON: Height, weight
    template_race TEXT,                 -- subgraph template race (SRAC)
    additive_race TEXT,                 -- subgraph additive race (SADD)
    behavior_graph TEXT,                -- JSON {"male": path, "female": path}: behavior graph of each sex, absent key = none
    armor_race TEXT,                    -- race whose armor this race wears (RNAM)
    skeleton_male TEXT,                 -- lower-case skeleton model path
    skeleton_female TEXT,
    movt_walk TEXT,                     -- default movement type (movement_types form key)
    movt_sneak TEXT,
    height_male REAL,
    height_female REAL
);

-- Animation subgraphs of a race, in record order. role: MT, Weapon, Furniture, Idle, Pipboy; perspective: First, Third.
-- Paths are kept exactly as authored.
CREATE TABLE IF NOT EXISTS race_subgraphs (
    race TEXT NOT NULL,                 -- races.form_key
    ordinal INTEGER NOT NULL,
    role TEXT,
    perspective TEXT,
    behavior_graph TEXT,
    actor_keywords TEXT,                -- JSON array of keyword form keys
    target_keywords TEXT,               -- JSON array of keyword form keys
    anim_paths TEXT,                    -- JSON array of animation directory paths
    PRIMARY KEY (race, ordinal)
);

-- ============================================
-- ITEMS
-- ============================================

-- Base items table (for common fields)
CREATE TABLE IF NOT EXISTS items (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    item_type TEXT NOT NULL,            -- WEAP, ARMO, MISC, etc.
    editor_id TEXT,
    name TEXT,
    value INTEGER DEFAULT 0,
    weight REAL DEFAULT 0,
    model_path TEXT,
    pickup_sound TEXT,
    drop_sound TEXT,
    keywords TEXT,                      -- JSON
    is_marker INTEGER DEFAULT 0         -- model path under markers\: editor-only stand-in, never rendered in-game
);

-- Components a misc item is made of (CVPA)
CREATE TABLE IF NOT EXISTS misc_components (
    form_key TEXT NOT NULL,             -- items.form_key of the MISC
    component TEXT NOT NULL,            -- form_key of the component
    count INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_misc_components_item ON misc_components(form_key);

CREATE INDEX IF NOT EXISTS idx_items_type ON items(item_type);
CREATE INDEX IF NOT EXISTS idx_items_name ON items(name);

-- Weapons (extends items)
CREATE TABLE IF NOT EXISTS weapons (
    form_key TEXT PRIMARY KEY REFERENCES items(form_key),
    weapon_type TEXT,
    damage INTEGER,
    attack_speed REAL,
    reach REAL,
    crit_damage INTEGER,
    crit_multiplier REAL,
    ammo_type TEXT,
    magazine_size INTEGER,
    fire_rate REAL,
    range REAL,
    accuracy REAL,
    aim_model TEXT,
    enchantment TEXT,
    template TEXT,
    default_mods TEXT,                  -- JSON array of OMOD form keys (default object-template combination)
    object_template TEXT,               -- JSON array of every object-template combination
    fp_model_path TEXT,                 -- lower-case first-person model
    equip_sound TEXT,
    unequip_sound TEXT,
    equip_fast_sound TEXT,
    equipment_type TEXT
);

-- Armor (extends items)
CREATE TABLE IF NOT EXISTS armors (
    form_key TEXT PRIMARY KEY REFERENCES items(form_key),
    armor_rating INTEGER,
    body_slot INTEGER,
    armor_type TEXT,                    -- Light, Heavy, Clothing
    race TEXT,
    enchantment TEXT,
    template TEXT,
    default_mods TEXT,                  -- JSON array of OMOD form keys (default object-template combination)
    object_template TEXT                -- JSON array of every object-template combination
);

-- Armor addons an armor is worn through (ARMO Armature list), in record order
CREATE TABLE IF NOT EXISTS armor_addon_links (
    armor TEXT NOT NULL,                -- armors.form_key
    ordinal INTEGER NOT NULL,           -- index of the entry in the record's Armature list; empty entries leave a gap
    addon TEXT NOT NULL,                -- armor_addons.form_key
    addon_index INTEGER,                -- the Armature entry's own index, NULL when absent
    PRIMARY KEY (armor, ordinal)
);

-- Armor addons (ARMA): the models an armor shows per race and sex, third and first person
CREATE TABLE IF NOT EXISTS armor_addons (
    form_key TEXT PRIMARY KEY,
    editor_id TEXT,
    race TEXT,
    additional_races TEXT,              -- JSON array of race form keys
    biped_slots INTEGER,                -- first-person biped object flag bits
    male_model TEXT,                    -- lower-case model paths
    female_model TEXT,
    male_fp_model TEXT,
    female_fp_model TEXT,
    priority_male INTEGER,
    priority_female INTEGER,
    skin_texture_male TEXT,             -- texture set form keys
    skin_texture_female TEXT
);

-- Object modifications (weapon/armor mods)
CREATE TABLE IF NOT EXISTS object_modifications (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    mod_type TEXT,
    target_type TEXT,                   -- WEAP, ARMO
    attach_point TEXT,
    includes TEXT,                      -- JSON: Modifications included
    properties TEXT,                    -- JSON: Stat changes
    model_path TEXT,                    -- lower-case Meshes-relative .nif path, NULL for null mods
    attach_point_name TEXT,             -- editor id of the attach point keyword
    attach_parent_slots TEXT            -- JSON array of keyword editor ids
);

-- ============================================
-- QUESTS
-- ============================================

CREATE TABLE IF NOT EXISTS quests (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    priority INTEGER NOT NULL,          -- DNAM priority
    quest_type TEXT,                    -- DNAM type name: None, MainQuest, BrotherhoodOfSteel, Institute, Minutemen, Railroad, Misc, SideQuests, DLC01..DLC07
    flags INTEGER NOT NULL,             -- raw DNAM flags: 1 start game enabled, 2 completed, 4 add idle topic to hello, 8 allow repeated stages, 0x10 starts enabled, 0x20 displays in HUD, 0x40 failed, 0x80 stage wait, 0x100 run once, 0x200 exclude from dialogue export, 0x400 warn on alias fill failure, 0x800 active, 0x1000 repeats conditions, 0x2000 keep instance, 0x4000 want dormant, 0x8000 has dialogue data
    event TEXT,                         -- ENAM, the four-character story event type; NULL when the quest has none
    quest_group TEXT                    -- GNAM, a keyword (Mutagen: QuestGroup); NULL when the quest has none
);

CREATE TABLE IF NOT EXISTS quest_text_globals (
    quest TEXT NOT NULL REFERENCES quests(form_key),
    ord INTEGER NOT NULL,
    global TEXT NOT NULL,               -- QTGL: global whose value the quest's text tokens read
    PRIMARY KEY (quest, ord)
);

CREATE TABLE IF NOT EXISTS quest_stages (
    quest TEXT NOT NULL REFERENCES quests(form_key),
    stage INTEGER NOT NULL,             -- the stage index
    flags INTEGER NOT NULL,             -- raw stage flags: 2 run on start (startup stage), 4 run on stop (shutdown stage), 8 keep instance data from here on
    PRIMARY KEY (quest, stage)
);

CREATE TABLE IF NOT EXISTS quest_log_entries (
    id INTEGER PRIMARY KEY,
    quest TEXT NOT NULL REFERENCES quests(form_key),
    stage INTEGER NOT NULL,
    entry_index INTEGER NOT NULL,       -- 0-based position among the log entries of the stage, in record order
    flags INTEGER NOT NULL,             -- raw log entry flags (0 when the entry has none): 1 complete quest, 2 fail quest
    text TEXT,                          -- CNAM, NULL when the entry has no text
    next_quest TEXT,                    -- NULL when the entry names no next quest
    UNIQUE (quest, stage, entry_index)
);

CREATE TABLE IF NOT EXISTS quest_objectives (
    quest TEXT NOT NULL REFERENCES quests(form_key),
    objective INTEGER NOT NULL,         -- the objective index
    flags INTEGER NOT NULL,             -- raw objective flags (0 when the objective has none): 1 or with previous, 2 no stats tracking
    text TEXT,                          -- NNAM, NULL when the objective has no text
    PRIMARY KEY (quest, objective)
);

CREATE TABLE IF NOT EXISTS quest_objective_targets (
    id INTEGER PRIMARY KEY,
    quest TEXT NOT NULL REFERENCES quests(form_key),
    objective INTEGER NOT NULL,
    ord INTEGER NOT NULL,               -- 0-based position among the targets of the objective
    alias INTEGER NOT NULL,             -- alias id the target points at
    flags INTEGER NOT NULL,             -- raw target flags: 1 compass marker ignores locks, 2 hostile, 4 use straight line pathing
    keyword TEXT,                       -- NULL when the target names no keyword
    UNIQUE (quest, objective, ord)
);

-- One row per alias. fill_type names the one fill shape the alias carries:
--   forced (ALFR), unique_actor (ALUA), location_alias_ref (ALFA: a reference alias finds a reference of ref_type in a location alias),
--   specific_location, alias_location (a location alias takes the location of a reference alias, narrowed by a keyword),
--   near_alias (ALNT is its type), from_event, create (ALCA, ALCL), external, conditions (no shape, only fill conditions),
--   none (no shape and no conditions).
-- location_alias holds the alias id named by location_alias_ref and by alias_location; the columns of every other shape stay NULL.
-- kind is reference, location or collection. A collection alias is a reference alias that the data marks as a collection: it is one row,
-- with the fill of its reference alias block, and max_initial_fill is the count of its marker.
CREATE TABLE IF NOT EXISTS quest_aliases (
    id INTEGER PRIMARY KEY,
    quest TEXT NOT NULL REFERENCES quests(form_key),
    alias_id INTEGER NOT NULL,          -- the id scripts and objective targets use
    ord INTEGER NOT NULL,               -- 0-based position among the aliases of the quest, in record order
    kind TEXT NOT NULL,                 -- reference, location, collection
    name TEXT,                          -- NULL when the alias has none
    flags INTEGER,                      -- raw FNAM flags; 1 reserves location or reference, 2 optional, 4 quest object, 8 allow reuse in quest, 0x10 allow dead, 0x20 matching ref in loaded area, 0x40 essential, 0x80 allow disabled, 0x100 stores text, 0x200 allow reserved, 0x400 protected, 0x800 forced by aliases, 0x1000 allow destroyed, 0x2000 matching ref closest, 0x4000 uses stored text, 0x8000 initially disabled, 0x10000 allow cleared, 0x20000 clear names when removed; higher bits are stored but unnamed
    fill_type TEXT NOT NULL,
    forced_ref TEXT,                    -- ALFR
    unique_actor TEXT,                  -- ALUA
    specific_location TEXT,
    location_alias INTEGER,             -- ALFA, or the reference alias of alias_location
    location_keyword TEXT,              -- the keyword of the same shape
    ref_type TEXT,                      -- ALRT of location_alias_ref
    near_alias INTEGER,
    near_type INTEGER,                  -- raw ALNT
    event TEXT,                         -- four-character event type
    event_data BLOB,
    external_quest TEXT,
    external_alias INTEGER,
    create_object TEXT,
    create_alias INTEGER,               -- ALCA alias id
    create_mode INTEGER,                -- raw ALCA mode: 0 at, 0x8000 in
    create_level INTEGER,               -- raw ALCL
    closest_to_alias INTEGER,           -- the alias the match is closest to, independent of the fill shape
    force_into_alias INTEGER,           -- the alias the filled reference is forced into
    display_name TEXT,                  -- message form key
    max_initial_fill INTEGER,           -- the marker count of a collection alias, otherwise NULL
    UNIQUE (quest, alias_id)
);

CREATE INDEX IF NOT EXISTS idx_quest_aliases_quest ON quest_aliases(quest);

-- Forms an alias hands to the reference it fills. kind is one of: package (PackageData), faction, keyword, item (count set), spell,
-- voice_type (the alias voice type list), forced_voice, death_item, spectator_override_list, observe_dead_body_override_list,
-- guard_warn_override_list, combat_override_list. count is NULL except for item.
CREATE TABLE IF NOT EXISTS quest_alias_forms (
    alias_row INTEGER NOT NULL REFERENCES quest_aliases(id),
    kind TEXT NOT NULL,
    ord INTEGER NOT NULL,
    form TEXT NOT NULL,
    count INTEGER,
    PRIMARY KEY (alias_row, kind, ord)
);

CREATE TABLE IF NOT EXISTS quest_alias_linked_aliases (
    alias_row INTEGER NOT NULL REFERENCES quest_aliases(id),
    ord INTEGER NOT NULL,
    keyword TEXT,                       -- NULL for the link with no keyword
    linked_alias INTEGER NOT NULL,
    PRIMARY KEY (alias_row, ord)
);

CREATE TABLE IF NOT EXISTS quest_dialogue_conditions (
    quest TEXT NOT NULL REFERENCES quests(form_key),
    -- CTDA block of the quest record: the conditions of its dialogue
    ord INTEGER NOT NULL,
    function INTEGER NOT NULL,          -- condition function index
    compare_op INTEGER NOT NULL,        -- 0 ==, 1 !=, 2 >, 3 >=, 4 <, 5 <=
    or_flag INTEGER NOT NULL,           -- 1 when this condition is OR-ed with the next
    flags INTEGER NOT NULL DEFAULT 0,   -- other CTDA type bits: 2 parameters use aliases, 8 use pack data, 16 swap subject and target
    compare_value REAL,                 -- set for a literal comparison
    compare_global TEXT,                -- set instead when the comparison value is a global form key
    run_on INTEGER NOT NULL,            -- 0 Subject, 1 Target, 2 Reference, ...
    reference TEXT,
    param1_num INTEGER,
    param1_record TEXT,
    param1_string TEXT,
    param2_num INTEGER,
    param2_record TEXT,
    param2_string TEXT,
    param3 INTEGER,
    PRIMARY KEY (quest, ord)
);

CREATE TABLE IF NOT EXISTS quest_event_conditions (
    quest TEXT NOT NULL REFERENCES quests(form_key),
    -- CTDA block after the quest's NEXT marker (Mutagen: UnusedConditions)
    ord INTEGER NOT NULL,
    function INTEGER NOT NULL,          -- condition function index
    compare_op INTEGER NOT NULL,        -- 0 ==, 1 !=, 2 >, 3 >=, 4 <, 5 <=
    or_flag INTEGER NOT NULL,           -- 1 when this condition is OR-ed with the next
    flags INTEGER NOT NULL DEFAULT 0,   -- other CTDA type bits: 2 parameters use aliases, 8 use pack data, 16 swap subject and target
    compare_value REAL,                 -- set for a literal comparison
    compare_global TEXT,                -- set instead when the comparison value is a global form key
    run_on INTEGER NOT NULL,            -- 0 Subject, 1 Target, 2 Reference, ...
    reference TEXT,
    param1_num INTEGER,
    param1_record TEXT,
    param1_string TEXT,
    param2_num INTEGER,
    param2_record TEXT,
    param2_string TEXT,
    param3 INTEGER,
    PRIMARY KEY (quest, ord)
);

CREATE TABLE IF NOT EXISTS quest_log_entry_conditions (
    entry INTEGER NOT NULL REFERENCES quest_log_entries(id),
    ord INTEGER NOT NULL,
    function INTEGER NOT NULL,          -- condition function index
    compare_op INTEGER NOT NULL,        -- 0 ==, 1 !=, 2 >, 3 >=, 4 <, 5 <=
    or_flag INTEGER NOT NULL,           -- 1 when this condition is OR-ed with the next
    flags INTEGER NOT NULL DEFAULT 0,   -- other CTDA type bits: 2 parameters use aliases, 8 use pack data, 16 swap subject and target
    compare_value REAL,                 -- set for a literal comparison
    compare_global TEXT,                -- set instead when the comparison value is a global form key
    run_on INTEGER NOT NULL,            -- 0 Subject, 1 Target, 2 Reference, ...
    reference TEXT,
    param1_num INTEGER,
    param1_record TEXT,
    param1_string TEXT,
    param2_num INTEGER,
    param2_record TEXT,
    param2_string TEXT,
    param3 INTEGER,
    PRIMARY KEY (entry, ord)
);

CREATE TABLE IF NOT EXISTS quest_objective_target_conditions (
    target INTEGER NOT NULL REFERENCES quest_objective_targets(id),
    ord INTEGER NOT NULL,
    function INTEGER NOT NULL,          -- condition function index
    compare_op INTEGER NOT NULL,        -- 0 ==, 1 !=, 2 >, 3 >=, 4 <, 5 <=
    or_flag INTEGER NOT NULL,           -- 1 when this condition is OR-ed with the next
    flags INTEGER NOT NULL DEFAULT 0,   -- other CTDA type bits: 2 parameters use aliases, 8 use pack data, 16 swap subject and target
    compare_value REAL,                 -- set for a literal comparison
    compare_global TEXT,                -- set instead when the comparison value is a global form key
    run_on INTEGER NOT NULL,            -- 0 Subject, 1 Target, 2 Reference, ...
    reference TEXT,
    param1_num INTEGER,
    param1_record TEXT,
    param1_string TEXT,
    param2_num INTEGER,
    param2_record TEXT,
    param2_string TEXT,
    param3 INTEGER,
    PRIMARY KEY (target, ord)
);

CREATE TABLE IF NOT EXISTS quest_alias_conditions (
    alias_row INTEGER NOT NULL REFERENCES quest_aliases(id),
    ord INTEGER NOT NULL,
    function INTEGER NOT NULL,          -- condition function index
    compare_op INTEGER NOT NULL,        -- 0 ==, 1 !=, 2 >, 3 >=, 4 <, 5 <=
    or_flag INTEGER NOT NULL,           -- 1 when this condition is OR-ed with the next
    flags INTEGER NOT NULL DEFAULT 0,   -- other CTDA type bits: 2 parameters use aliases, 8 use pack data, 16 swap subject and target
    compare_value REAL,                 -- set for a literal comparison
    compare_global TEXT,                -- set instead when the comparison value is a global form key
    run_on INTEGER NOT NULL,            -- 0 Subject, 1 Target, 2 Reference, ...
    reference TEXT,
    param1_num INTEGER,
    param1_record TEXT,
    param1_string TEXT,
    param2_num INTEGER,
    param2_record TEXT,
    param2_string TEXT,
    param3 INTEGER,
    PRIMARY KEY (alias_row, ord)
);

-- Story manager nodes, one row per SMEN, SMBN and SMQN record. kind is event, branch or quest.
-- parent is NULL for an event node (its stored parent is a fixed id that is no record). previous_sibling is the stored link, which may
-- name a node of another parent. flags and quest_flags are raw: flags 1 random, 2 warn if no child quest started; quest_flags 1 do all
-- before repeating, 2 shares event, 4 num quests to run (quest nodes only). event is the four-character event code of an event node.
CREATE TABLE IF NOT EXISTS story_manager_nodes (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    kind TEXT NOT NULL,
    parent TEXT,
    previous_sibling TEXT,
    flags INTEGER NOT NULL,
    quest_flags INTEGER,
    max_concurrent_quests INTEGER,      -- XNAM; 0 when the node sets none
    max_quests_to_run INTEGER,          -- quest nodes
    hours_until_reset REAL,             -- quest nodes, HNAM as stored in the file (the same unit as story_manager_node_quests.hours_until_reset)
    event TEXT
);

CREATE TABLE IF NOT EXISTS story_manager_node_quests (
    node TEXT NOT NULL REFERENCES story_manager_nodes(form_key),
    ord INTEGER NOT NULL,
    quest TEXT NOT NULL REFERENCES quests(form_key),
    flags INTEGER,                      -- NULL when the entry has none
    hours_until_reset REAL,             -- RNAM as stored in the file, NULL when the entry has none. Mutagen reports RNAM divided by 24; the installer multiplies that back
    PRIMARY KEY (node, ord)
);

CREATE TABLE IF NOT EXISTS story_manager_node_conditions (
    node TEXT NOT NULL REFERENCES story_manager_nodes(form_key),
    ord INTEGER NOT NULL,
    function INTEGER NOT NULL,          -- condition function index
    compare_op INTEGER NOT NULL,        -- 0 ==, 1 !=, 2 >, 3 >=, 4 <, 5 <=
    or_flag INTEGER NOT NULL,           -- 1 when this condition is OR-ed with the next
    flags INTEGER NOT NULL DEFAULT 0,   -- other CTDA type bits: 2 parameters use aliases, 8 use pack data, 16 swap subject and target
    compare_value REAL,                 -- set for a literal comparison
    compare_global TEXT,                -- set instead when the comparison value is a global form key
    run_on INTEGER NOT NULL,            -- 0 Subject, 1 Target, 2 Reference, ...
    reference TEXT,
    param1_num INTEGER,                 -- GetEventData: the event function in the low 16 bits, two ASCII characters naming the event member in the high 16 bits
    param1_record TEXT,
    param1_string TEXT,
    param2_num INTEGER,
    param2_record TEXT,
    param2_string TEXT,
    param3 INTEGER,
    PRIMARY KEY (node, ord)
);

-- XLRT of a placed reference: the location reference types the reference stands for.
CREATE TABLE IF NOT EXISTS placed_location_ref_types (
    ref TEXT NOT NULL,
    ord INTEGER NOT NULL,
    ref_type TEXT NOT NULL,
    PRIMARY KEY (ref, ord)
);

-- XPRM of every kept REFR: the volume a trigger, sound zone, fog or sandbox-location reference describes.
-- The volume is centred on the reference's own position and oriented by its rotation (placed_objects, Bethesda space, rotation in radians).
CREATE TABLE IF NOT EXISTS placed_primitives (
    ref TEXT PRIMARY KEY,               -- placed_objects.form_key
    type INTEGER NOT NULL,              -- 0 none, 1 box, 2 sphere, 3 plane, 4 line, 5 ellipsoid
    bounds_x REAL NOT NULL,             -- XPRM Bounds in game units as the plugin reader gives them: twice the raw value on every axis, so a box's full edge length and a sphere's diameter (halved by the engine)
    bounds_y REAL NOT NULL,
    bounds_z REAL NOT NULL,
    color_r INTEGER NOT NULL,           -- editor display colour, 0..255
    color_g INTEGER NOT NULL,
    color_b INTEGER NOT NULL,
    unknown REAL NOT NULL,              -- the float after the colour (xEdit: Unknown); meaning not documented
    collision_layer INTEGER             -- XTRI: the index of the COLL collision layer (collision_layers.layer_index) the primitive is on; NULL when the reference carries none
);

-- The reference lists of a location (LCTN). list is static (ACSR/LCSR/RCSR), unique (ACUN/LCUN/RCUN) or persistent (ACPR/LCPR/RCPR).
-- is_actor is 1 for the actor-cell lists (AC..), 0 for the location-cell lists (LC..) and NULL for the reference-cell lists (RC..).
-- Per list: static fills ref (marker), ref_type, at_location, grid; unique fills actor_base, ref, at_location; persistent fills ref,
-- at_location, grid. The reference-cell lists carry only the reference (static, persistent) or only the actor base (unique).
-- grid_x and grid_y are (32767, 32767) for an entry whose reference lies in an interior cell, which has no grid.
CREATE TABLE IF NOT EXISTS location_ref_entries (
    id INTEGER PRIMARY KEY,
    location TEXT NOT NULL REFERENCES locations(form_key),
    list TEXT NOT NULL,
    ord INTEGER NOT NULL,               -- 0-based position inside its subrecord list
    is_actor INTEGER,
    ref TEXT,
    ref_type TEXT,
    at_location TEXT,
    grid_x INTEGER,
    grid_y INTEGER,
    actor_base TEXT
);

CREATE INDEX IF NOT EXISTS idx_location_ref_entries_location ON location_ref_entries(location);

-- ============================================
-- MAGIC & EFFECTS
-- ============================================

CREATE TABLE IF NOT EXISTS magic_effects (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    description TEXT,
    base_cost REAL,
    archetype TEXT,
    resist_value TEXT,
    flags TEXT,                         -- JSON
    properties TEXT                     -- JSON
);

CREATE TABLE IF NOT EXISTS spells (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    spell_type TEXT,
    cast_type TEXT,
    delivery TEXT,
    charge_time REAL,
    cast_duration REAL,
    range REAL,
    flags TEXT                          -- JSON
);

CREATE TABLE IF NOT EXISTS perks (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    description TEXT,
    perk_type TEXT,
    next_perk TEXT,
    flags TEXT,                         -- JSON
    conditions TEXT,                    -- JSON
    effects TEXT,                       -- JSON
    level INTEGER,                      -- player level this rank requires
    num_ranks INTEGER,                  -- as authored; unreliable, count ranks by walking next_perk from first_rank
    playable INTEGER,                   -- 0/1
    hidden INTEGER,                     -- 0/1
    swf_path TEXT,                      -- Vault Boy movie, Interface-relative: as authored, or derived from the form id for chart perks without one
    first_rank TEXT                     -- form key of the first rank of this record's rank chain (the record itself for a first rank)
);

-- Perk chart placement: one row per chart perk, keyed by the first-rank record (perks.first_rank = perks.form_key).
CREATE TABLE IF NOT EXISTS perk_chart (
    perk TEXT PRIMARY KEY REFERENCES perks(form_key),
    special TEXT NOT NULL CHECK (special IN ('strength', 'perception', 'endurance', 'charisma', 'intelligence', 'agility', 'luck')),
    required_special INTEGER NOT NULL CHECK (required_special BETWEEN 1 AND 10)
);

-- The seven SPECIAL attribute records (AVIF): the name and description the Pip-Boy shows.
CREATE TABLE IF NOT EXISTS special_attributes (
    special TEXT PRIMARY KEY CHECK (special IN ('strength', 'perception', 'endurance', 'charisma', 'intelligence', 'agility', 'luck')),
    form_key TEXT NOT NULL REFERENCES actor_value_informations(form_key),
    name TEXT,
    description TEXT
);

-- ============================================
-- AUDIO
-- ============================================

CREATE TABLE IF NOT EXISTS sound_descriptors (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    category TEXT,                      -- GNAM sound category form key
    output_model TEXT,
    alternate_sounds TEXT,              -- JSON
    sound_files TEXT,                   -- JSON array of the ANAM paths in file order
    descriptor_type INTEGER,            -- CNAM u32: 0x1EEF540A Standard, 0x54651A43 Compound, 0xED157AE3 Autoweapon
    base_descriptor TEXT,               -- Autoweapon only: the 4-byte BNAM descriptor
    freq_shift_pct INTEGER,             -- Standard BNAM s8
    freq_variance_pct INTEGER,          -- Standard BNAM s8
    priority INTEGER,                   -- Standard BNAM u8
    db_variance INTEGER,                -- Standard BNAM u8
    static_attenuation_centidb INTEGER, -- Standard BNAM u16, hundredths of a decibel
    looping_flags INTEGER               -- LNAM u32 as stored (little-endian): byte 0 unknown, byte 1 looping type, byte 2 sidechain, byte 3 rumble send
);

CREATE TABLE IF NOT EXISTS sound_descriptor_children (
    descriptor TEXT NOT NULL,           -- sound_descriptors.form_key of the compound descriptor
    ord INTEGER NOT NULL,               -- position in the DNAM list
    child TEXT NOT NULL,                -- sound_descriptors.form_key
    PRIMARY KEY (descriptor, ord)
);

CREATE TABLE IF NOT EXISTS sound_descriptor_conditions (
    descriptor TEXT NOT NULL,           -- sound_descriptors.form_key
    ord INTEGER NOT NULL,
    function INTEGER NOT NULL,
    compare_op INTEGER NOT NULL,
    or_flag INTEGER NOT NULL,
    flags INTEGER NOT NULL DEFAULT 0,
    compare_value REAL,
    compare_global TEXT,
    run_on INTEGER NOT NULL,
    reference TEXT,
    param1_num INTEGER,
    param1_record TEXT,
    param1_string TEXT,
    param2_num INTEGER,
    param2_record TEXT,
    param2_string TEXT,
    param3 INTEGER,
    PRIMARY KEY (descriptor, ord)
);

CREATE TABLE IF NOT EXISTS footstep_set_entries (
    set_key TEXT NOT NULL,              -- footstep_sets.form_key
    gait TEXT NOT NULL,                 -- walk, run, sprint, sneak, swim
    ord INTEGER NOT NULL,               -- position inside the gait group
    footstep TEXT NOT NULL,             -- footsteps.form_key
    PRIMARY KEY (set_key, gait, ord)
);

CREATE TABLE IF NOT EXISTS footsteps (
    form_key TEXT PRIMARY KEY,
    editor_id TEXT,
    tag TEXT,                           -- ANAM animation event name
    impact_data_set TEXT                -- DATA impact_data_sets.form_key
);

CREATE TABLE IF NOT EXISTS impact_data_set_entries (
    set_key TEXT NOT NULL,              -- impact_data_sets.form_key
    ord INTEGER NOT NULL,
    material TEXT NOT NULL,             -- material_types.form_key
    impact TEXT NOT NULL,               -- impacts.form_key
    PRIMARY KEY (set_key, ord)
);

CREATE TABLE IF NOT EXISTS impacts (
    form_key TEXT PRIMARY KEY,
    editor_id TEXT,
    player_sound TEXT,                  -- NAM1 sound_descriptors.form_key
    npc_sound TEXT                      -- SNAM sound_descriptors.form_key
);

CREATE TABLE IF NOT EXISTS default_object_slots (
    manager TEXT NOT NULL,              -- default_object_managers.form_key
    slot TEXT NOT NULL,                 -- four-character key such as DFTS
    target TEXT,                        -- form key; NULL when the slot is empty
    PRIMARY KEY (manager, slot)
);

-- Ambient music: blobs, flag layouts and the engine's reading rules.
CREATE TABLE IF NOT EXISTS music_types (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    flags INTEGER,                      -- raw MUSC FNAM bit set
    priority INTEGER,                   -- PNAM: lower number wins
    ducking_centidb INTEGER,            -- PNAM: raw u16, hundredths of a decibel
    fade_seconds REAL                   -- WNAM
);

CREATE TABLE IF NOT EXISTS music_type_tracks (
    music_type TEXT NOT NULL REFERENCES music_types(form_key),
    ord INTEGER NOT NULL,               -- position in the TNAM list; the same track may repeat
    track TEXT NOT NULL REFERENCES music_tracks(form_key),
    PRIMARY KEY (music_type, ord)
);

CREATE TABLE IF NOT EXISTS music_tracks (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    track_type TEXT,                    -- Single, Palette, Silent
    duration REAL,                      -- FLTV seconds
    fade_out REAL,                      -- DNAM seconds
    file_key TEXT,                      -- audio output key of ANAM (Single only), below assets/audio
    anam_path TEXT,                     -- ANAM exactly as the record spells it
    loop_begin REAL,                    -- LNAM loop begin, seconds; the three loop columns are NULL when LNAM is absent
    loop_end REAL,                      -- LNAM loop end, seconds
    loop_count INTEGER                  -- LNAM loop count
);

CREATE TABLE IF NOT EXISTS music_track_layers (
    track TEXT NOT NULL REFERENCES music_tracks(form_key),
    layer INTEGER NOT NULL,             -- 0-based, SNAM split at the null entries
    ord INTEGER NOT NULL,               -- 0-based position inside the layer
    sub_track TEXT NOT NULL REFERENCES music_tracks(form_key),
    PRIMARY KEY (track, layer, ord)
);

CREATE TABLE IF NOT EXISTS music_track_conditions (
    track TEXT NOT NULL REFERENCES music_tracks(form_key),
    ord INTEGER NOT NULL,
    function INTEGER NOT NULL,          -- condition function index
    compare_op INTEGER NOT NULL,        -- 0 ==, 1 !=, 2 >, 3 >=, 4 <, 5 <=
    or_flag INTEGER NOT NULL,           -- 1 when this condition is OR-ed with the next
    flags INTEGER NOT NULL DEFAULT 0,   -- other CTDA type bits: 2 parameters use aliases, 8 use pack data, 16 swap subject and target
    compare_value REAL,                 -- set for a literal comparison
    compare_global TEXT,                -- set instead when the comparison value is a global form key
    run_on INTEGER NOT NULL,            -- 0 Subject, 1 Target, 2 Reference, ...
    reference TEXT,
    param1_num INTEGER,
    param1_record TEXT,
    param1_string TEXT,
    param2_num INTEGER,
    param2_record TEXT,
    param2_string TEXT,
    param3 INTEGER,
    PRIMARY KEY (track, ord)
);

CREATE TABLE IF NOT EXISTS cell_places (
    cell TEXT PRIMARY KEY REFERENCES cells(form_key),
    music_type TEXT,                    -- XCMO, NULL when the cell names no music
    location TEXT                       -- XLCN, NULL when the cell names no location
);

CREATE TABLE IF NOT EXISTS location_music (
    location TEXT PRIMARY KEY REFERENCES locations(form_key),
    music_type TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS worldspace_music (
    worldspace TEXT PRIMARY KEY REFERENCES worldspaces(form_key),
    music_type TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS region_music (
    region TEXT PRIMARY KEY REFERENCES regions(form_key),
    music_type TEXT NOT NULL,           -- RDMO
    priority INTEGER NOT NULL,          -- RDAT priority of the sound block
    override INTEGER NOT NULL,          -- RDAT flags bit 0
    record_order INTEGER NOT NULL       -- 0-based position of the REGN record in the plugin's record order
);

CREATE TABLE IF NOT EXISTS region_areas (
    region TEXT NOT NULL REFERENCES regions(form_key),
    area INTEGER NOT NULL,              -- 0-based RPLI/RPLD pair
    edge_falloff INTEGER,               -- RPLI, raw units
    points BLOB NOT NULL,               -- little-endian f32 x,y pairs, raw units
    PRIMARY KEY (region, area)
);

-- ============================================
-- VISUALS
-- ============================================

CREATE TABLE IF NOT EXISTS texture_sets (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    diffuse TEXT,
    normal TEXT,
    specular TEXT,
    glow TEXT,
    environment_mask TEXT,
    material TEXT,                      -- raw MNAM path (BGSM/BGEM)
    flags TEXT                          -- JSON
);

CREATE TABLE IF NOT EXISTS material_objects (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    model_path TEXT,
    material_file TEXT,                 -- .bgsm or .bgem file path
    properties TEXT                     -- JSON
);

CREATE TABLE IF NOT EXISTS weather (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    precipitation TEXT,
    fog TEXT,                           -- JSON
    fog_scales TEXT,                    -- JSON: NAM4 floats, 4 banks of the 8 times of day
    colors TEXT,                        -- JSON
    image_spaces TEXT,                  -- JSON
    sounds TEXT,                        -- JSON: [{kind, sound}]
    god_rays TEXT,                      -- JSON: GDRY form_key per time of day
    directional_ambient TEXT,           -- JSON
    clouds TEXT,                        -- JSON: textures, layers
    data TEXT                           -- JSON: DATA block
);

-- ============================================
-- GAME SETTINGS
-- ============================================

CREATE TABLE IF NOT EXISTS game_settings (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT UNIQUE,
    value_type TEXT,                    -- int, float, string
    value_int INTEGER,
    value_float REAL,
    value_string TEXT
);

CREATE TABLE IF NOT EXISTS globals (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT UNIQUE,
    value_type TEXT,
    value REAL,
    constant INTEGER                    -- 1 when the record carries the constant flag (record flag 0x40), else 0
);

CREATE TABLE IF NOT EXISTS keywords (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    color TEXT                          -- JSON
);

-- Form lists
CREATE TABLE IF NOT EXISTS form_lists (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    entries TEXT                        -- JSON: Array of FormKeys
);

-- ============================================
-- LOCATIONS
-- ============================================

CREATE TABLE IF NOT EXISTS locations (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    parent_location TEXT REFERENCES locations(form_key),
    faction TEXT,
    keywords TEXT,                      -- JSON
    flags TEXT                          -- JSON
);

CREATE INDEX IF NOT EXISTS idx_locations_parent ON locations(parent_location);

CREATE TABLE IF NOT EXISTS encounter_zones (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    owner_faction TEXT,
    min_level INTEGER,
    max_level INTEGER,
    flags TEXT                          -- JSON
);

-- ============================================
-- STATICS & WORLD OBJECTS
-- ============================================

CREATE TABLE IF NOT EXISTS statics (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    model_path TEXT,
    material_object TEXT,
    has_distant_lod INTEGER DEFAULT 0,
    bounds TEXT,                        -- JSON: min/max coordinates
    alternate_textures TEXT,            -- JSON: [{name, texture_set}] shape→TXST overrides
    is_marker INTEGER DEFAULT 0,        -- ESM major record flag 0x800000: CK-only, never rendered in-game
    lod_model_path TEXT                 -- lod\...\_lod.nif below the meshes folder; backfilled post-conversion from on-disk GLBs
);

CREATE TABLE IF NOT EXISTS static_collections (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    model_path TEXT,                    -- SCOL\<plugin>\CM<8-hex-formid>.nif merged combo mesh
    is_marker INTEGER DEFAULT 0,        -- ESM major record flag 0x800000
    parts TEXT                          -- JSON: Array of static FormKeys with positions
);

CREATE TABLE IF NOT EXISTS movable_statics (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    model_path TEXT,
    destruction_data TEXT,              -- JSON
    is_marker INTEGER DEFAULT 0         -- ESM major record flag 0x800000
);

CREATE TABLE IF NOT EXISTS activators (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    model_path TEXT,
    activation_sound TEXT,
    flags TEXT,                         -- JSON
    is_marker INTEGER DEFAULT 0,        -- ESM major record flag 0x800000
    water_type TEXT                     -- WNAM: WATR form_key of a placed water mesh (NIF with BSWaterShaderProperty)
);

CREATE TABLE IF NOT EXISTS talking_activators (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    model_path TEXT,
    voice_type TEXT,
    object TEXT
);

CREATE TABLE IF NOT EXISTS containers (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    model_path TEXT,
    open_sound TEXT,
    close_sound TEXT,
    flags TEXT,                         -- JSON
    items TEXT,                         -- JSON: Default inventory [{item, count, owner?, owner_global?, owner_rank?, condition?}, ...]
    is_marker INTEGER DEFAULT 0,        -- ESM major record flag 0x800000
    take_all_sound TEXT,                -- form_key of the sound played by Take All, NULL when absent
    filter_list TEXT                    -- form_key of the form list restricting what may be stored, NULL when absent
);

CREATE TABLE IF NOT EXISTS doors (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    model_path TEXT,
    open_sound TEXT,
    close_sound TEXT,
    flags TEXT,                         -- JSON
    is_marker INTEGER DEFAULT 0,        -- ESM major record flag 0x800000
    bounds TEXT,                        -- JSON: min/max coordinates (OBND)
    trigger_bounds TEXT                 -- JSON: min/max coordinates of the model's editor-marker geometry, automatic doors only
);

CREATE TABLE IF NOT EXISTS lights (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    model_path TEXT,
    radius REAL,
    color INTEGER,                      -- RGB packed
    flags INTEGER,                      -- raw DATA flag bits
    fade_value REAL,
    falloff_exponent REAL,
    is_marker INTEGER DEFAULT 0,        -- ESM major record flag 0x800000
    constant REAL,                      -- attenuation: C in 1 - saturate(C + S * (d/r)^E)
    scalar REAL,
    exponent REAL,
    fov REAL,
    near_clip REAL,
    flicker_period REAL,
    flicker_intensity_amplitude REAL,
    flicker_movement_amplitude REAL,
    gobo TEXT,
    lens TEXT,                          -- LENS form_key
    god_rays TEXT,                      -- GDRY form_key
    god_rays_near_clip REAL
);

CREATE TABLE IF NOT EXISTS addon_nodes (
    form_key TEXT PRIMARY KEY,
    editor_id TEXT,
    model_path TEXT,                    -- MODL, lowercased by ModelPathNormalizer
    node_index INTEGER,                 -- DATA, matches BSValueNode value
    light TEXT,                         -- LNAM -> lights.form_key, NULL if none
    sound TEXT,                         -- SNAM form_key, NULL if none
    master_particle_system_cap INTEGER, -- DNAM u16
    flags INTEGER                       -- DNAM u16 raw
);

CREATE TABLE IF NOT EXISTS furniture (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    model_path TEXT,
    furniture_flags TEXT,               -- JSON
    markers TEXT,                       -- JSON: Sit/sleep positions
    is_marker INTEGER DEFAULT 0         -- ESM major record flag 0x800000
);

-- ============================================
-- LANDSCAPE & TEXTURES
-- ============================================


CREATE TABLE IF NOT EXISTS landscape_textures (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    texture_set TEXT,
    material_type TEXT,
    friction INTEGER,
    restitution INTEGER,
    havok_data TEXT                     -- JSON
);

CREATE TABLE IF NOT EXISTS ltex_grasses (
    ltex_form_key TEXT NOT NULL,        -- landscape_textures.form_key
    grass_form_key TEXT NOT NULL,       -- grasses.form_key
    ord INTEGER NOT NULL,               -- GNAM order within the LTEX
    PRIMARY KEY (ltex_form_key, ord)
);

CREATE TABLE IF NOT EXISTS landscapes (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    cell TEXT REFERENCES cells(form_key),
    vertex_height_map BLOB,             -- Binary: 4-byte f32 offset + 1089 i8 deltas (33x33)
    vertex_colors BLOB,                 -- Binary: 3267 bytes (33x33x3 RGB)
    layers BLOB,                        -- Binary: u16 count + per-layer records with raw VTXT alpha
    flags TEXT                          -- JSON
);
CREATE INDEX IF NOT EXISTS idx_landscapes_cell ON landscapes(cell);

-- ============================================
-- LEVELED LISTS
-- ============================================

CREATE TABLE IF NOT EXISTS leveled_items (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    chance_none INTEGER DEFAULT 0,
    flags TEXT,                         -- JSON
    entries TEXT,                       -- JSON: [{ref, level, count, chance_none?}, ...]
    chance_none_global TEXT,            -- LVLG: global form_key standing for the list's chance none, NULL when absent
    max_count INTEGER                   -- LVLM: maximum item count of a roll (0 on most vanilla lists, meaning of 0 unverified), NULL when absent
);

CREATE TABLE IF NOT EXISTS leveled_npcs (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    chance_none INTEGER DEFAULT 0,
    flags TEXT,                         -- JSON
    entries TEXT                        -- JSON: [{ref, level, count}, ...]
);

-- ============================================
-- CRAFTING
-- ============================================

CREATE TABLE IF NOT EXISTS constructible_objects (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    created_object TEXT,                -- FormKey of output item
    created_count INTEGER DEFAULT 1,
    workbench_keyword TEXT,             -- FormKey
    components TEXT                     -- JSON: [{item, count}, ...]
);

CREATE TABLE IF NOT EXISTS components (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    scrap_item TEXT,                    -- FormKey
    scrap_scalar REAL
);

-- ============================================
-- WORLD OBJECTS (plants, etc.)
-- ============================================

CREATE TABLE IF NOT EXISTS flora (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    model_path TEXT,
    harvest_sound TEXT,                 -- FormKey
    ingredient TEXT,                    -- FormKey (what it yields)
    flags TEXT,                         -- JSON
    is_marker INTEGER DEFAULT 0         -- ESM major record flag 0x800000
);

CREATE TABLE IF NOT EXISTS trees (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    model_path TEXT,
    ingredient TEXT,                    -- FormKey
    is_marker INTEGER DEFAULT 0         -- ESM major record flag 0x800000
);

CREATE TABLE IF NOT EXISTS grasses (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    model_path TEXT,
    flags INTEGER,                      -- raw DATA bitfield: 0x1 vertex lighting, 0x2 uniform scaling, 0x4 fit to slope
    density INTEGER,                    -- u8 percent
    min_slope INTEGER,                  -- u8 degrees
    max_slope INTEGER,                  -- u8 degrees
    units_from_water INTEGER,           -- u16
    units_from_water_type INTEGER,      -- raw u32 rule: 0-5 filter by water height, >= 6 no filter
    position_range REAL,
    height_range REAL,
    color_range REAL,
    wave_period REAL
);

-- ============================================
-- NPC SUPPORT TYPES
-- ============================================

CREATE TABLE IF NOT EXISTS classes (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    description TEXT,
    flags TEXT                          -- JSON
);

CREATE TABLE IF NOT EXISTS combat_styles (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    flags TEXT,                         -- JSON
    data TEXT                           -- JSON: all CS sub-records
);

CREATE TABLE IF NOT EXISTS equip_types (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    flags TEXT                          -- JSON
);

CREATE TABLE IF NOT EXISTS voice_types (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    flags TEXT                          -- JSON
);

CREATE TABLE IF NOT EXISTS impact_data_sets (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT
);

CREATE TABLE IF NOT EXISTS explosions (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    model_path TEXT,
    light TEXT,                         -- FormKey
    sound1 TEXT,                        -- FormKey
    sound2 TEXT,                        -- FormKey
    inner_radius REAL,
    outer_radius REAL,
    damage REAL,
    flags TEXT                          -- JSON
);

CREATE TABLE IF NOT EXISTS projectiles (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    model_path TEXT,
    flags TEXT,                         -- JSON
    gravity REAL,
    speed REAL,
    range REAL,
    explosion TEXT,                     -- FormKey
    light TEXT,                         -- FormKey
    muzzle_flash_light TEXT             -- FormKey
);

CREATE TABLE IF NOT EXISTS hazards (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    model_path TEXT,
    radius REAL,
    duration REAL,
    target_limit INTEGER,
    spell TEXT,                         -- FormKey
    light TEXT,                         -- FormKey
    flags TEXT                          -- JSON
);

-- ============================================
-- ENCHANTMENTS / OBJECT EFFECTS
-- ============================================

CREATE TABLE IF NOT EXISTS object_effects (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    flags TEXT,                         -- JSON
    effects TEXT                        -- JSON: [{effect_fk, magnitude, area, duration}]
);

-- ============================================
-- OUTFITS
-- ============================================

CREATE TABLE IF NOT EXISTS outfits (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    items TEXT                          -- JSON: [FormKey, ...]
);

-- ============================================
-- RELATIONSHIPS
-- ============================================

CREATE TABLE IF NOT EXISTS relationships (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    parent TEXT,                        -- FormKey (NPC)
    child TEXT,                         -- FormKey (NPC)
    association_type TEXT,              -- FormKey
    flags TEXT                          -- JSON
);

-- ============================================
-- VISUAL / LIGHTING
-- ============================================

CREATE TABLE IF NOT EXISTS lighting_templates (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    data TEXT                           -- JSON: Mutagen LightingTemplate lighting fields (same serializer as cells.lighting; see field-name differences in esm_loader.cs LightingTemplateProcessor)
);

CREATE TABLE IF NOT EXISTS image_spaces (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    data TEXT                           -- JSON
);

CREATE TABLE IF NOT EXISTS visual_effects (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    model_path TEXT,
    data TEXT                           -- JSON
);

-- ============================================
-- WATER / CLIMATE
-- ============================================

CREATE TABLE IF NOT EXISTS waters (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    material TEXT,                      -- FormKey
    data TEXT                           -- JSON: every Mutagen IWaterGetter field (WaterJson.Project)
);

CREATE TABLE IF NOT EXISTS climates (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    sun_texture TEXT,
    sun_glare_texture TEXT,
    data TEXT,                          -- JSON: Weathers, SunriseBegin/End, SunsetBegin/End, MoonPhaseLength, Moons, ModelPath
    volatility INTEGER                  -- CLMT TNAM volatility, raw byte
);

-- ============================================
-- NPC CUSTOMIZATION
-- ============================================

CREATE TABLE IF NOT EXISTS head_parts (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    type TEXT,
    flags TEXT,                         -- JSON
    model_path TEXT,
    texture_set TEXT                    -- FormKey
);

CREATE TABLE IF NOT EXISTS packages (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    flags TEXT,                         -- JSON
    procedure_type TEXT,
    interrupt_override TEXT,
    data TEXT,                          -- JSON: conditions etc.
    owner_quest TEXT                    -- QNAM, the quest the package belongs to; NULL when it names none
);

-- ============================================
-- AUDIO (EXTENDED)
-- ============================================

CREATE TABLE IF NOT EXISTS sound_categories (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    flags TEXT,                         -- FNAM u32 as decimal integer text (for example '8'), not JSON
    parent TEXT,                        -- FormKey (parent category)
    static_attenuation REAL,            -- VNAM static volume multiplier, 0..1 (stored u16 / 65535); NULL when absent
    default_menu_volume REAL,           -- UNAM default menu value, 0..1 (stored u16 / 65535); NULL when absent
    menu_slider TEXT,                   -- ONAM, the category whose menu slider drives this one; NULL when absent
    min_frequency_multiplier REAL,      -- MNAM; NULL when absent
    sidechain_target_multiplier REAL    -- CNAM; NULL when absent
);

CREATE TABLE IF NOT EXISTS sound_output_models (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    data TEXT,                          -- always NULL: a placeholder of the generic schema, superseded by the typed columns below
    output_type INTEGER,                -- MNAM
    static_attenuation_db REAL,         -- VNAM / 100
    flags INTEGER,                      -- NAM1 flags byte: 0x01 attenuates with distance, 0x02 allows rumble, 0x04 applies Doppler, 0x08 applies distance delay, 0x10 player output model, 0x20 try play on controller, 0x40 causes ducking, 0x80 avoids ducking; NULL when NAM1 is absent
    reverb_send_percent INTEGER,        -- NAM1 reverb send, raw byte 0..100; NULL when NAM1 is absent
    effect_chain TEXT,                  -- ENAM, FormKey of the audio effect chain; NULL when absent
    fade_in_start REAL,                 -- ATTN distances; the twelve ATTN columns are all NULL when ATTN is absent
    fade_in_end REAL,
    fade_out_start REAL,
    fade_out_end REAL,
    fade_in_curve_1 INTEGER,            -- ATTN fade-in curve bytes, percent
    fade_in_curve_2 INTEGER,
    fade_in_curve_3 INTEGER,
    fade_in_curve_4 INTEGER,
    fade_out_curve_1 INTEGER,           -- ATTN fade-out curve bytes, percent
    fade_out_curve_2 INTEGER,
    fade_out_curve_3 INTEGER,
    fade_out_curve_4 INTEGER
);

CREATE TABLE IF NOT EXISTS sound_output_channels (
    model TEXT NOT NULL,                -- sound_output_models.form_key
    ord INTEGER NOT NULL,               -- input channel 0..2 of the ONAM matrix
    speaker TEXT NOT NULL,              -- L, R, C, LFE, RL, RR, BL, BR
    percent INTEGER NOT NULL,           -- share of the input channel sent to the speaker
    PRIMARY KEY (model, ord, speaker)
);

-- Filled from the game's sound archives by the sound file loops step, not by the ESM load.
CREATE TABLE IF NOT EXISTS sound_file_loops (
    file_key TEXT PRIMARY KEY,          -- audio output key of the WAV, below assets/audio (for example sound/fx/obj/x.flac)
    loop_start INTEGER NOT NULL,        -- smpl loop start, in frames at sample_rate
    loop_end INTEGER NOT NULL,          -- smpl loop end, in frames, inclusive as smpl spells it
    play_count INTEGER NOT NULL,        -- smpl play count; 0 plays endlessly
    sample_rate INTEGER NOT NULL        -- of the file; the FLAC keeps it
);

-- ============================================
-- WORLD / REGIONS
-- ============================================

CREATE TABLE IF NOT EXISTS regions (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,                          -- map name (RDMP); NULL when the region has no map entry or the name is empty
    worldspace TEXT,                    -- FormKey
    objects TEXT,                       -- JSON: region data objects
    flags TEXT,                         -- JSON
    map_priority INTEGER                -- RDMP priority; NULL when the region has no map entry
);

-- ============================================
-- MESSAGES / TERMINALS / HOLOTAPES
-- ============================================

CREATE TABLE IF NOT EXISTS messages (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    title TEXT,
    body TEXT,
    flags TEXT                          -- JSON
);

-- Terminal texts are resolved in the installed language and stored as read; a text that is absent or does not resolve is NULL.
-- Not stored (as the xEdit TERM definition lists the record): OBND, PTRN, the model's MODT, MODC, MODS and MODF, keywords (KWDA),
-- properties (PRPS), PNAM, the looping sound (SNAM), the FNAM flags, the MNAM flags and WBDT. The scripts (VMAD) are in the script tables,
-- the conditions of the body texts and menu items in terminal_body_text_conditions and terminal_menu_item_conditions. A consumer of
-- any of the unstored data needs a later installer change.
-- marker_model is lower-cased by the loader, model_path by the model path normaliser of a finished database; the menu item
-- image is stored as authored.
CREATE TABLE IF NOT EXISTS terminals (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,                          -- FULL
    header_text TEXT,                   -- NAM0
    welcome_text TEXT,                  -- WNAM
    model_path TEXT,                    -- MODL
    marker_model TEXT                   -- XMRK, lower-case
);

-- The record's furniture marker parameters (SNAM), in record order. Same layout as the markers JSON of furniture,
-- plus the entry types bit field.
CREATE TABLE IF NOT EXISTS terminal_markers (
    terminal TEXT NOT NULL,             -- terminals.form_key
    ord INTEGER NOT NULL,
    offset_x REAL NOT NULL,
    offset_y REAL NOT NULL,
    offset_z REAL NOT NULL,
    rotation_z REAL NOT NULL,
    keyword TEXT,                       -- FormKey
    entry_types INTEGER NOT NULL,       -- Furniture.EntryParameterType bit field
    PRIMARY KEY (terminal, ord)
);

-- The menu items (ISIZ and the item subrecords), in record order.
CREATE TABLE IF NOT EXISTS terminal_menu_items (
    terminal TEXT NOT NULL,             -- terminals.form_key
    ord INTEGER NOT NULL,
    item_id INTEGER NOT NULL,           -- ITID; the fragment function of the item is Fragment_Terminal_<item_id as two digits, zero-padded>
    item_type INTEGER NOT NULL,         -- ANAM: 4 submenu, 5 return to top, 6 force redraw, 8 display text, 16 display image
    item_text TEXT,                     -- ITXT
    response_text TEXT,                 -- RNAM
    display_text TEXT,                  -- UNAM
    image TEXT,                         -- VNAM
    submenu TEXT,                       -- TNAM, terminals.form_key; the xEdit definition marks it required for no item type
    PRIMARY KEY (terminal, ord)
);

-- The body texts (BSIZ and BTXT), in record order.
CREATE TABLE IF NOT EXISTS terminal_body_texts (
    terminal TEXT NOT NULL,             -- terminals.form_key
    ord INTEGER NOT NULL,
    text TEXT,                          -- BTXT
    PRIMARY KEY (terminal, ord)
);

-- The holotapes a terminal holds (COCT and CNTO), in record order.
CREATE TABLE IF NOT EXISTS terminal_holotapes (
    terminal TEXT NOT NULL,             -- terminals.form_key
    ord INTEGER NOT NULL,
    holotape TEXT NOT NULL,             -- FormKey
    count INTEGER NOT NULL,
    PRIMARY KEY (terminal, ord)
);

-- The conditions of each menu item (the CTDA records of its entry), in record order; item_ord is terminal_menu_items.ord.
CREATE TABLE IF NOT EXISTS terminal_menu_item_conditions (
    terminal TEXT NOT NULL,             -- terminals.form_key
    item_ord INTEGER NOT NULL,
    ord INTEGER NOT NULL,
    function INTEGER NOT NULL,          -- condition columns as in quest_dialogue_conditions
    compare_op INTEGER NOT NULL,
    or_flag INTEGER NOT NULL,
    flags INTEGER NOT NULL DEFAULT 0,
    compare_value REAL,
    compare_global TEXT,
    run_on INTEGER NOT NULL,
    reference TEXT,
    param1_num INTEGER,
    param1_record TEXT,
    param1_string TEXT,
    param2_num INTEGER,
    param2_record TEXT,
    param2_string TEXT,
    param3 INTEGER,
    PRIMARY KEY (terminal, item_ord, ord)
);
-- The conditions of each body text (the CTDA records of its entry), in record order; body_ord is terminal_body_texts.ord.
CREATE TABLE IF NOT EXISTS terminal_body_text_conditions (
    terminal TEXT NOT NULL,             -- terminals.form_key
    body_ord INTEGER NOT NULL,
    ord INTEGER NOT NULL,
    function INTEGER NOT NULL,          -- condition columns as in quest_dialogue_conditions
    compare_op INTEGER NOT NULL,
    or_flag INTEGER NOT NULL,
    flags INTEGER NOT NULL DEFAULT 0,
    compare_value REAL,
    compare_global TEXT,
    run_on INTEGER NOT NULL,
    reference TEXT,
    param1_num INTEGER,
    param1_record TEXT,
    param1_string TEXT,
    param2_num INTEGER,
    param2_record TEXT,
    param2_string TEXT,
    param3 INTEGER,
    PRIMARY KEY (terminal, body_ord, ord)
);
-- ============================================
-- NAVIGATION
-- ============================================

CREATE TABLE IF NOT EXISTS material_types (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    material_name TEXT,                 -- MNAM, the Havok material name the shapes' hash derives from
    material_hash INTEGER,              -- CRC-32 of lower-case MNAM (unsigned 32-bit): the key the collision sidecars carry
    buoyancy REAL,                      -- BNAM, a required subrecord (all 147 vanilla records carry it)
    flags INTEGER,                      -- FNAM: 0x1 stair material, 0x2 arrows stick, 0x4 can tunnel
    parent TEXT                         -- PNAM form key
);

CREATE TABLE IF NOT EXISTS movement_types (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    name TEXT,
    data TEXT                           -- JSON
);

-- ============================================
-- WAVE 4 — minimal tracking tables (form_key + editor_id)
-- ============================================

CREATE TABLE IF NOT EXISTS acoustic_spaces           (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS action_records            (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS actor_value_informations  (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS aim_models                (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS animated_objects          (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS animation_sound_tag_sets  (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS art_objects               (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS association_types         (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS attraction_rules          (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS audio_category_snapshots (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    priority INTEGER                    -- PNAM; NULL when absent
);
CREATE TABLE IF NOT EXISTS audio_category_snapshot_multipliers (
    snapshot TEXT NOT NULL,             -- audio_category_snapshots.form_key
    ord INTEGER NOT NULL,               -- CNAM position in the record
    category TEXT NOT NULL,             -- sound_categories.form_key
    multiplier REAL NOT NULL,
    PRIMARY KEY (snapshot, ord)
);
CREATE TABLE IF NOT EXISTS audio_effect_chains       (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS bendable_splines          (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS body_part_datas           (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS camera_paths              (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS camera_shots              (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS collision_layers (
    form_key TEXT PRIMARY KEY REFERENCES records(form_key),
    editor_id TEXT,
    layer_index INTEGER,                -- COLL BNAM layer index (matches the layer id Havok bodies carry)
    flags INTEGER,                      -- COLL FNAM raw flags
    collides_with TEXT                  -- JSON: Array of collision layer form keys (CNAM)
);
CREATE TABLE IF NOT EXISTS color_records             (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS debrises                  (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS default_object_managers   (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS default_objects           (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS dialog_branches           (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS dialog_responseses        (form_key TEXT PRIMARY KEY, editor_id TEXT);
-- DIAL. quest is the topic's QNAM quest. topic_infos has one row for each INFO (dialog_responseses) with the DIAL it sits under.
CREATE TABLE IF NOT EXISTS dialog_topics (
    form_key TEXT PRIMARY KEY,
    editor_id TEXT,
    quest TEXT
);
CREATE TABLE IF NOT EXISTS topic_infos (
    form_key TEXT PRIMARY KEY,          -- dialog_responseses.form_key
    topic TEXT NOT NULL,                -- dialog_topics.form_key
    ord INTEGER NOT NULL DEFAULT 0,     -- the INFO's place under its topic in the record order
    flags INTEGER NOT NULL DEFAULT 0    -- ENAM flags (xEdit): 2 random, 4 say once, 8192 audio output override, ...
);
CREATE TABLE IF NOT EXISTS topic_info_conditions (
    info TEXT NOT NULL REFERENCES topic_infos(form_key),
    ord INTEGER NOT NULL,
    function INTEGER NOT NULL,          -- condition columns as in quest_dialogue_conditions
    compare_op INTEGER NOT NULL,
    or_flag INTEGER NOT NULL,
    flags INTEGER NOT NULL DEFAULT 0,
    compare_value REAL,
    compare_global TEXT,
    run_on INTEGER NOT NULL,
    reference TEXT,
    param1_num INTEGER,
    param1_record TEXT,
    param1_string TEXT,
    param2_num INTEGER,
    param2_record TEXT,
    param2_string TEXT,
    param3 INTEGER,
    PRIMARY KEY (info, ord)
);
-- One row for each TRDA response of an INFO. speaker (ANAM) and output_override (ONAM) belong to the INFO and repeat on its responses.
CREATE TABLE IF NOT EXISTS info_responses (
    info TEXT NOT NULL REFERENCES topic_infos(form_key),
    response_number INTEGER NOT NULL,   -- TRDA Response number, the _<n> of the voice file
    ord INTEGER NOT NULL,
    text TEXT,                          -- NAM1
    emotion TEXT,                       -- TRDA Emotion keyword
    sound TEXT,                         -- TRDA Sound File
    speaker TEXT,                       -- INFO ANAM
    output_override TEXT,               -- INFO ONAM, applies when topic_infos.flags has 8192
    stop_on_scene_end INTEGER NOT NULL, -- WZMD Stop on Scene End, 1 when present
    PRIMARY KEY (info, response_number)
);
CREATE TABLE IF NOT EXISTS dialog_views              (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS dual_cast_datas           (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS effect_shaders            (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS footstep_sets             (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS god_rayses                (form_key TEXT PRIMARY KEY, editor_id TEXT, data TEXT); -- data: JSON, DATA block
CREATE TABLE IF NOT EXISTS idle_animations           (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS idle_markers              (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS image_space_adapters      (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS instance_naming_ruleses   (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS layers                    (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS lens_flares               (form_key TEXT PRIMARY KEY, editor_id TEXT);
-- LSCR. model is the NNAM form key (a STAT or SCOL); transform the TNAM form key (a TRNS). flags are the record's major
-- flags (bit 10 DisplaysInMainMenu, bit 15 NoRotation). rotation_* is ONAM in degrees; zoom_* is ZNAM, absent on some records.
CREATE TABLE IF NOT EXISTS load_screens (
    form_key TEXT PRIMARY KEY,
    editor_id TEXT,
    tip TEXT,
    model TEXT NOT NULL,
    flags INTEGER NOT NULL,
    transform TEXT,
    rotation_min INTEGER,
    rotation_max INTEGER,
    zoom_min REAL,
    zoom_max REAL
);

CREATE TABLE IF NOT EXISTS load_screen_conditions (
    screen TEXT NOT NULL REFERENCES load_screens(form_key),
    ord INTEGER NOT NULL,
    function INTEGER NOT NULL,          -- condition function index
    compare_op INTEGER NOT NULL,        -- 0 ==, 1 !=, 2 >, 3 >=, 4 <, 5 <=
    or_flag INTEGER NOT NULL,           -- 1 when this condition is OR-ed with the next
    flags INTEGER NOT NULL DEFAULT 0,   -- other CTDA type bits: 2 parameters use aliases, 8 use pack data, 16 swap subject and target
    compare_value REAL,                 -- set for a literal comparison
    compare_global TEXT,                -- set instead when the comparison value is a global form key
    run_on INTEGER NOT NULL,            -- 0 Subject, 1 Target, 2 Reference, ...
    reference TEXT,
    param1_num INTEGER,
    param1_record TEXT,
    param1_string TEXT,
    param2_num INTEGER,
    param2_record TEXT,
    param2_string TEXT,
    param3 INTEGER,
    PRIMARY KEY (screen, ord)
);
CREATE TABLE IF NOT EXISTS location_reference_types  (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS material_swaps            (form_key TEXT PRIMARY KEY, editor_id TEXT);

-- MSWP substitutions, pre-resolved at install time: original_material is the
-- normalized census key matched against GLB "src:" material-name tokens;
-- diffuse/normal are final deployed texture paths (palette-baked variant
-- filenames already substituted). Numeric alpha fields mirror the GLB
-- material-name token grammar so the engine parses no strings.
CREATE TABLE IF NOT EXISTS material_swap_entries (
    swap_form_key TEXT NOT NULL REFERENCES material_swaps(form_key),
    original_material TEXT NOT NULL,    -- "materials/.../foo.bgsm"
    replacement_material TEXT,          -- census key of the replacement (diagnostic)
    diffuse TEXT,
    normal TEXT,
    is_blend INTEGER DEFAULT 0,
    alpha_mult REAL DEFAULT 1.0,
    alpha_test INTEGER,                 -- 0-255 scissor cutoff, NULL = no alpha test
    two_sided INTEGER DEFAULT 0,
    material_name TEXT                  -- full GLB material name of the replacement (MaterialNameCodec)
);
CREATE INDEX IF NOT EXISTS idx_mswp_entries ON material_swap_entries(swap_form_key);

-- Base-record material swaps: FO4's Model MODS subrecord is a 4-byte MSWP
-- formid (NOT Skyrim's alternate-texture list) and MODC is a float32 color
-- remapping index. Mutagen doesn't expose either, so a raw ESM scan fills
-- this. A placed ref's XMSP (placed_objects.material_swap) takes precedence.
CREATE TABLE IF NOT EXISTS base_material_swaps (
    form_key TEXT PRIMARY KEY,
    material_swap TEXT,                 -- MSWP form_key (NULL when only MODC present)
    color_remap_index REAL              -- MODC: not consumed by the engine yet
);
CREATE TABLE IF NOT EXISTS navigation_mesh_info_maps         (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS navigation_mesh_obstacle_managers (form_key TEXT PRIMARY KEY, editor_id TEXT);
-- One row per NAVM.
CREATE TABLE IF NOT EXISTS navigation_meshes (
    form_key TEXT PRIMARY KEY,
    editor_id TEXT,
    form_id INTEGER,                    -- 24-bit FormID the link blobs use for targets
    cell TEXT,                          -- owning cell form_key
    worldspace TEXT,                    -- NULL for interior meshes
    grid_x INTEGER,                     -- exterior only
    grid_y INTEGER,
    record_flags INTEGER,               -- raw NAVM major record flags
    format_version INTEGER,             -- NVNM version
    vertex_count INTEGER,
    triangle_count INTEGER,
    edge_link_count INTEGER,
    door_link_count INTEGER,
    vertices BLOB,
    triangles BLOB,
    edge_links BLOB,
    door_links BLOB
);
CREATE TABLE IF NOT EXISTS object_visibility_managers (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS pack_ins                  (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS reference_groups          (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS reverb_parameterses       (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS scene_collections         (form_key TEXT PRIMARY KEY, editor_id TEXT);
-- SCEN, field names after xEdit's wbDefinitionsFO4.pas. A quest stage of -1 in an SCQS (none) is stored as NULL.
CREATE TABLE IF NOT EXISTS scenes (
    form_key TEXT PRIMARY KEY,
    editor_id TEXT,
    quest TEXT,                         -- the scene's parent quest (PNAM), NULL when the record names none
    flags INTEGER NOT NULL DEFAULT 0,   -- FNAM: 1 begin on quest start, 2 stop on quest end, 4 show all text, 16 interruptible, ...
    last_action_index INTEGER,          -- INAM
    quest_stage_on_begin INTEGER,       -- SCQS On Begin
    quest_stage_on_end INTEGER,         -- SCQS On End
    template_scene TEXT,                -- TNAM
    camera_distance REAL,               -- CNAM
    dialogue_distance REAL,             -- ACTV
    fov_override REAL,                  -- CRIS
    death_behavior INTEGER,             -- VNAM Death
    combat_behavior INTEGER,            -- VNAM Combat
    player_dialogue_behavior INTEGER,   -- VNAM Player Dialogue
    observe_combat_behavior INTEGER,    -- VNAM Observe Combat
    notes TEXT,                         -- NNAM
    xnam_index INTEGER                  -- XNAM
);
CREATE TABLE IF NOT EXISTS scene_keywords (
    scene TEXT NOT NULL REFERENCES scenes(form_key),
    ord INTEGER NOT NULL,
    keyword TEXT NOT NULL,
    PRIMARY KEY (scene, ord)
);
CREATE TABLE IF NOT EXISTS scene_conditions (
    scene TEXT NOT NULL REFERENCES scenes(form_key),
    ord INTEGER NOT NULL,
    function INTEGER NOT NULL,          -- condition columns as in quest_dialogue_conditions
    compare_op INTEGER NOT NULL,
    or_flag INTEGER NOT NULL,
    flags INTEGER NOT NULL DEFAULT 0,
    compare_value REAL,
    compare_global TEXT,
    run_on INTEGER NOT NULL,
    reference TEXT,
    param1_num INTEGER,
    param1_record TEXT,
    param1_string TEXT,
    param2_num INTEGER,
    param2_record TEXT,
    param2_string TEXT,
    param3 INTEGER,
    PRIMARY KEY (scene, ord)
);
CREATE TABLE IF NOT EXISTS scene_actors (
    scene TEXT NOT NULL REFERENCES scenes(form_key),
    alias_id INTEGER NOT NULL,          -- ALID, an alias of the scene's quest
    ord INTEGER NOT NULL,
    flags INTEGER NOT NULL,             -- LNAM: 1 no player activation, 2 optional, 4 run only scene packages, 8 no command state
    behaviour_flags INTEGER NOT NULL,   -- DNAM: 1 death pause, 2 death end, 4 combat pause, 8 combat end, ...
    PRIMARY KEY (scene, alias_id)
);
CREATE TABLE IF NOT EXISTS scene_phases (
    scene TEXT NOT NULL REFERENCES scenes(form_key),
    phase_index INTEGER NOT NULL,       -- 0-based place of the phase in the record
    name TEXT,                          -- NAM0
    editor_width INTEGER,               -- WNAM
    flags INTEGER NOT NULL DEFAULT 0,   -- FNAM: 1 start walk-away phase, 2 don't run end scripts on scene jump, 4 start inherit in templated scenes
    stage_on_start INTEGER,             -- SCQS On Start
    stage_on_completion INTEGER,        -- SCQS On Completion
    PRIMARY KEY (scene, phase_index)
);
CREATE TABLE IF NOT EXISTS scene_phase_conditions (
    scene TEXT NOT NULL,
    phase_index INTEGER NOT NULL,
    kind TEXT NOT NULL,                 -- 'start' (before the first NEXT) or 'completion' (between the two NEXT markers)
    ord INTEGER NOT NULL,
    function INTEGER NOT NULL,          -- condition columns as in quest_dialogue_conditions
    compare_op INTEGER NOT NULL,
    or_flag INTEGER NOT NULL,
    flags INTEGER NOT NULL DEFAULT 0,
    compare_value REAL,
    compare_global TEXT,
    run_on INTEGER NOT NULL,
    reference TEXT,
    param1_num INTEGER,
    param1_record TEXT,
    param1_string TEXT,
    param2_num INTEGER,
    param2_record TEXT,
    param2_string TEXT,
    param3 INTEGER,
    PRIMARY KEY (scene, phase_index, kind, ord),
    FOREIGN KEY (scene, phase_index) REFERENCES scene_phases(scene, phase_index)
);
CREATE TABLE IF NOT EXISTS scene_actions (
    scene TEXT NOT NULL REFERENCES scenes(form_key),
    ord INTEGER NOT NULL,               -- the action's place in the record, its key: INAM repeats within some scenes
    action_index INTEGER NOT NULL,      -- INAM
    type INTEGER NOT NULL,              -- ANAM: 0 dialogue, 1 package, 2 timer, 3 player dialogue, 4 start scene, 5 NPC response dialogue, 6 radio
    name TEXT,                          -- NAM0
    alias_id INTEGER NOT NULL,          -- ALID, the acting alias
    flags INTEGER NOT NULL DEFAULT 0,   -- FNAM: 65536 looping, 524288 ignore for completion, ...
    start_phase INTEGER NOT NULL,       -- SNAM
    end_phase INTEGER NOT NULL,         -- ENAM
    topic TEXT,                         -- DATA: the topic of a dialogue or radio action
    loop_max REAL,                      -- DMAX
    loop_min REAL,                      -- DMIN
    fov_on_player REAL,                 -- CRIS FOV On Player Camera
    camera_rate REAL,                   -- CRIS Rate Of Camera Change
    emotion_type INTEGER,               -- DEMO
    emotion_value INTEGER,              -- DEVA
    dialogue_subtype TEXT,              -- VENC of a dialogue or radio action
    audio_output_override TEXT,         -- ONAM, a sound output model
    anim_arch_type TEXT,                -- PNAM keyword
    timer_max REAL,                     -- SNAM of a timer action
    timer_min REAL,                     -- TNAM
    timer_stage INTEGER,                -- SCQS of a timer action, set when the timer ends
    target_alias INTEGER,               -- DTGT
    play_sound TEXT,                    -- HTID of a radio action
    start_scene_topic BLOB,             -- STSC of a start scene action ("Topic?" in xEdit), raw form id bytes
    end_scene_say_greeting INTEGER,     -- HTID marker of a start scene action
    PRIMARY KEY (scene, ord)
);
CREATE TABLE IF NOT EXISTS scene_action_packages (
    scene TEXT NOT NULL,
    action_ord INTEGER NOT NULL,        -- scene_actions.ord
    ord INTEGER NOT NULL,
    package TEXT NOT NULL,
    PRIMARY KEY (scene, action_ord, ord),
    FOREIGN KEY (scene, action_ord) REFERENCES scene_actions(scene, ord)
);
CREATE TABLE IF NOT EXISTS scene_action_aliases (
    scene TEXT NOT NULL,
    action_ord INTEGER NOT NULL,        -- scene_actions.ord
    role TEXT NOT NULL,                 -- 'player_headtrack' (HTID) or 'npc_headtrack' (DTID)
    ord INTEGER NOT NULL,
    alias_id INTEGER NOT NULL,
    PRIMARY KEY (scene, action_ord, role, ord),
    FOREIGN KEY (scene, action_ord) REFERENCES scene_actions(scene, ord)
);
CREATE TABLE IF NOT EXISTS scene_action_responses (
    scene TEXT NOT NULL,
    action_ord INTEGER NOT NULL,        -- scene_actions.ord
    slot TEXT NOT NULL,                 -- player_positive, player_negative, player_neutral, player_question, npc_positive, ...
    topic TEXT,
    subtype TEXT,                       -- the slot's dialogue subtype keyword
    PRIMARY KEY (scene, action_ord, slot),
    FOREIGN KEY (scene, action_ord) REFERENCES scene_actions(scene, ord)
);
CREATE TABLE IF NOT EXISTS scene_action_start_scenes (
    scene TEXT NOT NULL,
    action_ord INTEGER NOT NULL,        -- scene_actions.ord
    ord INTEGER NOT NULL,
    target_scene TEXT,                  -- LCEP
    phase_index INTEGER,                -- INTT
    start_phase_name TEXT,              -- SSPN
    PRIMARY KEY (scene, action_ord, ord),
    FOREIGN KEY (scene, action_ord) REFERENCES scene_actions(scene, ord)
);
CREATE TABLE IF NOT EXISTS scene_action_start_scene_conditions (
    scene TEXT NOT NULL,
    action_ord INTEGER NOT NULL,        -- scene_actions.ord
    start_ord INTEGER NOT NULL,         -- scene_action_start_scenes.ord
    ord INTEGER NOT NULL,
    function INTEGER NOT NULL,          -- condition columns as in quest_dialogue_conditions
    compare_op INTEGER NOT NULL,
    or_flag INTEGER NOT NULL,
    flags INTEGER NOT NULL DEFAULT 0,
    compare_value REAL,
    compare_global TEXT,
    run_on INTEGER NOT NULL,
    reference TEXT,
    param1_num INTEGER,
    param1_record TEXT,
    param1_string TEXT,
    param2_num INTEGER,
    param2_record TEXT,
    param2_string TEXT,
    param3 INTEGER,
    PRIMARY KEY (scene, action_ord, start_ord, ord),
    FOREIGN KEY (scene, action_ord, start_ord) REFERENCES scene_action_start_scenes(scene, action_ord, ord)
);
CREATE TABLE IF NOT EXISTS shader_particle_geometries (
    form_key TEXT PRIMARY KEY,
    editor_id TEXT,
    data TEXT,                          -- JSON
    particle_material TEXT,             -- authored BGEM path
    particle_texture TEXT,              -- the material's base texture
    particle_material_data TEXT         -- JSON: blend, base colour, depth write, effect lighting
);
CREATE TABLE IF NOT EXISTS sound_keyword_mappings    (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS sound_markers             (form_key TEXT PRIMARY KEY, editor_id TEXT);
-- TRNS. Rotation is in radians as the record stores it; flags 65536 is AroundOrigin.
CREATE TABLE IF NOT EXISTS transforms (
    form_key TEXT PRIMARY KEY,
    editor_id TEXT,
    pos_x REAL,
    pos_y REAL,
    pos_z REAL,
    rot_x REAL,
    rot_y REAL,
    rot_z REAL,
    scale REAL,
    flags INTEGER,
    zoom_min REAL,
    zoom_max REAL
);
CREATE TABLE IF NOT EXISTS zooms                     (form_key TEXT PRIMARY KEY, editor_id TEXT);
CREATE TABLE IF NOT EXISTS damage_types              (form_key TEXT PRIMARY KEY, editor_id TEXT);

-- ============================================
-- SCRIPTS
-- Filled by the installer's `scripts` group (and the dev command `scripts-only`) from Fallout4.esm, after the
-- rest of the database: VMAD script attachments and fragments, linked references, keywords. No foreign keys: the
-- tables are refilled on their own, inside one transaction. Form keys use the format of every other table
-- ('075039:Fallout4.esm'). Deleted records are left out, and so are the placed references placed_objects has no
-- row for (deleted, without a base, or placed traps).
-- ============================================

-- One row per script attached to an owner, in the order the record lists them.
-- owner_kind:
--   'ref'      a placed reference (REFR, ACHR): the reference's own scripts
--   'base'     the own scripts of any other record (activators, doors, containers, furniture, lights, statics,
--              movable statics, terminals, items, NPCs, magic effects, scenes, packages, perks, dialogue infos, ...)
--   'quest'    a quest's own scripts
--   'alias'    the scripts of one quest alias, alias_id names the alias (owner_form_key is the quest)
--   'fragment' the script holding the fragment functions of a quest, scene, package, perk, dialogue info or terminal
--              (one per owner, ord 0), whose functions script_fragments lists
-- flags: the script entry's flags as stored (0 local, 1 inherited, 2 removed, 3 inherited and removed).
-- properties: JSON array of {"name": text, "flags": int, "type": text, "value": ...}, in record order, flags as
-- stored (1 edited, 3 removed). type and value:
--   "none"     null
--   "object"   {"form_key": text or null, "alias": int}: form_key null is a None object, alias -1 means no alias
--   "string"   text, exactly as stored
--   "int"      integer
--   "float"    number, the shortest text that reads back as the same 32-bit float, or "NaN", "Infinity", "-Infinity"
--   "bool"     true or false
--   "variable" integer: the raw 32-bit value as Mutagen reads it, not a typed value
--   "struct"   array of members, each a {"name", "flags", "type", "value"} object as above
--   "object_array", "string_array", "int_array", "float_array", "bool_array", "variable_array": array of the
--              element type's values
--   "struct_array" array of structs, each an array of members
CREATE TABLE IF NOT EXISTS script_attachments (
    owner_form_key TEXT NOT NULL,
    owner_kind TEXT NOT NULL,
    alias_id INTEGER,                   -- quest alias id for owner_kind 'alias', NULL otherwise
    ord INTEGER NOT NULL,               -- position in the owner's script list (per alias for 'alias')
    script_name TEXT NOT NULL,          -- as written in the record, namespaces separated by ':'
    flags INTEGER NOT NULL,
    properties TEXT NOT NULL            -- JSON, see above
);

CREATE INDEX IF NOT EXISTS idx_script_attachments_owner ON script_attachments(owner_form_key);
CREATE INDEX IF NOT EXISTS idx_script_attachments_script ON script_attachments(script_name);

-- One row per fragment function, in record order (ord). kind and the index columns it fills:
--   'quest_stage'   stage (the stage number) and stage_index (the log entry index)
--   'perk'          fragment_index (the perk entry)
--   'terminal'      fragment_index (the menu item)
--   'package_begin', 'package_end', 'package_change'
--   'scene_begin', 'scene_end'
--   'scene_phase'   fragment_index (the phase) and flags (1 on start, 2 on completion)
--   'info_begin', 'info_end'
-- script_name and function_name are the record's, as written. The record's unknown fields are not stored.
CREATE TABLE IF NOT EXISTS script_fragments (
    owner_form_key TEXT NOT NULL,
    kind TEXT NOT NULL,
    ord INTEGER NOT NULL,
    stage INTEGER,
    stage_index INTEGER,
    fragment_index INTEGER,
    flags INTEGER,
    script_name TEXT NOT NULL,
    function_name TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_script_fragments_owner ON script_fragments(owner_form_key);

-- XLKR of every kept reference (REFR and ACHR); keyword is NULL for a null-keyword link.
CREATE TABLE IF NOT EXISTS placed_linked_refs (
    ref TEXT NOT NULL,                  -- placed_objects.form_key
    ord INTEGER NOT NULL,
    keyword TEXT,
    target TEXT NOT NULL,
    PRIMARY KEY (ref, ord)
);

-- The keywords of every keyword-carrying record (items and locations included, whose keywords JSON columns stay).
CREATE TABLE IF NOT EXISTS form_keywords (
    form_key TEXT NOT NULL,
    keyword_form_key TEXT NOT NULL,
    PRIMARY KEY (form_key, keyword_form_key)
);

CREATE INDEX IF NOT EXISTS idx_form_keywords_keyword ON form_keywords(keyword_form_key);
