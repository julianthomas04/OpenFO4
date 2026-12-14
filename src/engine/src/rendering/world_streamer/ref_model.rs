//! What a placed reference draws and collides as, shared by cell assembly and anything that has
//! to walk a cell's references the same way.

use std::collections::HashMap;
use std::sync::Arc;

use super::cell_scripts::is_enabled;
use super::placeholders::{CellRoll, Effective};
use super::weapons::WeaponBase;
use super::{BaseObjectInfo, WorkerShared};
use crate::assets::db::placed_objects::PlacedObject;
use crate::assets::types::glb_key::glb_key;

/// Whether a placed reference spawns at all: by the enable state scripts gave it this session
/// (`overlay`), else by its installer-resolved initial enable state (`InitiallyDisabled` flag +
/// XESP chains). The latter replaces the old per-field checks, which were wrong in both
/// directions: a non-opposite child of an enabled parent is visible, an opposite child of an
/// enabled parent (the XESP->PlayerRef trick) is permanently hidden.
pub(super) fn spawns(obj: &PlacedObject, overlay: &HashMap<String, bool>) -> bool {
    is_enabled(overlay, obj)
}

/// Whether a spawned reference draws and collides on its own in a cell of this detail. At full
/// detail a reference baked into a precombined mesh does not; lights are never baked into one, so
/// a light is placed before this check.
pub(super) fn stands_alone(obj: &PlacedObject, is_lod: bool) -> bool {
    is_lod || !obj.is_in_precombined
}

/// How a walk resolves the references with a leveled link.
pub(super) enum Rolls {
    /// A full-detail cell load: each linked reference rolls, or keeps, one item.
    Load(CellRoll),
    /// A reduced-detail cell or a dropped object, which roll nothing.
    Unrolled,
    /// The offline physics cache bake: every item each list can roll.
    Every,
}

/// The one walk over a cell's references that both cell assembly and the physics cache bake
/// make: in placement order, each reference that spawns and stands alone, with every model it
/// stands for (exactly one unless `Rolls::Every`). `on_spawned` sees each spawned reference
/// before the precombined skip, in order with the yielded models. `overlay` is the enable state
/// scripts set, as the load read it.
pub(super) fn walk_refs<'a, 's>(
    placements: impl Iterator<Item = &'a PlacedObject>,
    is_lod: bool,
    rolls: Rolls,
    shared: &'s WorkerShared,
    overlay: Arc<HashMap<String, bool>>,
    mut on_spawned: impl FnMut(&'a PlacedObject),
) -> impl Iterator<Item = (&'a PlacedObject, RefModel<'s>)> {
    let is_item = move |key: &str| shared.base_object_lookup.contains_key(key);
    placements
        .filter(move |obj| spawns(obj, &overlay))
        .filter(|obj| obj.base_object.is_some())
        .inspect(move |obj| on_spawned(obj))
        .filter(move |obj| stands_alone(obj, is_lod))
        .flat_map(move |obj| {
            let effectives = match &rolls {
                Rolls::Load(roll) => vec![shared.placeholders.effective(obj, roll, &is_item)],
                Rolls::Unrolled => vec![shared.placeholders.at_reduced_detail(obj)],
                Rolls::Every => shared.placeholders.every_roll(obj),
            };
            effectives.into_iter().filter_map(move |effective| {
                resolve_ref_model(obj, &effective, is_lod, shared).map(|model| (obj, model))
            })
        })
}

/// The model a placed reference stands for.
pub(super) enum RefModel<'a> {
    /// A weapon base, drawn and collided as the assembly of its default mods. Full-detail
    /// cells only.
    Weapon {
        weapon: &'a WeaponBase,
        info: &'a BaseObjectInfo,
        base_key: &'a str,
        item_count: Option<i64>,
    },
    Mesh(MeshRef<'a>),
}

/// A reference drawn as the single model at `mesh_path`.
pub(super) struct MeshRef<'a> {
    pub(super) mesh_path: String,
    pub(super) info: &'a BaseObjectInfo,
    pub(super) base_key: &'a str,
    pub(super) item_count: Option<i64>,
    /// A toggleable marker: hidden at runtime, never collides.
    pub(super) is_marker: bool,
    /// A placed effect model, hidden unless the debug "Show FX" toggle shows it.
    pub(super) is_fx: bool,
}

/// Resolves a placed reference to its model in a full-detail cell or, with `is_lod`, in a
/// distant-LOD cell; `None` when it has none there. `effective` is what the reference stands
/// for after its leveled roll.
pub(super) fn resolve_ref_model<'s>(
    obj: &PlacedObject,
    effective: &Effective,
    is_lod: bool,
    shared: &'s WorkerShared,
) -> Option<RefModel<'s>> {
    let (base_key, item_count) = effective.item_entry(obj, obj.base_object.as_deref()?)?;

    // A light base without a model has no entry here: its ref is only
    // a light.
    let (base_key, info) = shared.base_object_lookup.get_key_value(base_key)?;

    if let Some(weapon) = info.weapon.as_deref() {
        return (!is_lod).then_some(RefModel::Weapon {
            weapon,
            info,
            base_key,
            item_count,
        });
    }

    // Record flag 0x800000 "Is Marker" (set on ACTI/DOOR/FURN/STAT)
    // is the runtime hide signal — except Bethesda also sets it on
    // LOD-only statics (meshes under LOD\) to suppress their
    // full-detail render: those belong to the distant-LOD pass
    // only and are not toggleable markers. XPRM primitives and
    // filename heuristics are deliberately NOT used: vanilla
    // renders refs with primitives normally (occlusion volumes on
    // real geometry), and marker NIFs hide via their geometry
    // (EditorMarker shapes / untextured effect shaders), which is
    // handled at submesh level in build_mesh_group.
    let lp = info.model_path.to_ascii_lowercase();
    let is_lod_shell = info.is_marker && (lp.starts_with("lod\\") || lp.starts_with("lod/"));
    let is_marker = info.is_marker && !is_lod_shell;
    // Marker semantics win when both apply.
    let is_fx = info.is_fx && !is_marker;
    if is_lod {
        if is_marker {
            // True markers have no LOD representation.
            return None;
        }
    } else if is_lod_shell {
        return None;
    }

    let mesh_path = if is_lod {
        if let Some(lod_path) = &info.lod_model_path {
            glb_key(lod_path)
        } else if info.has_distant_lod {
            glb_key(&info.model_path)
        } else {
            return None;
        }
    } else {
        glb_key(&info.model_path)
    };

    Some(RefModel::Mesh(MeshRef {
        mesh_path,
        info,
        base_key,
        item_count,
        is_marker,
        is_fx,
    }))
}
