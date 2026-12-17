//! The script data of a full-detail cell, read on the cell worker with the rest of the cell, and
//! the enable state scripts gave references this session, which every later cell load honours.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Instant;

use crate::assets::db::DbClient;
use crate::assets::db::collision_layers::PlayerCollisionLayers;
use crate::assets::db::placed_objects::PlacedObject;
use crate::assets::db::scripts::{AttachedScript, EnableChildren, LinkedRef, ScriptOwner};
use crate::assets::script_files::{
    InstalledScripts, QUEST_SCRIPTS, REFERENCE_SCRIPTS, ReadAheadReport, SCRIPT_REACH,
    ScriptPrefetch,
};
use crate::papyrus::LOG_TARGET;
use crate::rendering::trigger_volumes::{TriggerShapes, TriggerVolume};

/// How many files the quest read-ahead has in flight: on a cold disk each read takes about a
/// millisecond or more waiting, not working, and the new game waits for the last one.
const QUEST_READ_THREADS: usize = 8;

/// The `placed_objects.object_type` prefix of placed actors.
const PLACED_NPC_PREFIX: &str = "PlacedNpc";

/// The native script type of a placed reference by its `object_type`: placed actors are `Actor`,
/// everything else an `ObjectReference`.
pub(crate) fn native_type_of(object_type: Option<&str>) -> &'static str {
    match object_type {
        Some(kind) if kind.starts_with(PLACED_NPC_PREFIX) => "Actor",
        _ => "ObjectReference",
    }
}

/// The native script type of a base record by its record signature, as the Creation Kit names
/// the script types; `Form` for a record type without a script type of its own here.
pub(crate) fn base_native_type_of(record_type: &str) -> &'static str {
    match record_type {
        "NPC_" => "ActorBase",
        "ACTI" => "Activator",
        "TACT" => "TalkingActivator",
        "FURN" => "Furniture",
        "DOOR" => "Door",
        "CONT" => "Container",
        "STAT" => "Static",
        "FLOR" => "Flora",
        "WEAP" => "Weapon",
        "ARMO" => "Armor",
        "BOOK" => "Book",
        "KEYM" => "Key",
        "MISC" => "MiscObject",
        "ALCH" => "Potion",
        "AMMO" => "Ammo",
        "LIGH" => "Light",
        "TERM" => "Terminal",
        "NOTE" => "Note",
        "LVLN" => "LeveledActor",
        _ => "Form",
    }
}

/// The base form of a placed reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BaseForm {
    pub key: String,
    pub native_type: &'static str,
}

/// The base record types whose references the player activates in the original: activators
/// (talking ones too), furniture, doors, containers, actors, terminals and flora. Items are taken
/// and movable statics grabbed instead, whatever scripts they carry.
const ACTIVATED_RECORD_TYPES: [&str; 9] = [
    "ACTI", "TACT", "FURN", "DOOR", "CONT", "NPC_", "LVLN", "TERM", "FLOR",
];

/// Whether the player activates a reference of this base record type (see
/// [`ACTIVATED_RECORD_TYPES`]); a placed actor always counts, whatever its base.
pub(crate) fn is_activated_kind(record_type: Option<&str>, object_type: Option<&str>) -> bool {
    native_type_of(object_type) == "Actor"
        || record_type.is_some_and(|kind| ACTIVATED_RECORD_TYPES.contains(&kind))
}

/// One placed reference of a cell as scripts see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScriptPlacement {
    pub key: String,
    pub native_type: &'static str,
    /// The enable state the data gives it (`initially_hidden` resolved by the installer).
    pub initially_enabled: bool,
    /// The player activates it in the original (by its base record type), so its scripts make
    /// it a target even where the engine has no default action for it.
    pub activated: bool,
    /// Its base form, when the data names one.
    pub base: Option<BaseForm>,
}

/// What the scripts of a full-detail cell need, built on the worker.
#[derive(Debug, Default)]
pub(crate) struct CellScripts {
    /// Every reference of the cell with a key, in placement order.
    pub placements: Vec<ScriptPlacement>,
    /// The scripts of the references that carry any, by reference key.
    pub scripts: HashMap<String, Vec<AttachedScript>>,
    /// The linked references of every reference of the cell that has any.
    pub linked: HashMap<String, Vec<LinkedRef>>,
    /// The enable state scripts set, as the cell load read it: the load built exactly the
    /// references it enables (see [`CellScripts::built`]).
    pub enable_state: Arc<HashMap<String, bool>>,
    /// The trigger volumes of the references that carry scripts, in world space.
    pub triggers: Vec<TriggerVolume>,
}

