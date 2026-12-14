//! The script data of a full-detail cell, read on the cell worker with the rest of the cell, and
//! the enable state scripts gave references this session, which every later cell load honours.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, OnceLock, RwLock};

use crate::assets::db::DbClient;
use crate::assets::db::placed_objects::PlacedObject;
use crate::assets::db::scripts::{AttachedScript, EnableChildren, LinkedRef, ScriptOwner};
use crate::assets::script_files::{InstalledScripts, ScriptPrefetch};
use crate::papyrus::LOG_TARGET;
use crate::sim::{EntityId, refr_entity_id};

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
    /// Every enable-parent relation of the world; one shared copy.
    pub enable_children: Arc<EnableChildren>,
}

impl CellScripts {
    /// The references whose rows must be hideable: those with scripts, those with an enable
    /// parent and the targets of linked references, which is what scripts enable and disable.
    pub(crate) fn hideable_entities(&self) -> HashSet<EntityId> {
        let scripted = self.scripts.keys().map(String::as_str);
        let linked = self
            .linked
            .values()
            .flatten()
            .map(|link| link.target.as_str());
        let children = self
            .placements
            .iter()
            .map(|placement| placement.key.as_str())
            .filter(|key| self.enable_children.has_parent(key));
        scripted
            .chain(linked)
            .chain(children)
            .map(refr_entity_id)
            .collect()
    }
}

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
/// enable-parent index, read once by the first cell that needs it, and the compiled scripts read
/// ahead for the machine.
pub(crate) struct ScriptData {
    pub available: bool,
    pub overlay: EnableOverlay,
    enable_children: OnceLock<Arc<EnableChildren>>,
    pub prefetch: Arc<ScriptPrefetch<InstalledScripts>>,
}

impl ScriptData {
    pub(crate) fn new(db: &DbClient, asset_root: &Path) -> Self {
        Self {
            available: db.scripts_available(),
            overlay: EnableOverlay::default(),
            enable_children: OnceLock::new(),
            prefetch: Arc::new(ScriptPrefetch::new(InstalledScripts::new(asset_root))),
        }
    }

    fn enable_children(&self, db: &DbClient) -> Arc<EnableChildren> {
        Arc::clone(self.enable_children.get_or_init(|| {
            Arc::new(db.get_enable_children().unwrap_or_else(|error| {
                tracing::error!(
                    target: LOG_TARGET,
                    "the enable parents cannot be read ({error:#}); Enable and Disable reach no children"
                );
                EnableChildren::default()
            }))
        }))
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
            tracing::error!(target: LOG_TARGET, "the scripts of a cell cannot be read ({error:#}); its references run none");
            HashMap::new()
        });
        self.prefetch.read_ahead(
            scripts
                .values()
                .flatten()
                .map(|script| script.name.as_str()),
        );
        let linked = db.get_linked_refs(&keys).unwrap_or_else(|error| {
            tracing::error!(target: LOG_TARGET, "the linked references of a cell cannot be read ({error:#}); GetLinkedRef finds none");
            HashMap::new()
        });
        let bases: Vec<&str> = owners.iter().map(|owner| owner.base).collect();
        let record_types = db.get_record_types(&bases).unwrap_or_else(|error| {
            tracing::error!(target: LOG_TARGET, "the base record types of a cell cannot be read ({error:#}); its scripted references are activated only where the engine has a default action");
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
                Some(ScriptPlacement {
                    key: obj.form_key.clone()?,
                    native_type: native_type_of(obj.object_type.as_deref()),
                    initially_enabled: !obj.initially_hidden,
                    activated: is_activated_kind(record_type, obj.object_type.as_deref()),
                })
            })
            .collect();
        Some(Arc::new(CellScripts {
            placements,
            scripts,
            linked,
            enable_children: self.enable_children(db),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn activators_furniture_doors_containers_actors_terminals_and_flora_are_activated() {
        for kind in [
            "ACTI", "TACT", "FURN", "DOOR", "CONT", "NPC_", "TERM", "FLOR",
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
