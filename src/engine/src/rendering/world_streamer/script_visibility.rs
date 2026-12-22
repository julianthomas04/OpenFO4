//! Scripts hiding and showing placed references of drawn cells (`Disable`/`Enable`): the rows
//! collapse to a point and come back as they were, the reference's bodies and colliders leave the
//! physics world and are built again, an item stops being one and becomes one again, and the
//! lights it placed switch off and on (see [`super::reference_lights`]). Every reference of a
//! full-detail cell has its rows indexed (`CellResources::ref_rows`), so any of them can be
//! hidden; one hidden reference belongs to its cell and is forgotten with it.

use std::sync::Arc;

use glam::{Mat4, Quat, Vec3};

use super::{
    Aabb, CellResources, DynRow, PlacedItem, Ring, StreamTargets, WorldStreamer, instance_aabb,
    world_aabb,
};
use crate::rendering::gpu_driven::GpuInstance;
use crate::sim::collision::{
    CellColliderBatch, ObjectColliderGroup, PrimitiveCollider, TerrainCollision,
};
use crate::sim::{EntityId, SimCommand, refr_entity_id};

/// Where one instance row of a reference sits: its object group and its index in that group.
pub(super) type RowSlot = (usize, usize);

/// What showing a hidden reference puts back.
pub(super) struct HiddenRef {
    /// Every row of the reference as it was drawn.
    rows: Vec<(RowSlot, GpuInstance)>,
    /// Its rows under a moving body or an animation, which poses move again once it is shown.
    moving_rows: Option<Vec<DynRow>>,
    item: Option<PlacedItem>,
    /// It was in the cell's removed set before the hide (a taken item): showing it leaves it
    /// there, so no registration builds its body again.
    removed_before: bool,
}

/// Rows whose mirror changed and whose slab copy is still to be written.
pub(super) struct SlotWrite {
    grid: (i32, i32),
    residency: u64,
    slots: Vec<RowSlot>,
    /// What the rows covered before and after, for the shadow caches.
    touched: Option<Aabb>,
}

/// What one hide or show changed in a cell, with the cell it was changed in.
struct Switched {
    rows: RowChange,
    /// The indices of the lights whose flag changed.
    lights: Vec<u32>,
    residency: u64,
    /// The cell is drawn, so its light slab copy has to follow; a staged cell uploads at
    /// promotion.
    drawn: bool,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub(crate) enum VisibilityError {
    #[error("{0} is in no drawn cell; it is drawn as scripts left it when its cell loads again")]
    NotDrawn(String),
}

impl WorldStreamer {
    /// Hides the placed reference `key` of a drawn or staged full-detail cell, as a script's
    /// `Disable` asks (see [`hide_in_cell`]); the slab copy of its rows follows in
    /// `apply_pending_hides` and that of its lights in `apply_light_writes`. Returns the command
    /// that takes its bodies and colliders out of the physics world when the cell's colliders are
    /// registered; a later registration builds none.
    pub(crate) fn hide_placed_ref(
        &mut self,
        key: &str,
    ) -> Result<Option<SimCommand>, VisibilityError> {
        let entity = refr_entity_id(key);
        let grid = self.drawn_cell_of(key, entity)?;
        let registered = self.collision_registered.contains(&grid);
        let Some(switched) = self.switch_in_cell(grid, entity, false) else {
            return Ok(None);
        };
        self.queue_switched(grid, switched);
        Ok(registered.then(|| SimCommand::RemoveRefColliders {
            grid,
            ref_key: key.to_owned(),
        }))
    }