impl CellScripts {
    /// Whether the cell load built the 3D of `placement`: enabled in the state it read.
    pub(crate) fn built(&self, placement: &ScriptPlacement) -> bool {
        self.enable_state
            .get(&placement.key)
            .copied()
            .unwrap_or(placement.initially_enabled)
    }
}

/// Every enable-parent relation of the world, read once on a thread of its own at startup
/// (a scan of every placed reference, 0.6 to 1.4 s) so no cell load waits for it; empty until then.
pub(crate) type EnableIndex = Arc<OnceLock<EnableChildren>>;

/// The script data of every persistent placed reference that carries scripts, interior and
/// exterior, read once on the same startup thread after the enable-parent index; unset until
/// then. Its `triggers` stay empty: a volume follows its reference's drawn cell.
pub(crate) type PersistentScripts = Arc<OnceLock<Arc<CellScripts>>>;

/// Set once the scripts of every quest and alias were read ahead, whatever the outcome: the
/// quest attach pass starts then and links them from memory.
pub(crate) type QuestScriptsRead = Arc<OnceLock<()>>;

/// A scripted reference's cell came into the world or left it.
pub(crate) enum ScriptCellEvent {
    /// A full-detail cell was promoted: its references are drawn.
    Loaded(Arc<CellScripts>),
    /// A full-detail cell left the world.
    Unloaded(Arc<CellScripts>),
    /// Every cell left at once (worldspace or interior switch).
    Cleared,
}

/// The enable state scripts set this session, by reference key, read by every cell load. Writes
/// replace the whole map, so a worker reads one consistent copy without holding a lock.
#[derive(Clone, Default)]
pub(crate) struct EnableOverlay(Arc<RwLock<Arc<HashMap<String, bool>>>>);

impl EnableOverlay {
    /// The enable state a script gave `key` this session.
    pub(crate) fn get(&self, key: &str) -> Option<bool> {
        self.0
            .read()
            .expect("the enable overlay lock is never poisoned")
            .get(key)
            .copied()
    }

    /// How many references scripts enabled or disabled this session.
    pub(crate) fn len(&self) -> usize {
        self.0
            .read()
            .expect("the enable overlay lock is never poisoned")
            .len()
    }

    pub(crate) fn snapshot(&self) -> Arc<HashMap<String, bool>> {
        Arc::clone(
            &self
                .0
                .read()
                .expect("the enable overlay lock is never poisoned"),
        )
    }

    pub(crate) fn set_all(&self, changes: &[(String, bool)]) {
        if changes.is_empty() {
            return;
        }
        let mut guard = self
            .0
            .write()
            .expect("the enable overlay lock is never poisoned");
        let map = Arc::make_mut(&mut guard);
        for (key, enabled) in changes {
            map.insert(key.clone(), *enabled);
        }
    }
}

/// Whether a reference is enabled: as scripts set it this session, else as the data gives it.
pub(crate) fn is_enabled(overlay: &HashMap<String, bool>, obj: &PlacedObject) -> bool {
    obj.form_key
        .as_deref()
        .and_then(|key| overlay.get(key).copied())
        .unwrap_or(!obj.initially_hidden)
}

/// The worker side of the script data: whether the database has it, the enable overlay, the
/// enable-parent index, the persistent references' script data, the compiled scripts read ahead
/// for the machine and the trigger volumes.
pub(crate) struct ScriptData {
    pub available: bool,
    pub overlay: EnableOverlay,
    pub enable_index: EnableIndex,
    pub persistent: PersistentScripts,
    pub quest_scripts_read: QuestScriptsRead,
    pub prefetch: Arc<ScriptPrefetch<InstalledScripts>>,
    triggers: TriggerShapes,
}

