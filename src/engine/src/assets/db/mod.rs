pub mod activators;
pub mod addon_nodes;
pub mod animated_objects;
pub mod animation_sounds;
pub mod armor_addons;
pub mod cells;
pub mod collision_layers;
pub mod conditions;
pub mod containers;
pub mod doors;
pub mod flora;
pub mod footsteps;
pub mod furniture;
pub mod game_settings;
pub mod globals;
pub mod grass;
pub mod item_components;
pub mod item_sounds;
pub mod items;
pub mod landscape_textures;
pub mod landscapes;
pub mod leveled_items;
pub mod lighting_templates;
pub mod lights;
pub mod load_screens;
pub mod map_markers;
pub mod map_regions;
pub mod material_swaps;
pub mod material_types;
pub mod movable_statics;
pub mod movement_types;
pub mod music;
pub mod navigation_meshes;
pub mod npc_factions;
pub mod perks;
pub mod placed_objects;
pub(crate) mod placed_pose;
pub mod placed_primitives;
pub mod quest_world;
pub mod quests;
pub mod race_subgraphs;
mod rows;
pub mod scenes;
pub mod schema;
pub mod scripts;
pub mod sound_catalog;
pub mod sound_file_loops;
pub mod special_attributes;
pub mod static_collections;
pub mod statics;
pub mod story_manager;
pub mod teleports;
#[cfg(test)]
pub(crate) mod test_support;
pub mod trees;
pub mod voice_files;
pub mod water_placement;
pub mod waters;
pub mod weapon_models;
pub mod weapon_sounds;
pub mod weapons;
pub mod weather;
pub mod weather_library;
pub mod worldspace_lineage;
pub mod worldspaces;

use std::collections::HashMap;

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use tracing::instrument;

use crate::assets::db::{
    activators::Activator,
    cells::{Cell, InteriorLightingRows},
    containers::Container,
    doors::Door,
    flora::Flora,
    furniture::Furniture,
    grass::{GrassRow, LtexGrassRow},
    landscape_textures::LandscapeTextureDiffuse,
    landscapes::Landscape,
    lighting_templates::LightingTemplate,
    lights::Light,
    material_types::MaterialBuoyancyRow,
    movable_statics::MovableStatic,
    movement_types::MovementType,
    placed_objects::{MarkerRef, PlacedObject},
    schema::DbSchema,
    static_collections::StaticCollection,
    statics::Static,
    trees::Tree,
    water_placement::{CellWater, LodWaterQuad, PlacedWaterRef, WorldspaceWater},
    waters::Water,
    weapons::{ModKeywordRow, ModModelRow, WeaponRow},
    worldspace_lineage::{ParentLink, owner_index, parent_use, walk_parents},
    worldspaces::Worldspace,
};
use crate::navmesh::NavMeshRecord;

pub struct DbClient {
    conn: Connection,
    /// Kept so `try_clone` can reopen the same database; `None` for a
    /// connection handed in by the caller (e.g. in-memory), which cannot be
    /// reopened. Never exposed — all DB access goes through `DbClient` methods.
    path: Option<String>,
    schema: DbSchema,
}

impl DbClient {
    pub fn new(path: &str) -> anyhow::Result<Self> {
        let conn = Self::open(path)?;
        Self::with_connection(conn, Some(path.to_string()))
    }

    /// Wraps an already open connection (in-memory databases, tests). Such a
    /// client cannot `try_clone`, since there is no path to reopen.
    pub fn from_connection(conn: Connection) -> anyhow::Result<Self> {
        Self::with_connection(conn, None)
    }

    fn with_connection(conn: Connection, path: Option<String>) -> anyhow::Result<Self> {
        let schema = DbSchema::detect(&conn)?;
        schema.log_missing_groups();
        Ok(Self { conn, path, schema })
    }

    fn open(path: &str) -> anyhow::Result<Connection> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;

        conn.execute_batch(
            "
            PRAGMA journal_mode=WAL;
            PRAGMA mmap_size=1073741824;
            PRAGMA synchronous=OFF;
        ",
        )?;