    /// Draws the reference `key` again that `hide_placed_ref` hid, as a script's `Enable` asks
    /// (see [`show_in_cell`]). Returns the command that builds its bodies and colliders again when
    /// the cell's colliders are registered.
    pub(crate) fn show_placed_ref(
        &mut self,
        key: &str,
    ) -> Result<Option<SimCommand>, VisibilityError> {
        let entity = refr_entity_id(key);
        let grid = self.drawn_cell_of(key, entity)?;
        let registered = self.collision_registered.contains(&grid);
        let Some(res) = self.full_cell(grid) else {
            tracing::error!(key, ?grid, "the cell of a reference to show is gone");
            return Ok(None);
        };
        let colliders = res
            .collider_payload
            .as_ref()
            .filter(|_| registered)
            .and_then(|(batch, baked)| Some((colliders_of(batch, key)?, baked.clone())));
        let Some(switched) = self.switch_in_cell(grid, entity, true) else {
            return Ok(None);
        };
        self.queue_switched(grid, switched);
        Ok(colliders.map(|(batch, baked)| SimCommand::AddWorldObjects {
            grid,
            batch: Arc::new(batch),
            baked,
        }))
    }

    /// Where the placed reference `key` stands in engine units, from its first row or, for an item,
    /// its position; none for a reference outside the drawn full-detail cells (its placement in the
    /// database, `PlacedPositions`, covers those).
    pub(crate) fn placed_ref_position(&self, key: &str) -> Option<Vec3> {
        let entity = refr_entity_id(key);
        let res = self.full_cell(self.drawn_cell_of(key, entity).ok()?)?;
        let row = res
            .ref_rows
            .get(&entity)
            .and_then(|slots| slots.first())
            .and_then(|&slot| instance_at(res, slot))
            .map(|instance| Vec3::from_slice(&instance.transform[3][..3]));
        row.or_else(|| res.items.get(&entity).map(|item| item.position))
    }

    /// The full-detail cell holding the reference, drawn or staged.
    fn drawn_cell_of(&self, key: &str, entity: EntityId) -> Result<(i32, i32), VisibilityError> {
        self.entity_cell
            .get(&entity)
            .copied()
            .filter(|&grid| self.full_cell(grid).is_some())
            .ok_or_else(|| VisibilityError::NotDrawn(key.to_owned()))
    }

    /// Hides or shows `entity` in the cell's mirror, its rows and its lights; `None` when
    /// nothing changed (hidden or shown already, or a taken item that stays out).
    fn switch_in_cell(&mut self, grid: (i32, i32), entity: EntityId, on: bool) -> Option<Switched> {
        if let Some(res) = self.loaded.get_mut(&grid) {
            let rows = switch_rows(res, entity, on)?;
            let lights = res.ref_lights.switch(&mut res.lights, entity, on);
            return Some(Switched {
                rows,
                lights,
                residency: res.residency,
                drawn: true,
            });
        }
        let staged = self.staging.get_mut(Ring::Full, grid)?;
        let rows = switch_rows(&mut staged.res, entity, on)?;
        let lights = staged
            .res
            .ref_lights
            .switch(&mut staged.spawn.lights, entity, on);
        Some(Switched {
            rows,
            lights,
            residency: staged.res.residency,
            drawn: false,
        })
    }

    fn queue_switched(&mut self, grid: (i32, i32), switched: Switched) {
        let Switched {
            rows,
            lights,
            residency,
            drawn,
        } = switched;
        self.slot_writes.push(rows.into_write(grid, residency));
        self.queue_light_writes(grid, residency, drawn, lights);
    }

    /// Writes the rows hidden or shown since the last call into the slabs of their cells. A cell
    /// that left or was loaded again since has nothing to write.
    pub(super) fn apply_slot_writes(&mut self, targets: &mut StreamTargets) {
        for write in std::mem::take(&mut self.slot_writes) {
            let res = match self.loaded.get(&write.grid) {
                Some(res) => res,
                None => match self.staging.get(Ring::Full, write.grid) {
                    Some(staged) => &staged.res,
                    None => continue,
                },
            };
            if res.residency != write.residency {
                continue;
            }
            if let Some(bounds) = write.touched {
                self.shadow_invalidations.region(bounds);
            }
            let Some((slab_offset, count)) = res.instance_range else {
                continue;
            };
            self.pose_writes.clear();
            self.pose_writes
                .extend(slab_rows(res, &write.slots).filter(|(local, _)| *local < count));
            self.flush_pose_writes(slab_offset, targets);
        }
    }
}

/// The slab-local index and the mirror instance of each row.
fn slab_rows<'a>(
    res: &'a CellResources,
    slots: &'a [RowSlot],
) -> impl Iterator<Item = (u32, GpuInstance)> + 'a {
    slots.iter().filter_map(|&(group, index)| {
        let base = *res.group_base.get(group)?;
        Some((base + index as u32, *instance_at(res, (group, index))?))
    })
}