impl ScriptData {
    pub(crate) fn new(db: &DbClient, asset_root: &Path) -> Self {
        let layers = db.get_player_collision_layers().unwrap_or_else(|error| {
            tracing::error!(target: LOG_TARGET, "the collision layers cannot be read ({error:#}); the player sets off no trigger");
            PlayerCollisionLayers::all_solid()
        });
        Self {
            available: db.scripts_available(),
            overlay: EnableOverlay::default(),
            enable_index: EnableIndex::default(),
            persistent: PersistentScripts::default(),
            quest_scripts_read: QuestScriptsRead::default(),
            prefetch: Arc::new(ScriptPrefetch::new(InstalledScripts::new(asset_root))),
            triggers: TriggerShapes::new(asset_root, layers),
        }
    }

    /// Reads the scripts every placed reference's, quest's and alias's scripts extend, and their
    /// parents, for the machine to link when it starts instead of reading them on the frame thread.
    pub(crate) fn read_reference_scripts_ahead(&self) -> ReadAheadReport {
        self.prefetch
            .read_ahead(REFERENCE_SCRIPTS.into_iter().chain(QUEST_SCRIPTS), 0)
    }

    /// Reads ahead the scripts the data attaches to quests, aliases and stage fragments, with
    /// their parents and what their code reaches, so the quest attach pass links them from memory
    /// instead of reading them on the frame thread; then says so in `quest_scripts_read`. A failed
    /// read is logged and leaves them to be read when the pass reaches them. Several threads read
    /// at once, as the reads wait on the disk.
    pub(crate) fn read_quest_scripts_ahead(&self, db: &DbClient) -> ReadAheadReport {
        let attachments = db.get_quest_attachments().unwrap_or_else(|error| {
            tracing::error!(target: LOG_TARGET, "the quest and alias scripts cannot be read ({error:#}); they are read when attached");
            Vec::new()
        });
        let mut names: Vec<&str> = attachments
            .iter()
            .map(|attachment| attachment.script.as_str())
            .collect();
        names.sort_unstable();
        names.dedup();
        let started = Instant::now();
        let report = self
            .prefetch
            .read_ahead_across(&names, SCRIPT_REACH, QUEST_READ_THREADS);
        tracing::info!(
            target: LOG_TARGET,
            "quest read-ahead finished: {} scripts, {} bytes, {:?}",
            report.scripts,
            report.bytes,
            started.elapsed()
        );
        self.mark_quest_scripts_read();
        report
    }

    /// Lets the quest attach pass start, also when the scripts could not be read ahead.
    pub(crate) fn mark_quest_scripts_read(&self) {
        self.quest_scripts_read.set(()).ok();
    }