        Ok(conn)
    }

    pub fn schema(&self) -> DbSchema {
        self.schema
    }

    /// A second read-only connection to the same database, for handing to
    /// another thread (the DB is read-only, so connections never conflict;
    /// `Connection` is Send but not Sync, so each thread needs its own).
    pub fn try_clone(&self) -> anyhow::Result<Self> {
        let path = self.path.as_deref().ok_or_else(|| {
            anyhow::anyhow!("cannot clone a DbClient built from an existing connection")
        })?;
        Ok(Self {
            conn: Self::open(path)?,
            path: self.path.clone(),
            schema: self.schema,
        })
    }

    /// Returns the model path for an animated object's editor ID.
    pub fn get_animated_object_model_path(
        &self,
        editor_id: &str,
    ) -> Result<String, animated_objects::AnimatedObjectError> {
        animated_objects::model_path(&self.conn, editor_id)
    }

    /// The loading screens with their location data, or `None` for a database converted before
    /// the installer exported them; errors when a screen row is incomplete or malformed.
    #[instrument(skip(self))]
    pub fn get_load_screen_catalog(
        &self,
    ) -> anyhow::Result<Option<load_screens::LoadScreenCatalog>> {
        if !self.schema.load_screen_columns_present {
            return Ok(None);
        }
        load_screens::LoadScreenCatalog::from_connection(&self.conn, self.schema).map(Some)
    }

    /// The quests with their aliases and the location reference data, or `None` for a database
    /// converted before the installer exported them; errors when a row is malformed.
    #[instrument(skip(self))]
    pub fn get_quest_catalog(&self) -> anyhow::Result<Option<quests::QuestCatalog>> {
        if !self.schema.quest_tables_present {
            return Ok(None);
        }
        quests::QuestCatalog::from_connection(&self.conn, self.schema).map(Some)
    }

    /// The Story Manager tree, or `None` for a database converted before the installer exported
    /// it; errors when a row is malformed.
    #[instrument(skip(self))]
    pub fn get_story_manager_tree(
        &self,
    ) -> anyhow::Result<Option<story_manager::StoryManagerTree>> {
        if !self.schema.story_manager_tables_present {
            return Ok(None);
        }
        story_manager::StoryManagerTree::from_connection(&self.conn).map(Some)
    }

    /// The references, cells, locations and NPC bases quest fills read, or `None` for a database
    /// without the quest tables; errors when a row is malformed.
    #[instrument(skip(self))]
    pub fn get_quest_world(&self) -> anyhow::Result<Option<quest_world::QuestWorldRows>> {
        if !self.schema.quest_tables_present {
            return Ok(None);
        }
        quest_world::QuestWorldRows::from_connection(&self.conn, self.schema).map(Some)
    }

    /// The sorted keywords of every furniture record by form key; `None` for a database without
    /// the `form_keywords` table.
    #[instrument(skip(self))]
    pub fn get_furniture_keywords(&self) -> anyhow::Result<Option<HashMap<String, Vec<String>>>> {
        quest_world::load_form_keywords(&self.conn, quest_world::KeywordScope::FurnitureOnly)
    }

    /// The ambient music tables; errors when the installer has not extracted them.
    #[instrument(skip(self))]
    pub fn get_music_catalog(&self) -> anyhow::Result<music::MusicCatalog> {
        music::MusicCatalog::from_connection(&self.conn)
    }

    /// The footstep, impact and sound tables; errors when the installer has not extracted them.
    #[instrument(skip(self))]
    pub fn get_footstep_catalog(&self) -> anyhow::Result<footsteps::FootstepCatalog> {
        footsteps::FootstepCatalog::from_connection(&self.conn)
    }

    /// The pick-up and put-down sound descriptors of the items and the default-object slots they fall
    /// back on, with the sound tables they reach; errors when a slot is unassigned or a descriptor is
    /// missing.
    #[instrument(skip(self))]
    pub fn get_item_sound_catalog(&self) -> anyhow::Result<item_sounds::ItemSoundCatalog> {
        item_sounds::ItemSoundCatalog::from_connection(&self.conn)
    }

    /// Every sound descriptor, found by editor id, for the sounds animations play; errors when the
    /// installer has not extracted the sound tables or a record names a descriptor, output model or
    /// category that does not exist.
    #[instrument(skip(self))]
    pub fn get_animation_sound_catalog(
        &self,
    ) -> anyhow::Result<animation_sounds::AnimationSoundCatalog> {
        animation_sounds::AnimationSoundCatalog::from_connection(&self.conn)
    }

    /// The loop points of the sound files; errors when the installer has not extracted them (a database from before they were, which the installer must run again for).
    #[instrument(skip(self))]
    pub fn get_sound_file_loops(&self) -> anyhow::Result<sound_file_loops::SoundFileLoops> {
        sound_file_loops::SoundFileLoops::from_connection(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_voice_lines(&self) -> anyhow::Result<voice_files::VoiceLineData> {
        voice_files::VoiceLineData::from_connection(&self.conn)
    }

    /// The sounds each weapon plays when drawn and holstered, by weapon form key.
    #[instrument(skip(self))]
    pub fn get_weapon_equip_sounds(
        &self,
    ) -> anyhow::Result<HashMap<String, weapon_sounds::WeaponEquipSounds>> {
        weapon_sounds::load(&self.conn)
    }

    /// The sound descriptors reachable from the descriptors `roots`, with the output models and
    /// categories they name; errors when the installer has not extracted the sound tables, a root
    /// is not a sound descriptor or a row is malformed.
    #[instrument(skip(self, roots))]
    pub fn get_sound_catalog(
        &self,
        roots: impl IntoIterator<Item = String>,
    ) -> anyhow::Result<sound_catalog::SoundCatalog> {
        schema::require_weather_sound_tables(&self.conn)?;
        sound_catalog::SoundCatalog::load_reachable(&self.conn, roots)
    }

    /// The form key a record is stored under that is `key` but for the case of its letters;
    /// `Ok(None)` when no record is.
    #[instrument(skip(self))]
    pub fn get_record_key(&self, key: &str) -> anyhow::Result<Option<String>> {
        self.stored_key(
            "SELECT form_key FROM records WHERE form_key = ?1",
            "SELECT form_key FROM records WHERE form_key = ?1 COLLATE NOCASE",
            key,
        )
    }

    /// The form key a placed reference of a container record is stored under that is `key` but
    /// for the case of its letters; `Ok(None)` when no such reference is.
    #[instrument(skip(self))]
    pub fn get_placed_container_key(&self, key: &str) -> anyhow::Result<Option<String>> {
        const PLACED: &str = "SELECT placed.form_key FROM placed_objects AS placed \
             JOIN containers ON containers.form_key = placed.base_object \
             WHERE placed.form_key = ?1";
        self.stored_key(PLACED, &format!("{PLACED} COLLATE NOCASE"), key)
    }

    /// The first key `exact` finds for `key`, else the first `ignoring_case` finds; the exact
    /// query uses the key's index, the other scans.
    fn stored_key(
        &self,
        exact: &str,
        ignoring_case: &str,
        key: &str,
    ) -> anyhow::Result<Option<String>> {
        for sql in [exact, ignoring_case] {
            let found = self
                .conn
                .query_row(sql, [key], |row| row.get::<_, String>(0))
                .optional()?;
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }

    /// The form key of the sound descriptor with the editor id `editor_id`; `Ok(None)` when the
    /// database has none, an error when it has several.
    #[instrument(skip(self))]
    pub fn get_sound_descriptor_key(&self, editor_id: &str) -> anyhow::Result<Option<String>> {
        sound_catalog::descriptor_key(&self.conn, editor_id)
    }

    /// The sound descriptors reachable from the weather sound descriptors `roots`, with the output
    /// models and categories they name; errors when the installer has not extracted the sound
    /// tables, a root is not a sound descriptor or a row is malformed.
    #[instrument(skip(self, roots))]
    pub fn get_weather_sound_catalog(
        &self,
        roots: impl IntoIterator<Item = String>,
    ) -> anyhow::Result<sound_catalog::SoundCatalog> {
        schema::require_weather_sound_tables(&self.conn)?;
        sound_catalog::SoundCatalog::load_reachable(&self.conn, roots)
    }

    /// Which layers never touch the player. A database converted before the
    /// installer extracted the layers, or one lacking a character layer,
    /// yields a set that keeps every shape solid, after one `error!`.
    #[instrument(skip(self))]
    pub fn get_player_collision_layers(
        &self,
    ) -> anyhow::Result<collision_layers::PlayerCollisionLayers> {
        if !self.schema.collision_layer_columns_present {
            tracing::error!(
                "collision_layers columns missing (database predates collision layer extraction); every collision shape stays solid, re-run the installer"
            );
            return Ok(collision_layers::PlayerCollisionLayers::all_solid());
        }
        let rows = collision_layers::CollisionLayerRow::list_all(&self.conn)?;
        match collision_layers::PlayerCollisionLayers::from_rows(&rows) {
            Ok(layers) => Ok(layers),
            Err(error @ collision_layers::PlayerLayersError::CharacterLayerMissing { .. }) => {
                tracing::error!(
                    "collision layers unusable ({error}); every collision shape stays solid, re-run the installer"
                );
                Ok(collision_layers::PlayerCollisionLayers::all_solid())
            }
            Err(error) => Err(error.into()),
        }
    }

    #[instrument(skip(self))]
    pub fn get_perks(&self) -> anyhow::Result<Vec<perks::PerkRow>> {
        if !self.schema.perk_pipboy_columns_present {
            return Ok(Vec::new());
        }
        perks::PerkRow::list_all(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_perk_chart(&self) -> anyhow::Result<Vec<perks::PerkChartRow>> {
        if !self.schema.perk_chart_columns_present {
            return Ok(Vec::new());
        }
        perks::PerkChartRow::list_all(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_special_attributes(
        &self,
    ) -> anyhow::Result<Vec<special_attributes::SpecialAttributeRow>> {
        if !self.schema.special_attribute_columns_present {
            return Ok(Vec::new());
        }
        special_attributes::SpecialAttributeRow::list_all(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_items(&self) -> anyhow::Result<Vec<items::ItemRow>> {
        items::ItemRow::list_all(&self.conn, self.schema)
    }

    /// Every component entry of every miscellaneous item, or `None` for a database converted
    /// before the installer extracted them.
    #[instrument(skip(self))]
    pub fn get_item_components(
        &self,
    ) -> anyhow::Result<Option<Vec<item_components::ItemComponentRow>>> {
        item_components::ItemComponentRow::list_all(&self.conn, self.schema)
    }

    /// The display name of each named component record, by form key.
    #[instrument(skip(self))]
    pub fn get_component_names(&self) -> anyhow::Result<std::collections::HashMap<String, String>> {
        item_components::component_names(&self.conn)
    }

    /// The factions of an NPC base record, or `None` for a database converted before the
    /// installer extracted them.
    #[instrument(skip(self))]
    pub fn get_npc_factions(
        &self,
        npc: &str,
    ) -> anyhow::Result<Option<Vec<npc_factions::NpcFactionRow>>> {
        npc_factions::NpcFactionRow::for_npc(&self.conn, self.schema, npc)
    }

    /// The form key of the keyword with this editor id; `None` when no keyword has it, an error
    /// when several do.
    #[instrument(skip(self))]
    pub fn get_keyword_form_key(&self, editor_id: &str) -> anyhow::Result<Option<String>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT form_key FROM keywords WHERE editor_id = ?")?;
        let mut form_keys = stmt
            .query_map(rusqlite::params![editor_id], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        match form_keys.len() {
            0 | 1 => Ok(form_keys.pop()),
            count => anyhow::bail!("{count} keywords have the editor id '{editor_id}'"),
        }
    }

    /// The subgraph rows the race itself stores, in record order; empty for a race that takes
    /// its subgraphs from a template. Errors when the installer has not extracted them.
    #[instrument(skip(self))]
    pub fn get_race_subgraph_rows(
        &self,
        race: &str,
    ) -> anyhow::Result<Vec<race_subgraphs::RaceSubgraphRow>> {
        race_subgraphs::RaceSubgraphRow::list_for_race(&self.conn, race)
    }

    /// The race the race takes its subgraphs from; errors when the race is unknown.
    #[instrument(skip(self))]
    pub fn get_race_template(&self, race: &str) -> anyhow::Result<Option<String>> {
        race_subgraphs::template_race(&self.conn, race)
    }

    /// The addons the armor is worn through, in record order; errors when a link names an addon
    /// the database lacks.
    #[instrument(skip(self))]
    pub fn get_armor_addons(
        &self,
        armor: &str,
    ) -> anyhow::Result<Vec<armor_addons::ArmorAddonRow>> {
        armor_addons::ArmorAddonRow::list_for_armor(&self.conn, armor)
    }

    /// The addon index the armor's default mods select, see [`armor_addons::default_addon_index`].
    #[instrument(skip(self))]
    pub fn get_default_addon_index(&self, armor: &str) -> anyhow::Result<Option<u32>> {
        armor_addons::default_addon_index(&self.conn, armor)
    }

    /// The naked-skin armor and the armor race of the race; errors when the race is unknown.
    #[instrument(skip(self))]
    pub fn get_race_outfit(&self, race: &str) -> anyhow::Result<armor_addons::RaceOutfit> {
        armor_addons::race_outfit(&self.conn, race)
    }

    /// The form key of the race with this editor id; `None` when no race has it, an error when
    /// several do.
    #[instrument(skip(self))]
    pub fn get_race_form_key(&self, editor_id: &str) -> anyhow::Result<Option<String>> {
        race_subgraphs::race_form_key(&self.conn, editor_id)
    }

    #[instrument(skip(self))]
    pub fn get_map_markers(
        &self,
        worldspace: &str,
    ) -> anyhow::Result<Vec<map_markers::MapMarkerRow>> {
        if !self.schema.map_marker_columns_present {
            return Ok(Vec::new());
        }
        map_markers::MapMarkerRow::list_for_worldspace(worldspace, &self.conn)
    }

    /// Regions with a map entry; none for a database without the map priority column.
    #[instrument(skip(self))]
    pub fn get_map_regions(&self) -> anyhow::Result<Vec<map_regions::MapRegion>> {
        map_regions::get_all(&self.conn, self.schema)
    }

    #[instrument(skip(self))]
    pub fn get_worldspace_map_image(&self, worldspace: &str) -> anyhow::Result<Option<String>> {
        if !self.schema.worldspace_map_image_column_present {
            return Ok(None);
        }
        Worldspace::map_image(worldspace, &self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_cell(&self, x: i32, y: i32, worldspace: &str) -> anyhow::Result<Cell> {
        Cell::get(x, y, worldspace, &self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_cell_by_form_key(&self, form_key: &str) -> anyhow::Result<Cell> {
        Cell::get_by_form_key(form_key, &self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_cell_by_editor_id(&self, editor_id: &str) -> anyhow::Result<Option<Cell>> {
        Cell::get_by_editor_id(editor_id, &self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_cells(&self, worldspace: &str) -> anyhow::Result<Vec<Cell>> {
        Cell::get_for_worldspace(worldspace, &self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_interior_cells(&self) -> anyhow::Result<Vec<Cell>> {
        Cell::list_interiors(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_interior_lighting(&self) -> anyhow::Result<InteriorLightingRows> {
        Cell::list_interior_lighting(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_populated_cell(&self, worldspace: &str) -> anyhow::Result<Cell> {
        Cell::get_populated_cell(worldspace, &self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_cells_in_range(
        &self,
        worldspace: &str,
        x_min: i32,
        x_max: i32,
        y_min: i32,
        y_max: i32,
    ) -> anyhow::Result<Vec<Cell>> {
        Cell::get_in_range(worldspace, x_min, x_max, y_min, y_max, &self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_landscape(&self, cell: &str, grid_x: i32, grid_y: i32) -> anyhow::Result<Landscape> {
        Landscape::get(cell, grid_x, grid_y, &self.conn)
    }

    /// The LAND of an exterior grid cell of a worldspace: its own, else the one
    /// it inherits from a parent worldspace whose `PNAM` defers land data to it.
    /// `None` when no worldspace of the chain has LAND for the cell.
    #[instrument(skip(self))]
    pub fn get_landscape_at(
        &self,
        worldspace: &str,
        grid_x: i32,
        grid_y: i32,
    ) -> anyhow::Result<Option<Landscape>> {
        if let Some(own) = Landscape::get_in_worldspace(worldspace, grid_x, grid_y, &self.conn)? {
            return Ok(Some(own));
        }
        let lineage = self.worldspace_lineage(worldspace)?;
        let owner = owner_index(&lineage, parent_use::LAND_DATA);
        for parent in &lineage[1..=owner] {
            let inherited =
                Landscape::get_in_worldspace(&parent.form_key, grid_x, grid_y, &self.conn)?;
            if inherited.is_some() {
                return Ok(inherited);
            }
        }
        Ok(None)
    }

    /// The form key of the worldspace whose LOD data (terrain tiles, LOD water
    /// form) the worldspace uses: itself, or the nearest parent it does not
    /// defer its LOD data past.
    #[instrument(skip(self))]
    pub fn lod_data_owner(&self, worldspace: &str) -> anyhow::Result<String> {
        let lineage = self.worldspace_lineage(worldspace)?;
        let owner = owner_index(&lineage, parent_use::LOD_DATA);
        Ok(lineage[owner].form_key.clone())
    }

    /// The worldspace and its parents, nearest first. A database converted
    /// before the installer extracted `PNAM` defers nothing to any parent.
    fn worldspace_lineage(&self, worldspace: &str) -> anyhow::Result<Vec<ParentLink>> {
        walk_parents(worldspace, |form_key| {
            let water = self.get_worldspace_water(form_key)?;
            Ok(ParentLink {
                form_key: form_key.to_owned(),
                parent: water.parent_worldspace,
                parent_flags: water.parent_flags.unwrap_or(0),
            })
        })
    }

    #[instrument(skip(self, cells))]
    pub fn get_landscapes(&self, cells: &[Cell]) -> anyhow::Result<Vec<Landscape>> {
        Landscape::get_for_cells(cells, &self.conn)
    }

    /// The navigation meshes of one cell (exterior or interior), or none for a database
    /// converted before the installer extracted them. Stub rows without geometry are skipped.
    #[instrument(skip(self))]
    pub fn get_navmeshes_for_cell(
        &self,
        cell_form_key: &str,
    ) -> anyhow::Result<Vec<NavMeshRecord>> {
        if !self.schema.navmesh_columns_present {
            return Ok(Vec::new());
        }
        navigation_meshes::get_for_cell(cell_form_key, &self.conn)
    }

    /// Every navigation mesh with geometry; see [`Self::get_navmeshes_for_cell`].
    #[instrument(skip(self))]
    pub fn get_all_navmeshes(&self) -> anyhow::Result<Vec<NavMeshRecord>> {
        if !self.schema.navmesh_columns_present {
            return Ok(Vec::new());
        }
        navigation_meshes::get_all(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_placed_objects(&self, cell: &str) -> anyhow::Result<Vec<PlacedObject>> {
        PlacedObject::get(cell, &self.conn, self.schema)
    }

    /// Where the placed reference `form_key` stands in Bethesda space; none when the database has
    /// no position for it.
    pub fn get_placed_position(&self, form_key: &str) -> anyhow::Result<Option<[f64; 3]>> {
        placed_objects::position_of(&self.conn, form_key)
    }

    #[instrument(skip(self, cells))]
    pub fn get_placed_objects_batched(&self, cells: &[Cell]) -> anyhow::Result<Vec<PlacedObject>> {
        PlacedObject::get_for_cells(cells, &self.conn, self.schema)
    }

    /// Whether the script tables are present; without them no reference carries scripts.
    pub fn scripts_available(&self) -> bool {
        self.schema.script_tables_present
    }

    /// The scripts of each placed reference, its base form's merged with its own (see
    /// `scripts::merge_attachments`), by reference key; empty without the script tables.
    pub fn get_ref_scripts(
        &self,
        owners: &[scripts::ScriptOwner<'_>],
    ) -> anyhow::Result<std::collections::HashMap<String, Vec<scripts::AttachedScript>>> {
        if !self.scripts_available() {
            return Ok(std::collections::HashMap::new());
        }
        scripts::ref_scripts(&self.conn, owners)
    }

    /// The linked references of `refs`, by reference; empty without the script tables.
    pub fn get_linked_refs(
        &self,
        refs: &[&str],
    ) -> anyhow::Result<std::collections::HashMap<String, Vec<scripts::LinkedRef>>> {
        if !self.scripts_available() {
            return Ok(std::collections::HashMap::new());
        }
        scripts::linked_refs(&self.conn, refs)
    }

    /// The quest, alias and fragment script attachments not removed; empty without the script
    /// tables.
    pub fn get_quest_attachments(&self) -> anyhow::Result<Vec<scripts::QuestAttachment>> {
        if !self.scripts_available() {
            return Ok(Vec::new());
        }
        scripts::quest_attachments(&self.conn)
    }

    /// Every fragment function row; empty without the script tables.
    pub fn get_script_fragments(&self) -> anyhow::Result<Vec<scripts::ScriptFragment>> {
        if !self.scripts_available() {
            return Ok(Vec::new());
        }
        scripts::script_fragments(&self.conn)
    }

    /// The record type (`ACTI`, `MISC`, ...) of every form of `forms` the database knows, by form
    /// key.
    pub fn get_record_types(
        &self,
        forms: &[&str],
    ) -> anyhow::Result<std::collections::HashMap<String, String>> {
        scripts::record_types(&self.conn, forms)
    }

    /// The XPRM primitive volumes of `refs`, by reference; an error without the
    /// `placed_primitives` table.
    pub fn get_placed_primitives(
        &self,
        refs: &[&str],
    ) -> anyhow::Result<std::collections::HashMap<String, placed_primitives::PlacedPrimitive>> {
        placed_primitives::of_refs(&self.conn, self.schema, refs)
    }

    /// The model path of every base form of `bases` that has one, by form key.
    pub fn get_base_model_paths(
        &self,
        bases: &[&str],
    ) -> anyhow::Result<std::collections::HashMap<String, String>> {
        placed_primitives::base_model_paths(&self.conn, bases)
    }

    /// Every enable-parent relation, by parent.
    pub fn get_enable_children(&self) -> anyhow::Result<scripts::EnableChildren> {
        scripts::enable_children(&self.conn)
    }

    /// The persistent placed references that carry scripts, own or of their base form, in every
    /// cell; empty without the script tables.
    pub fn get_scripted_persistent_objects(&self) -> anyhow::Result<Vec<PlacedObject>> {
        if !self.scripts_available() {
            return Ok(Vec::new());
        }
        PlacedObject::get_scripted_persistent(&self.conn, self.schema)
    }

    #[instrument(skip(self))]
    pub fn get_worldspace_persistent_objects(
        &self,
        worldspace: &str,
    ) -> anyhow::Result<Vec<PlacedObject>> {
        PlacedObject::get_worldspace_persistent(worldspace, &self.conn, self.schema)
    }

    /// The map and heading marker refs with these editor ids, resolved in one query.
    #[instrument(skip(self))]
    pub fn get_marker_refs_by_editor_ids(
        &self,
        editor_ids: &[&str],
    ) -> anyhow::Result<Vec<MarkerRef>> {
        MarkerRef::get_by_editor_ids(editor_ids, &self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_interior_anchors(&self) -> anyhow::Result<Vec<(String, f64, f64, f64)>> {
        PlacedObject::interior_anchors(&self.conn)
    }

    /// The Z rotation, in radians, of the `NorthMarker` of each interior cell that has one.
    #[instrument(skip(self))]
    pub fn get_interior_north_rotations(
        &self,
    ) -> anyhow::Result<std::collections::HashMap<String, f64>> {
        PlacedObject::interior_north_rotations(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_placed_teleports(&self) -> anyhow::Result<Vec<teleports::TeleportRecord>> {
        teleports::get_all(&self.conn, self.schema)
    }

    /// Enabled automatic load doors with their placements.
    #[instrument(skip(self))]
    pub fn get_walk_in_doors(&self) -> anyhow::Result<teleports::WalkInDoors> {
        teleports::get_walk_in_doors(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_teleport_into_cell(
        &self,
        cell_form_key: &str,
    ) -> anyhow::Result<Option<teleports::TeleportRecord>> {
        teleports::get_into_cell(cell_form_key, &self.conn, self.schema)
    }

    #[instrument(skip(self))]
    pub fn count_placed_teleports(&self) -> anyhow::Result<usize> {
        teleports::count(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_static(&self, form_key: &str) -> anyhow::Result<Static> {
        Static::get(form_key, &self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_statics(&self) -> anyhow::Result<Vec<Static>> {
        Static::get_all(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_furniture(&self) -> anyhow::Result<Vec<Furniture>> {
        Furniture::get_all(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_doors(&self) -> anyhow::Result<Vec<Door>> {
        Door::get_all(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_containers(&self) -> anyhow::Result<Vec<Container>> {
        Container::get_all(&self.conn, self.schema)
    }

    #[instrument(skip(self))]
    pub fn get_movable_statics(&self) -> anyhow::Result<Vec<MovableStatic>> {
        MovableStatic::get_all(&self.conn)
    }

    /// The MATT buoyancy rows, or `None` for a database converted before the
    /// installer extracted them.
    #[instrument(skip(self))]
    pub fn get_material_buoyancies(&self) -> anyhow::Result<Option<Vec<MaterialBuoyancyRow>>> {
        if !self.schema.material_type_columns_present {
            return Ok(None);
        }
        MaterialBuoyancyRow::get_all(&self.conn).map(Some)
    }

    /// Every weapon base with its default mod list, or `None` for a database
    /// converted before the installer extracted the default combination.
    #[instrument(skip(self))]
    pub fn get_weapons(&self) -> anyhow::Result<Option<Vec<WeaponRow>>> {
        if !self.schema.weapon_assembly_available() {
            return Ok(None);
        }
        WeaponRow::get_all(&self.conn).map(Some)
    }

    /// The model and attach point of each named modification (unknown keys
    /// have no row), or `None` for a database converted before the installer
    /// extracted them.
    #[instrument(skip(self, form_keys))]
    pub fn get_mod_models(&self, form_keys: &[String]) -> anyhow::Result<Option<Vec<ModModelRow>>> {
        if !self.schema.weapon_assembly_available() {
            return Ok(None);
        }
        ModModelRow::get_for_keys(form_keys, &self.conn).map(Some)
    }

    /// The models `form_key` is drawn from in the first-person view; `None` when it is not a
    /// weapon. Fails for a database converted before the installer extracted the weapons' first-person
    /// models and default mods.
    #[instrument(skip(self))]
    pub fn get_weapon_model(
        &self,
        form_key: &str,
    ) -> anyhow::Result<Option<weapon_models::WeaponModelRow>> {
        anyhow::ensure!(
            self.schema.weapon_assembly_available(),
            "the database predates weapon assembly"
        );
        weapon_models::WeaponModelRow::get(&self.conn, form_key)
    }

    /// The keywords of each weapon with its default mods on (see
    /// `assets::types::weapon_keywords`), by weapon form key. A database converted before the
    /// installer extracted the default combination gives the records' own keywords.
    #[instrument(skip(self))]
    pub fn get_weapon_keywords(&self) -> anyhow::Result<HashMap<String, Vec<String>>> {
        let items = self.get_items()?;
        let Some(weapons) = self.get_weapons()? else {
            return Ok(weapons::weapon_keywords(&items, &[], &[]));
        };
        let mods: Vec<String> = weapons
            .iter()
            .flat_map(|weapon| weapon.default_mods.iter().flatten().cloned())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let edits = ModKeywordRow::get_for_keys(&mods, &self.conn)?;
        Ok(weapons::weapon_keywords(&items, &weapons, &edits))
    }

    #[instrument(skip(self))]
    pub fn get_movement_type(&self, editor_id: &str) -> anyhow::Result<MovementType> {
        MovementType::get(editor_id, &self.conn)
    }

    /// Every movement type record, each read on its own.
    #[instrument(skip(self))]
    pub fn get_movement_types(&self) -> anyhow::Result<Vec<anyhow::Result<MovementType>>> {
        MovementType::get_all(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_activators(&self) -> anyhow::Result<Vec<Activator>> {
        Activator::get_all(&self.conn, self.schema)
    }

    #[instrument(skip(self))]
    pub fn get_flora(&self) -> anyhow::Result<Vec<Flora>> {
        Flora::get_all(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_trees(&self) -> anyhow::Result<Vec<Tree>> {
        Tree::get_all(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_lights(&self) -> anyhow::Result<Vec<Light>> {
        Light::get_all(&self.conn, self.schema)
    }

    #[instrument(skip(self))]
    pub fn get_addon_nodes(&self) -> anyhow::Result<addon_nodes::AddonNodes> {
        Ok(addon_nodes::AddonNodes::load(&self.conn)?)
    }

    #[instrument(skip(self))]
    pub fn get_lighting_templates(&self) -> anyhow::Result<Vec<LightingTemplate>> {
        LightingTemplate::get_all(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_static_collections(&self) -> anyhow::Result<Vec<StaticCollection>> {
        StaticCollection::get_all(&self.conn)
    }

    pub fn get_worldspace_climate(&self, worldspace: &str) -> rusqlite::Result<Option<String>> {
        weather::get_worldspace_climate(worldspace, &self.conn)
    }

    pub fn get_climate_data(&self, climate: &str) -> rusqlite::Result<Option<String>> {
        weather::get_climate_data(climate, &self.conn)
    }

    pub fn get_climate_sun_textures(
        &self,
        climate: &str,
    ) -> rusqlite::Result<(Option<String>, Option<String>)> {
        weather::get_climate_sun_textures(climate, &self.conn)
    }

    pub fn get_image_space_data(&self, form_key: &str) -> rusqlite::Result<Option<String>> {
        weather::get_image_space_data(form_key, &self.conn)
    }

    /// The form key the default object manager assigns to `slot` (`LSIS`, ...); `None` when the
    /// slot is unassigned or absent.
    pub fn get_default_object(&self, slot: &str) -> rusqlite::Result<Option<String>> {
        rows::default_object_slot(&self.conn, slot).map(|assigned| match assigned {
            rows::DefaultObjectSlot::Target(target) => Some(target),
            rows::DefaultObjectSlot::Absent | rows::DefaultObjectSlot::Empty => None,
        })
    }

    /// Every leveled item list; errors on the first malformed row, naming the list.
    pub fn get_leveled_items(&self) -> anyhow::Result<Vec<leveled_items::LeveledItemRow>> {
        leveled_items::LeveledItemRow::list_all(&self.conn, self.schema)
    }

    pub fn get_weather(&self, form_key: &str) -> rusqlite::Result<weather::WeatherRow> {
        let schema = self.schema();
        weather::get_weather(
            form_key,
            weather::WeatherColumns {
                fog: schema.weather_fog_column_present,
                fog_scales: schema.weather_fog_scales_column_present,
            },
            &self.conn,
        )
    }

    /// The weather columns of the library; only call when
    /// [`DbSchema::weather_library_columns_present`] holds.
    pub fn get_weather_library_row(
        &self,
        form_key: &str,
    ) -> rusqlite::Result<weather_library::WeatherLibraryRow> {
        weather_library::get_weather_library_row(form_key, &self.conn)
    }

    pub fn get_particle_geometry(
        &self,
        form_key: &str,
    ) -> rusqlite::Result<weather_library::ParticleGeometryRow> {
        weather_library::get_particle_geometry(
            form_key,
            self.schema().particle_material_data_column_present,
            &self.conn,
        )
    }

    /// `QueryReturnedNoRows` when the climate is unknown.
    pub fn get_climate_volatility(&self, climate: &str) -> rusqlite::Result<Option<i64>> {
        weather_library::get_climate_volatility(climate, &self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_worldspace(&self, form_key: &str) -> anyhow::Result<Worldspace> {
        Worldspace::get(form_key, &self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_worldspaces(&self) -> anyhow::Result<Vec<Worldspace>> {
        Worldspace::list_all(&self.conn)
    }

    /// `Ok(None)` when the database has no global with this editor id.
    #[instrument(skip(self))]
    pub fn get_global(&self, editor_id: &str) -> anyhow::Result<Option<f32>> {
        Ok(globals::get_global(editor_id, &self.conn)?)
    }

    /// Every global with its start value, independent of the catalogs that compare against them.
    #[instrument(skip(self))]
    pub fn get_globals(&self) -> anyhow::Result<globals::GlobalTable> {
        globals::load_global_table(&self.conn, self.schema)
    }

    /// Every placed actor (ACHR) with its base.
    #[instrument(skip(self))]
    pub fn get_placed_actors(&self) -> anyhow::Result<Vec<placed_objects::PlacedActor>> {
        placed_objects::PlacedActor::get_all(&self.conn)
    }

    /// `Ok(None)` when the database has no game setting with this editor id.
    #[instrument(skip(self))]
    pub fn get_game_setting_number(&self, editor_id: &str) -> anyhow::Result<Option<f32>> {
        game_settings::get_game_setting_number(editor_id, &self.conn)
    }

    /// `Ok(None)` when the database has no game setting with this editor id.
    #[instrument(skip(self))]
    pub fn get_game_setting_string(&self, editor_id: &str) -> anyhow::Result<Option<String>> {
        game_settings::get_game_setting_string(editor_id, &self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_water(&self, form_key: &str) -> anyhow::Result<Water> {
        Water::get(form_key, &self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_waters(&self) -> anyhow::Result<Vec<Water>> {
        Water::get_all(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_cell_water(&self, cell_form_key: &str) -> anyhow::Result<CellWater> {
        CellWater::get(cell_form_key, &self.conn, self.schema)
    }

    #[instrument(skip(self))]
    pub fn get_worldspace_water(&self, form_key: &str) -> anyhow::Result<WorldspaceWater> {
        WorldspaceWater::get(form_key, &self.conn, self.schema)
    }

    #[instrument(skip(self))]
    pub fn get_exterior_cell_waters(
        &self,
        worldspace_form_key: &str,
    ) -> anyhow::Result<std::collections::HashMap<(i32, i32), CellWater>> {
        CellWater::exterior_with_water(worldspace_form_key, &self.conn, self.schema)
    }

    #[instrument(skip(self))]
    pub fn get_lod_water_quads(
        &self,
        worldspace_form_key: &str,
    ) -> anyhow::Result<Vec<LodWaterQuad>> {
        LodWaterQuad::for_worldspace(worldspace_form_key, &self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_placed_water_refs(
        &self,
        cell_form_key: &str,
    ) -> anyhow::Result<Vec<PlacedWaterRef>> {
        PlacedWaterRef::get_for_cell(cell_form_key, &self.conn, self.schema)
    }

    #[instrument(skip(self))]
    pub fn get_cells_with_placed_water(
        &self,
        limit: usize,
    ) -> anyhow::Result<Vec<(String, usize)>> {
        PlacedWaterRef::cells_with_placed_water(limit, &self.conn)
    }

    #[cfg(test)]
    #[instrument(skip(self))]
    pub fn get_interior_cells_placing(&self, base_objects: &[&str]) -> anyhow::Result<Vec<String>> {
        PlacedObject::interior_cells_placing(base_objects, &self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_landscape_textures(&self) -> anyhow::Result<Vec<LandscapeTextureDiffuse>> {
        LandscapeTextureDiffuse::get_all(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_texture_set_diffuse(&self, form_key: &str) -> anyhow::Result<Option<String>> {
        LandscapeTextureDiffuse::texture_set_diffuse(&self.conn, form_key)
    }

    #[instrument(skip(self))]
    pub fn get_grasses(&self) -> anyhow::Result<Vec<GrassRow>> {
        GrassRow::get_all(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_ltex_grasses(&self) -> anyhow::Result<Vec<LtexGrassRow>> {
        LtexGrassRow::get_all(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_base_material_swaps(
        &self,
    ) -> anyhow::Result<std::collections::HashMap<String, String>> {
        material_swaps::get_base_material_swaps(&self.conn)
    }

    #[instrument(skip(self))]
    pub fn get_material_swap_entries(
        &self,
    ) -> anyhow::Result<
        std::collections::HashMap<String, std::sync::Arc<Vec<material_swaps::SwapEntry>>>,
    > {
        material_swaps::get_material_swap_entries(&self.conn, self.schema)
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::database_with;

    #[test]
    fn voice_data_accessor_returns_rows() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        super::voice_files::tests::voice_tables(&conn);
        let db = super::DbClient::from_connection(conn).unwrap();

        assert_eq!(
            db.get_voice_lines()
                .unwrap()
                .files
                .file_key("info-key", "speaker-key", 3),
            Ok("clip-b")
        );
    }

    #[test]
    fn a_record_and_a_placed_container_are_found_whatever_the_case_of_the_key() {
        let db = database_with(
            "INSERT INTO records (form_key, record_type, source_plugin) VALUES ('0A0B0C:Test.esm', 'MISC', 'Test.esm');
             INSERT INTO containers (form_key) VALUES ('0C0001:Test.esm');
             INSERT INTO placed_objects (form_key, base_object, object_type)
             VALUES ('0F0001:Test.esm', '0C0001:Test.esm', 'PlacedObject'),
                    ('0F0002:Test.esm', '0A0B0C:Test.esm', 'PlacedObject');",
        );

        assert_eq!(
            db.get_record_key("0a0b0c:TEST.ESM").unwrap().as_deref(),
            Some("0A0B0C:Test.esm")
        );
        assert_eq!(db.get_record_key("0A0B0D:Test.esm").unwrap(), None);
        assert_eq!(
            db.get_placed_container_key("0f0001:test.esm")
                .unwrap()
                .as_deref(),
            Some("0F0001:Test.esm")
        );
        assert_eq!(
            db.get_placed_container_key("0F0002:Test.esm").unwrap(),
            None,
            "an item, not a container"
        );
    }

    #[test]
    fn a_keyword_is_found_by_its_editor_id() {
        let db = database_with(
            "INSERT INTO keywords (form_key, editor_id) VALUES ('0A:T.esm', 'Alpha'), ('0B:T.esm', 'Beta');",
        );

        assert_eq!(
            db.get_keyword_form_key("Beta").unwrap().as_deref(),
            Some("0B:T.esm")
        );
        assert_eq!(db.get_keyword_form_key("Gamma").unwrap(), None);
    }

    #[test]
    fn two_keywords_with_one_editor_id_are_an_error() {
        let db = database_with(
            "INSERT INTO keywords (form_key, editor_id) VALUES ('0A:T.esm', 'Alpha'), ('0B:T.esm', 'Alpha');",
        );

        let error = db.get_keyword_form_key("Alpha").unwrap_err().to_string();

        assert_eq!(error, "2 keywords have the editor id 'Alpha'");
    }
}