/// The rows one hide or show changed in a cell's mirror.
pub(super) struct RowChange {
    slots: Vec<RowSlot>,
    touched: Option<Aabb>,
}

impl RowChange {
    fn into_write(self, grid: (i32, i32), residency: u64) -> SlotWrite {
        SlotWrite {
            grid,
            residency,
            slots: self.slots,
            touched: self.touched,
        }
    }
}

fn switch_rows(res: &mut CellResources, entity: EntityId, on: bool) -> Option<RowChange> {
    if on {
        show_in_cell(res, entity)
    } else {
        hide_in_cell(res, entity)
    }
}

/// Hides `entity` in the cell's mirror: its rows collapse to its origin, its moving rows leave
/// the pose writers, its item leaves the items and it joins the cell's removed set, so no later
/// registration builds its body. `None` when it is hidden already.
pub(super) fn hide_in_cell(res: &mut CellResources, entity: EntityId) -> Option<RowChange> {
    if res.hidden.contains_key(&entity) {
        return None;
    }
    let slots = res.ref_rows.get(&entity).cloned().unwrap_or_default();
    let rows: Vec<(RowSlot, GpuInstance)> = slots
        .iter()
        .filter_map(|&slot| Some((slot, *instance_at(res, slot)?)))
        .collect();
    let item = res.items.remove(&entity);
    let origin = rows
        .first()
        .map(|(_, instance)| Vec3::from_slice(&instance.transform[3][..3]))
        .or(item.as_ref().map(|item| item.position));
    let mut touched = None;
    if let Some(at) = origin {
        let collapsed = Mat4::from_scale_rotation_translation(Vec3::ZERO, Quat::IDENTITY, at);
        for &(slot, _) in &rows {
            touched = union(touched, set_row(res, slot, &collapsed));
        }
    }
    let moving_rows = res.dynamic_instances.remove(&entity);
    let removed_before = !Arc::make_mut(&mut res.edits.removed).insert(entity);
    res.hidden.insert(
        entity,
        HiddenRef {
            rows,
            moving_rows,
            item,
            removed_before,
        },
    );
    Some(RowChange { slots, touched })
}

/// Puts back what [`hide_in_cell`] took from `entity`; its moving rows take the next pose
/// written. `None` when it is not hidden, or when it was taken out of the world before the hide
/// (a picked-up item), which stays out: its rows, its body and its removed entry.
pub(super) fn show_in_cell(res: &mut CellResources, entity: EntityId) -> Option<RowChange> {
    let hidden = res.hidden.remove(&entity)?;
    if hidden.removed_before {
        return None;
    }
    let mut touched = None;
    let mut slots = Vec::with_capacity(hidden.rows.len());
    for (slot, instance) in hidden.rows {
        touched = union(touched, restore_row(res, slot, instance));
        slots.push(slot);
    }
    if let Some(mut moving) = hidden.moving_rows {
        for row in &mut moving {
            row.last_transform = Mat4::NAN;
        }
        res.dynamic_instances.insert(entity, moving);
    }
    if let Some(item) = hidden.item {
        res.items.insert(entity, item);
    }
    Arc::make_mut(&mut res.edits.removed).remove(&entity);
    Some(RowChange { slots, touched })
}

fn instance_at(res: &CellResources, (group, index): RowSlot) -> Option<&GpuInstance> {
    res.object_groups.get(group)?.instances.get(index)
}

/// Moves one row of the mirror to `transform` (scale 0 collapses it); the bounds it covered
/// before and after.
fn set_row(res: &mut CellResources, (group, index): RowSlot, transform: &Mat4) -> Option<Aabb> {
    let instance = res.object_groups.get_mut(group)?.instances.get_mut(index)?;
    let before = instance_aabb(instance);
    let (min, max) = world_aabb(None, transform);
    instance.transform = transform.to_cols_array_2d();
    instance.aabb_min = min;
    instance.aabb_max = max;
    union(Some(before), Some(instance_aabb(instance)))
}