    /// Marks the quest scripts as read when the returned guard drops, so every exit of the
    /// read-ahead thread, a panic included, lets the quest attach pass start.
    pub(crate) fn mark_quest_scripts_read_on_exit(&self) -> QuestScriptsReadMark<'_> {
        QuestScriptsReadMark(self)
    }

    /// Reads the enable-parent index into `enable_index`; a failed read leaves it empty and is
    /// logged: Enable and Disable then reach no children.
    pub(crate) fn load_enable_index(&self, db: &DbClient) {
        let children = db.get_enable_children().unwrap_or_else(|error| {
            tracing::error!(
                target: LOG_TARGET,
                "the enable parents cannot be read ({error:#}); Enable and Disable reach no children"
            );
            EnableChildren::default()
        });
        if self.enable_index.set(children).is_err() {
            tracing::warn!(target: LOG_TARGET, "the enable-parent index was read twice; the first read stays");
        }
    }

    /// Reads the script data of every persistent placed reference that carries scripts into
    /// `persistent`, reading their scripts ahead as a cell load does. A failed read is logged and
    /// leaves the data empty: those references then attach only when their cell is drawn.
    pub(crate) fn load_persistent(&self, db: &DbClient) {
        let objects = db.get_scripted_persistent_objects().unwrap_or_else(|error| {
            tracing::error!(
                target: LOG_TARGET,
                "the persistent references with scripts cannot be read ({error:#}); they attach only when their cell is drawn"
            );
            Vec::new()
        });
        let refs: Vec<&PlacedObject> = objects
            .iter()
            .filter(|obj| obj.form_key.is_some())
            .collect();
        let persistent = self.references(db, &refs);
        tracing::info!(
            target: LOG_TARGET,
            "session start: {} persistent references with scripts read",
            persistent.scripts.len()
        );
        if self.persistent.set(Arc::new(persistent)).is_err() {
            tracing::warn!(target: LOG_TARGET, "the persistent references were read twice; the first read stays");
        }
    }

    /// The script data of a full-detail cell with these references; `None` without script
    /// tables. A failed read leaves the part empty and is logged: the cell still loads.
    pub(crate) fn cell<'a>(
        &self,
        db: &DbClient,
        placements: impl Iterator<Item = &'a PlacedObject>,
    ) -> Option<Arc<CellScripts>> {
        if !self.available {
            return None;
        }
        let refs: Vec<&PlacedObject> = placements.filter(|obj| obj.form_key.is_some()).collect();
        let mut cell = self.references(db, &refs);
        let scripted: Vec<&PlacedObject> = refs
            .iter()
            .copied()
            .filter(|obj| {
                obj.form_key
                    .as_deref()
                    .is_some_and(|key| cell.scripts.contains_key(key))
            })
            .collect();
        cell.triggers = self.triggers.volumes(db, &scripted);
        Some(Arc::new(cell))
    }

    /// Everything but the trigger volumes for these references (each with a key): their
    /// scripts, read ahead, their links and how the player meets them.
    fn references(&self, db: &DbClient, refs: &[&PlacedObject]) -> CellScripts {
        let enable_state = self.overlay.snapshot();
        let owners: Vec<ScriptOwner<'_>> = refs
            .iter()
            .filter_map(|obj| {
                Some(ScriptOwner {
                    reference: obj.form_key.as_deref()?,
                    base: obj.base_object.as_deref()?,
                })
            })
            .collect();
        let keys: Vec<&str> = refs
            .iter()
            .filter_map(|obj| obj.form_key.as_deref())
            .collect();
        let scripts = db.get_ref_scripts(&owners).unwrap_or_else(|error| {
            tracing::error!(target: LOG_TARGET, "the scripts of placed references cannot be read ({error:#}); those references run none");
            HashMap::new()
        });
        self.prefetch.read_ahead(
            scripts
                .values()
                .flatten()
                .map(|script| script.name.as_str()),
            SCRIPT_REACH,
        );
        let linked = db.get_linked_refs(&keys).unwrap_or_else(|error| {
            tracing::error!(target: LOG_TARGET, "the linked references of placed references cannot be read ({error:#}); GetLinkedRef finds none of theirs");
            HashMap::new()
        });
        let mut bases: Vec<&str> = owners.iter().map(|owner| owner.base).collect();
        bases.sort_unstable();
        bases.dedup();
        let record_types = db.get_record_types(&bases).unwrap_or_else(|error| {
            tracing::error!(target: LOG_TARGET, "the base record types of placed references cannot be read ({error:#}); their scripted ones are activated only where the engine has a default action");
            HashMap::new()
        });
        let placements = refs
            .iter()
            .filter_map(|obj| {
                let record_type = obj
                    .base_object
                    .as_deref()
                    .and_then(|base| record_types.get(base))
                    .map(String::as_str);
                let base = obj.base_object.as_ref().map(|key| BaseForm {
                    key: key.clone(),
                    native_type: record_type.map_or("Form", base_native_type_of),
                });
                Some(ScriptPlacement {
                    key: obj.form_key.clone()?,
                    native_type: native_type_of(obj.object_type.as_deref()),
                    initially_enabled: !obj.initially_hidden,
                    activated: is_activated_kind(record_type, obj.object_type.as_deref()),
                    base,
                })
            })
            .collect();
        CellScripts {
            placements,
            scripts,
            linked,
            enable_state,
            triggers: Vec::new(),
        }
    }
}

/// Marks the quest scripts as read when it drops (see
/// [`ScriptData::mark_quest_scripts_read_on_exit`]).
pub(crate) struct QuestScriptsReadMark<'a>(&'a ScriptData);