fn restore_row(
    res: &mut CellResources,
    (group, index): RowSlot,
    saved: GpuInstance,
) -> Option<Aabb> {
    let instance = res.object_groups.get_mut(group)?.instances.get_mut(index)?;
    let before = instance_aabb(instance);
    *instance = saved;
    union(Some(before), Some(instance_aabb(instance)))
}

fn union(a: Option<Aabb>, b: Option<Aabb>) -> Option<Aabb> {
    match (a, b) {
        (Some(a), Some(b)) => Some(Aabb {
            min: a.min.min(b.min),
            max: a.max.max(b.max),
        }),
        (a, b) => a.or(b),
    }
}

/// The colliders of the reference `key` alone, as the cell was assembled with them; `None` when
/// it has none.
pub(super) fn colliders_of(batch: &CellColliderBatch, key: &str) -> Option<CellColliderBatch> {
    let objects: Vec<ObjectColliderGroup> = batch
        .objects
        .iter()
        .filter_map(|group| {
            let placements: Vec<_> = group
                .placements
                .iter()
                .filter(|placement| placement.ref_key.as_deref() == Some(key))
                .cloned()
                .collect();
            (!placements.is_empty()).then(|| ObjectColliderGroup {
                path: group.path.clone(),
                placements,
                dynamic: group.dynamic,
                mass: group.mass,
                ragdoll_sidecar: group.ragdoll_sidecar.clone(),
                water: group.water.clone(),
                pinned: group.pinned,
            })
        })
        .collect();
    let primitives: Vec<PrimitiveCollider> = batch
        .primitives
        .iter()
        .filter(|primitive| primitive.ref_key == key)
        .cloned()
        .collect();
    (!objects.is_empty() || !primitives.is_empty()).then_some(CellColliderBatch {
        terrain: TerrainCollision::Absent,
        objects,
        primitives,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use bytemuck::Zeroable;

    use super::*;
    use crate::rendering::world_streamer::CellObjectGroup;
    use crate::sim::collision::Placement;

    /// `X.Disable()` through an object property is the common shape (1,429 `Disable` calls in the
    /// game's scripts, 827 object properties naming placed references): no list of references
    /// scripts may reach decides what can be hidden, every reference of the cell has its rows.
    const ANY: &str = "00ABCD:Test.esm";
    const NEIGHBOUR: &str = "00ABCE:Test.esm";
    const MARKER_ONLY: &str = "00ABCF:Test.esm";

    fn at(position: Vec3) -> GpuInstance {
        GpuInstance {
            transform: Mat4::from_translation(position).to_cols_array_2d(),
            aabb_min: (position - Vec3::ONE).to_array(),
            aabb_max: (position + Vec3::ONE).to_array(),
            ..GpuInstance::zeroed()
        }
    }

    /// Two references sharing one mesh group; the first draws two rows (two submeshes).
    fn cell() -> CellResources {
        let any = Vec3::new(1.0, 2.0, 3.0);
        let neighbour = Vec3::new(9.0, 0.0, 0.0);
        CellResources {
            object_groups: vec![
                CellObjectGroup {
                    mega_key: "a".into(),
                    instances: vec![at(any), at(neighbour)],
                },
                CellObjectGroup {
                    mega_key: "b".into(),
                    instances: vec![at(any)],
                },
            ],
            ref_rows: HashMap::from([
                (refr_entity_id(ANY), vec![(0, 0), (1, 0)]),
                (refr_entity_id(NEIGHBOUR), vec![(0, 1)]),
            ]),
            items: HashMap::from([(
                refr_entity_id(ANY),
                PlacedItem {
                    entity: refr_entity_id(ANY),
                    base: "BASE".into(),
                    count: 1,
                    owner: None,
                    position: any,
                },
            )]),
            ..CellResources::default()
        }
    }

    fn scale_of(res: &CellResources, (group, index): RowSlot) -> f32 {
        Mat4::from_cols_array_2d(&res.object_groups[group].instances[index].transform)
            .x_axis
            .length()
    }

    #[test]
    fn any_reference_of_a_drawn_cell_hides_with_its_rows_its_item_and_its_body() {
        let mut res = cell();

        let change = hide_in_cell(&mut res, refr_entity_id(ANY)).unwrap();

        assert_eq!(change.slots, [(0, 0), (1, 0)]);
        assert_eq!(scale_of(&res, (0, 0)), 0.0);
        assert_eq!(scale_of(&res, (1, 0)), 0.0);
        assert_eq!(scale_of(&res, (0, 1)), 1.0, "the neighbour stays drawn");
        assert!(!res.items.contains_key(&refr_entity_id(ANY)));
        assert!(res.edits.removed.contains(&refr_entity_id(ANY)));
        assert!(hide_in_cell(&mut res, refr_entity_id(ANY)).is_none());
    }

    #[test]
    fn a_hidden_reference_shows_again_as_it_was() {
        let original = cell();
        let mut res = cell();
        hide_in_cell(&mut res, refr_entity_id(ANY));

        let change = show_in_cell(&mut res, refr_entity_id(ANY)).unwrap();

        assert_eq!(change.slots, [(0, 0), (1, 0)]);
        for slot in [(0, 0), (1, 0)] {
            assert_eq!(
                res.object_groups[slot.0].instances[slot.1].transform,
                original.object_groups[slot.0].instances[slot.1].transform
            );
        }
        assert!(res.items.contains_key(&refr_entity_id(ANY)));
        assert!(!res.edits.removed.contains(&refr_entity_id(ANY)));
        assert!(show_in_cell(&mut res, refr_entity_id(ANY)).is_none());
    }

    #[test]
    fn a_hidden_moving_reference_leaves_the_pose_writers_until_it_shows_again() {
        let mut res = cell();
        res.dynamic_instances.insert(
            refr_entity_id(ANY),
            vec![DynRow {
                group_idx: 0,
                instance_idx: 0,
                local_aabb: None,
                scale: 1.0,
                local: Mat4::IDENTITY,
                joint: Some(0),
                last_transform: Mat4::IDENTITY,
            }],
        );

        hide_in_cell(&mut res, refr_entity_id(ANY));
        let while_hidden = res.dynamic_instances.contains_key(&refr_entity_id(ANY));
        show_in_cell(&mut res, refr_entity_id(ANY));

        assert!(!while_hidden);
        let rows = &res.dynamic_instances[&refr_entity_id(ANY)];
        assert!(rows[0].last_transform.is_nan(), "the next pose is written");
    }

    fn placement(key: &str) -> Placement {
        Placement {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: 1.0,
            ref_key: Some(key.to_owned()),
            ragdoll_pose: None,
            part_local: None,
        }
    }

    #[test]
    fn the_colliders_of_one_reference_are_its_placements_alone_without_terrain() {
        let group = |path: &str, keys: &[&str]| ObjectColliderGroup {
            path: path.to_owned(),
            placements: keys.iter().map(|key| placement(key)).collect(),
            dynamic: false,
            mass: None,
            ragdoll_sidecar: None,
            water: None,
            pinned: false,
        };
        let batch = CellColliderBatch {
            terrain: TerrainCollision::Failed,
            objects: vec![group("a", &[ANY, NEIGHBOUR]), group("b", &[NEIGHBOUR])],
            primitives: Vec::new(),
        };

        let own = colliders_of(&batch, ANY).unwrap();

        assert!(matches!(own.terrain, TerrainCollision::Absent));
        assert_eq!(own.objects.len(), 1);
        assert_eq!(own.objects[0].path, "a");
        assert_eq!(own.objects[0].placements.len(), 1);
        assert!(colliders_of(&batch, "000001:Test.esm").is_none());
    }

    fn marker_box(key: &str) -> PrimitiveCollider {
        PrimitiveCollider {
            ref_key: key.to_owned(),
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            half_extents: Vec3::ONE,
        }
    }

    #[test]
    fn the_colliders_of_a_reference_with_only_a_primitive_are_that_box() {
        let batch = CellColliderBatch {
            primitives: vec![marker_box(ANY), marker_box(NEIGHBOUR)],
            ..CellColliderBatch::default()
        };

        let own = colliders_of(&batch, ANY).unwrap();

        assert!(own.objects.is_empty());
        assert_eq!(own.primitives, [marker_box(ANY)]);
    }

    #[test]
    fn a_reference_with_only_a_primitive_collider_is_held_by_its_cell_and_hides_like_any_other() {
        let mut res = cell();
        res.collider_payload = Some((
            Arc::new(CellColliderBatch {
                primitives: vec![marker_box(MARKER_ONLY)],
                ..CellColliderBatch::default()
            }),
            None,
        ));

        let held: Vec<EntityId> = res.reference_entities().collect();
        let hidden = hide_in_cell(&mut res, refr_entity_id(MARKER_ONLY));
        let shown = show_in_cell(&mut res, refr_entity_id(MARKER_ONLY));

        assert!(held.contains(&refr_entity_id(MARKER_ONLY)));
        assert!(held.contains(&refr_entity_id(ANY)));
        assert!(hidden.is_some() && shown.is_some());
    }

    #[test]
    fn a_reference_with_only_a_primitive_is_indexed_to_its_cell_and_forgotten_with_it() {
        let mut res = cell();
        res.collider_payload = Some((
            Arc::new(CellColliderBatch {
                primitives: vec![marker_box(MARKER_ONLY)],
                ..CellColliderBatch::default()
            }),
            None,
        ));
        let mut entity_cell = HashMap::new();

        res.index_references((3, -4), &mut entity_cell);
        let indexed = entity_cell.clone();
        res.forget_references(&mut entity_cell);

        assert_eq!(
            indexed,
            HashMap::from([
                (refr_entity_id(MARKER_ONLY), (3, -4)),
                (refr_entity_id(ANY), (3, -4)),
                (refr_entity_id(NEIGHBOUR), (3, -4)),
            ])
        );
        assert_eq!(entity_cell, HashMap::new());
    }

    /// A taken item is in the cell's removed set, so no registration builds its body again. A
    /// script hiding and showing it before its rows were hidden must leave it there.
    #[test]
    fn a_taken_item_hidden_and_shown_stays_in_the_removed_set() {
        let mut res = cell();
        super::super::world_edits::take_item(&mut res.items, &mut res.edits, refr_entity_id(ANY))
            .unwrap();

        hide_in_cell(&mut res, refr_entity_id(ANY));
        show_in_cell(&mut res, refr_entity_id(ANY));

        assert!(res.edits.removed.contains(&refr_entity_id(ANY)));
        assert!(!res.items.contains_key(&refr_entity_id(ANY)));
    }

    #[test]
    fn hide_show_hide_collapses_again_and_shows_as_authored() {
        let original = cell();
        let mut res = cell();

        hide_in_cell(&mut res, refr_entity_id(ANY)).unwrap();
        show_in_cell(&mut res, refr_entity_id(ANY)).unwrap();
        let hidden_again = hide_in_cell(&mut res, refr_entity_id(ANY)).unwrap();
        show_in_cell(&mut res, refr_entity_id(ANY)).unwrap();

        assert_eq!(hidden_again.slots, [(0, 0), (1, 0)]);
        for slot in [(0, 0), (1, 0), (0, 1)] {
            assert_eq!(
                res.object_groups[slot.0].instances[slot.1].transform,
                original.object_groups[slot.0].instances[slot.1].transform
            );
        }
        assert!(res.hidden.is_empty());
    }

    #[test]
    fn a_reference_without_rows_still_hides_its_item_and_body() {
        let mut res = cell();
        res.ref_rows.remove(&refr_entity_id(ANY));

        let change = hide_in_cell(&mut res, refr_entity_id(ANY)).unwrap();

        assert_eq!(change.slots, Vec::<RowSlot>::new());
        assert!(!res.items.contains_key(&refr_entity_id(ANY)));
        assert!(res.edits.removed.contains(&refr_entity_id(ANY)));
    }
}