impl Drop for QuestScriptsReadMark<'_> {
    fn drop(&mut self) {
        self.0.mark_quest_scripts_read();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_while_the_scripts_are_read_ahead_still_lets_the_quest_pass_start() {
        let db = crate::assets::db::test_support::database_with(CELL);
        let root = tempfile::tempdir().unwrap();
        let data = ScriptData::new(&db, root.path());

        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _mark = data.mark_quest_scripts_read_on_exit();
            panic!("the read failed");
        }));

        assert!(panicked.is_err());
        assert!(data.quest_scripts_read.get().is_some());
    }

    #[test]
    fn placed_actors_are_actors_and_everything_else_an_object_reference() {
        assert_eq!(native_type_of(Some("PlacedNpcBinaryOverlay")), "Actor");
        assert_eq!(
            native_type_of(Some("PlacedObjectBinaryOverlay")),
            "ObjectReference"
        );
        assert_eq!(native_type_of(None), "ObjectReference");
    }

    #[test]
    fn a_base_record_is_typed_as_the_scripts_name_it_and_an_unlisted_one_is_a_form() {
        assert_eq!(base_native_type_of("NPC_"), "ActorBase");
        assert_eq!(base_native_type_of("FURN"), "Furniture");
        assert_eq!(base_native_type_of("ALCH"), "Potion");
        assert_eq!(base_native_type_of("QUST"), "Form");
    }

    #[test]
    fn activators_furniture_doors_containers_actors_terminals_and_flora_are_activated() {
        for kind in [
            "ACTI", "TACT", "FURN", "DOOR", "CONT", "NPC_", "LVLN", "TERM", "FLOR",
        ] {
            assert!(is_activated_kind(Some(kind), None), "{kind}");
        }
        assert!(is_activated_kind(None, Some("PlacedNpcBinaryOverlay")));
    }

    #[test]
    fn items_movable_statics_statics_and_lights_are_not_activated() {
        for kind in [
            "MISC", "WEAP", "ARMO", "AMMO", "BOOK", "ALCH", "KEYM", "HOLT", "MSTT", "STAT", "LIGH",
        ] {
            assert!(
                !is_activated_kind(Some(kind), Some("PlacedObjectBinaryOverlay")),
                "{kind}"
            );
        }
        assert!(!is_activated_kind(None, None));
    }

    const CELL: &str = "
        INSERT INTO records (form_key, record_type, source_plugin) VALUES
          ('LEVER_BASE', 'ACTI', 'T.esm'), ('PISTOL_BASE', 'WEAP', 'T.esm');
        INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
            position_x, position_y, position_z, rotation_x, rotation_y, rotation_z, scale) VALUES
          ('LEVER', 'C', 'LEVER_BASE', 'PlacedObjectBinaryOverlay', 0, 0, 0, 0, 0, 0, 1),
          ('PISTOL', 'C', 'PISTOL_BASE', 'PlacedObjectBinaryOverlay', 0, 0, 0, 0, 0, 0, 1);
        INSERT INTO script_attachments VALUES
          ('LEVER', 'ref', NULL, 0, 'Lever', 0, '[]'),
          ('PISTOL', 'ref', NULL, 0, 'PistolTake', 0, '[]');";

    fn cell_of(db: &DbClient) -> Option<Arc<CellScripts>> {
        let placed = db.get_placed_objects("C").unwrap();
        let root = tempfile::tempdir().unwrap();
        ScriptData::new(db, root.path()).cell(db, placed.iter())
    }

    #[test]
    fn a_cell_knows_which_scripted_references_the_player_activates_by_their_base_type() {
        let db = crate::assets::db::test_support::database_with(CELL);

        let cell = cell_of(&db).unwrap();

        let activated: Vec<(&str, bool)> = cell
            .placements
            .iter()
            .map(|placement| (placement.key.as_str(), placement.activated))
            .collect();
        assert_eq!(activated, [("LEVER", true), ("PISTOL", false)]);
        assert_eq!(cell.scripts.len(), 2);
    }

    #[test]
    fn a_cell_types_the_base_of_each_placement_by_its_record_and_a_base_without_a_record_is_a_form()
    {
        let db = crate::assets::db::test_support::database_with(&format!(
            "{CELL}
            INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
                position_x, position_y, position_z, rotation_x, rotation_y, rotation_z, scale)
             VALUES ('GHOST', 'C', 'NO_RECORD', 'PlacedObjectBinaryOverlay', 0, 0, 0, 0, 0, 0, 1);
            INSERT INTO script_attachments VALUES ('GHOST', 'ref', NULL, 0, 'Ghost', 0, '[]');"
        ));

        let cell = cell_of(&db).unwrap();

        let mut bases: Vec<(&str, &str, &str)> = cell
            .placements
            .iter()
            .filter_map(|placement| {
                let base = placement.base.as_ref()?;
                Some((placement.key.as_str(), base.key.as_str(), base.native_type))
            })
            .collect();
        bases.sort_unstable();
        assert_eq!(
            bases,
            [
                ("GHOST", "NO_RECORD", "Form"),
                ("LEVER", "LEVER_BASE", "Activator"),
                ("PISTOL", "PISTOL_BASE", "Weapon"),
            ]
        );
    }

    #[test]
    fn the_persistent_references_with_scripts_are_read_with_their_links_and_no_volumes() {
        let db = crate::assets::db::test_support::database_with(&format!(
            "{CELL}
            {}
            UPDATE placed_objects SET is_persistent = 1 WHERE form_key = 'LEVER';
            INSERT INTO placed_linked_refs VALUES ('LEVER', 0, NULL, 'PISTOL');
            INSERT INTO placed_primitives VALUES ('LEVER', 1, 100, 100, 100, 0, 0, 0, 0);",
            crate::assets::db::test_support::PLACED_PRIMITIVES_TABLE
        ));
        let root = tempfile::tempdir().unwrap();
        let data = ScriptData::new(&db, root.path());

        data.load_persistent(&db);

        let persistent = data.persistent.get().expect("the read is done");
        let keys: Vec<&str> = persistent.scripts.keys().map(String::as_str).collect();
        assert_eq!(keys, ["LEVER"]);
        assert_eq!(persistent.linked["LEVER"][0].target, "PISTOL");
        assert!(persistent.placements[0].activated);
        assert!(persistent.triggers.is_empty());
    }

    #[test]
    fn only_a_reference_that_carries_scripts_gets_a_trigger_volume() {
        let db = crate::assets::db::test_support::database_with(&format!(
            "{CELL}
            {}
            INSERT INTO placed_primitives VALUES
              ('LEVER', 1, 100, 100, 100, 0, 0, 0, 0), ('BOX', 1, 100, 100, 100, 0, 0, 0, 0);
            INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
                position_x, position_y, position_z, rotation_x, rotation_y, rotation_z, scale)
             VALUES ('BOX', 'C', 'LEVER_BASE', 'PlacedObjectBinaryOverlay', 0, 0, 0, 0, 0, 0, 1);
            INSERT INTO collision_layers (form_key, editor_id, layer_index, flags, collides_with)
             VALUES ('A', 'L_CHARCONTROLLER', 30, 0, '[\"B\"]'),
                    ('B', 'L_CHARBUMPER', 56, 0, '[\"A\"]'),
                    ('T', 'L_TRIGGER', 12, 3, '[\"A\"]');",
            crate::assets::db::test_support::PLACED_PRIMITIVES_TABLE
        ));

        let cell = cell_of(&db).unwrap();

        let keys: Vec<&str> = cell
            .triggers
            .iter()
            .map(|volume| volume.key.as_str())
            .collect();
        assert_eq!(keys, ["LEVER"]);
    }

    #[test]
    fn without_the_script_tables_a_cell_has_no_script_data() {
        let db = crate::assets::db::test_support::database_with(
            "INSERT INTO placed_objects (form_key, cell_form_key, base_object, object_type,
                position_x, position_y, position_z, rotation_x, rotation_y, rotation_z, scale)
             VALUES ('R', 'C', 'B', 'PlacedObjectBinaryOverlay', 0, 0, 0, 0, 0, 0, 1);
             DROP TABLE script_attachments; DROP TABLE script_fragments;
             DROP TABLE placed_linked_refs; DROP TABLE form_keywords;",
        );

        assert!(cell_of(&db).is_none());
    }

    #[test]
    fn the_overlay_overrides_the_data_and_keeps_every_change() {
        let overlay = EnableOverlay::default();
        let before = overlay.snapshot();
        overlay.set_all(&[("A".into(), false), ("B".into(), true)]);
        overlay.set_all(&[("A".into(), true)]);

        let after = overlay.snapshot();
        assert!(before.is_empty(), "an earlier snapshot keeps its copy");
        assert_eq!(after.get("A"), Some(&true));
        assert_eq!(after.get("B"), Some(&true));
    }
}
