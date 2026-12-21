//! The placed lights of a cell by the reference that placed them, so a script's `Disable` and
//! `Enable` can switch a reference's lights without touching their place in the cell's light
//! vector: `LightKey`, shadow sources and model-light animation address lights by that index.
//! A switch sets or clears the stored light's `OFF_BY_DEFAULT` flag, which the cluster cull, the
//! lamp shadow selection and the effect light pick already reject.

use std::collections::{HashMap, HashSet};

use super::{CellResources, StreamTargets, WorldStreamer};
use crate::rendering::gpu_slab::GpuSlab;
use crate::rendering::placed_light::{GpuPlacedLight, LIGHT_FLAG_OFF_BY_DEFAULT};
use crate::sim::EntityId;

/// The indices into a cell's light vector of the lights each reference placed.
#[derive(Default)]
pub(super) struct RefLights {
    pub(super) by_ref: HashMap<EntityId, Vec<u32>>,
    /// The lights this index switched off: only those are switched on again, so a light the
    /// data authored off stays off.
    dark: HashSet<u32>,
}

impl RefLights {
    /// Switches the lights of `entity` off or on in `lights`; the indices whose flag changed.
    pub(super) fn switch(
        &mut self,
        lights: &mut [GpuPlacedLight],
        entity: EntityId,
        on: bool,
    ) -> Vec<u32> {
        let mut changed = Vec::new();
        for &index in self.by_ref.get(&entity).into_iter().flatten() {
            let Some(light) = lights.get_mut(index as usize) else {
                tracing::error!("reference light index {index} is outside the cell's light vector");
                continue;
            };
            if on {
                if self.dark.remove(&index) {
                    light.flags &= !LIGHT_FLAG_OFF_BY_DEFAULT;
                    changed.push(index);
                }
            } else if light.flags & LIGHT_FLAG_OFF_BY_DEFAULT == 0 {
                light.flags |= LIGHT_FLAG_OFF_BY_DEFAULT;
                self.dark.insert(index);
                changed.push(index);
            }
        }
        changed
    }
}

/// A light of a drawn cell whose slab copy is still to be written.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct LightWrite {
    pub(super) grid: (i32, i32),
    pub(super) residency: u64,
    pub(super) index: u32,
}

impl WorldStreamer {
    /// Queues the slab copies of the lights a switch changed. A staged cell has no slab range:
    /// promotion uploads its light vector.
    pub(super) fn queue_light_writes(
        &mut self,
        grid: (i32, i32),
        residency: u64,
        loaded: bool,
        indices: Vec<u32>,
    ) {
        if indices.is_empty() {
            return;
        }
        self.lamp_candidates_dirty = true;
        if loaded {
            self.light_writes
                .extend(indices.into_iter().map(|index| LightWrite {
                    grid,
                    residency,
                    index,
                }));
        }
    }

    pub(crate) fn has_pending_light_writes(&self) -> bool {
        !self.light_writes.is_empty()
    }

    /// Writes the lights switched since the last call from the cells' light vectors into the
    /// slab. It runs before the light animation, which starts from the same vector and so keeps
    /// the flag.
    pub(crate) fn apply_light_writes(&mut self, targets: &mut StreamTargets) {
        write_light_mirrors(
            &self.loaded,
            &mut self.light_writes,
            targets.placed_lights,
            targets.queue,
        );
    }
}

fn write_light_mirrors(
    loaded: &HashMap<(i32, i32), CellResources>,
    writes: &mut Vec<LightWrite>,
    slab: &GpuSlab<GpuPlacedLight>,
    queue: &wgpu::Queue,
) {
    let mut pending = std::mem::take(writes);
    pending.sort_unstable();
    pending.dedup();
    for write in pending {
        let Some(res) = loaded.get(&write.grid) else {
            continue;
        };
        if let Some((slot, light)) = light_write_value(res, write) {
            slab.write(slot, std::slice::from_ref(light), queue);
        }
    }
}

/// The slab slot and the current value of the light a write names; `None` when the cell was
/// loaded again since or the index lies outside the light vector or the cell's slab range.
fn light_write_value(res: &CellResources, write: LightWrite) -> Option<(u32, &GpuPlacedLight)> {
    if res.residency != write.residency {
        return None;
    }
    let (offset, count) = res.light_range?;
    let Some(light) = res.lights.get(write.index as usize) else {
        tracing::error!(
            index = write.index,
            "queued light index is outside the cell's light vector"
        );
        return None;
    };
    if write.index >= count {
        tracing::error!(
            index = write.index,
            count,
            "queued light index is outside the cell's slab range"
        );
        return None;
    }
    let Some(slot) = offset.checked_add(write.index) else {
        tracing::error!(
            offset,
            index = write.index,
            "queued light slab offset overflow"
        );
        return None;
    };
    Some((slot, light))
}

#[cfg(test)]
mod tests {
    use bytemuck::Zeroable;

    use super::*;
    use crate::rendering::placed_light::LIGHT_FLAG_AMBIENT_ONLY;
    use crate::sim::refr_entity_id;

    const ANY: &str = "00ABCD:Test.esm";
    const NEIGHBOUR: &str = "00ABCE:Test.esm";
    const NONE: [u32; 0] = [];
    const OFF: u32 = LIGHT_FLAG_OFF_BY_DEFAULT;

    fn index_of(entity: EntityId, indices: Vec<u32>) -> RefLights {
        RefLights {
            by_ref: HashMap::from([(entity, indices)]),
            ..RefLights::default()
        }
    }

    #[test]
    fn reference_lights_restore_only_flags_the_switch_changed() {
        let entity = refr_entity_id(ANY);
        let mut index = index_of(entity, vec![0, 1, 2]);
        let mut lights = [GpuPlacedLight::zeroed(); 3];
        lights[1].flags = LIGHT_FLAG_OFF_BY_DEFAULT;
        lights[2].flags = LIGHT_FLAG_AMBIENT_ONLY;

        assert_eq!(index.switch(&mut lights, entity, false), [0, 2]);
        assert_eq!(index.switch(&mut lights, entity, false), NONE);
        assert_eq!(lights[0].flags, LIGHT_FLAG_OFF_BY_DEFAULT);
        assert_eq!(lights[1].flags, LIGHT_FLAG_OFF_BY_DEFAULT);
        assert_eq!(
            lights[2].flags,
            LIGHT_FLAG_AMBIENT_ONLY | LIGHT_FLAG_OFF_BY_DEFAULT
        );
        assert_eq!(
            index.switch(&mut lights, refr_entity_id(NEIGHBOUR), true),
            NONE
        );
        assert_eq!(index.switch(&mut lights, entity, true), [0, 2]);
        assert_eq!(index.switch(&mut lights, entity, true), NONE);
        assert_eq!(lights[0].flags, 0);
        assert_eq!(lights[1].flags, LIGHT_FLAG_OFF_BY_DEFAULT);
        assert_eq!(lights[2].flags, LIGHT_FLAG_AMBIENT_ONLY);
    }

    #[test]
    fn a_reference_without_lights_switches_nothing_in_either_direction() {
        let mut index = index_of(refr_entity_id(ANY), vec![0]);
        let mut lights = [GpuPlacedLight::zeroed()];

        let stranger = refr_entity_id(NEIGHBOUR);
        assert_eq!(index.switch(&mut lights, stranger, false), NONE);
        assert_eq!(index.switch(&mut lights, stranger, true), NONE);
        assert_eq!(lights[0].flags, 0);
    }

    #[test]
    fn an_invalid_reference_light_index_does_not_stop_the_valid_ones_after_it() {
        let entity = refr_entity_id(ANY);
        let mut index = index_of(entity, vec![1, 0]);
        let mut lights = [GpuPlacedLight::zeroed()];

        assert_eq!(index.switch(&mut lights, entity, false), [0]);
        assert_eq!(lights[0].flags, OFF);
        assert_eq!(index.switch(&mut lights, entity, true), [0]);
        assert_eq!(lights[0].flags, 0);
    }

    #[test]
    fn an_authored_off_light_is_never_marked_dark() {
        let entity = refr_entity_id(ANY);
        let mut index = index_of(entity, vec![0]);
        let mut lights = [GpuPlacedLight::zeroed()];
        lights[0].flags = LIGHT_FLAG_OFF_BY_DEFAULT;

        assert_eq!(index.switch(&mut lights, entity, false), NONE);
        assert_eq!(index.switch(&mut lights, entity, true), NONE);
        assert_eq!(lights[0].flags, LIGHT_FLAG_OFF_BY_DEFAULT);
    }

    #[test]
    fn queued_light_write_reads_current_mirror_only_for_its_residency_and_range() {
        let mut res = CellResources {
            residency: 9,
            lights: vec![GpuPlacedLight::zeroed(), GpuPlacedLight::zeroed()],
            light_range: Some((20, 2)),
            ..CellResources::default()
        };
        let write = LightWrite {
            grid: (0, 0),
            residency: 9,
            index: 1,
        };
        res.lights[1].flags = LIGHT_FLAG_OFF_BY_DEFAULT;
        res.lights[1].position = [1.0, 2.0, 3.0];
        res.lights[1].color = [0.25, 0.5, 1.0];
        let (slot, light) = light_write_value(&res, write).unwrap();
        assert_eq!(slot, 21);
        assert_eq!(light.flags, LIGHT_FLAG_OFF_BY_DEFAULT);
        assert_eq!(light.position, [1.0, 2.0, 3.0]);
        assert_eq!(light.color, [0.25, 0.5, 1.0]);
        res.lights[1].flags = 0;
        assert_eq!(light_write_value(&res, write).unwrap().1.flags, 0);
        assert!(
            light_write_value(
                &res,
                LightWrite {
                    residency: 8,
                    ..write
                }
            )
            .is_none()
        );
        assert!(light_write_value(&res, LightWrite { index: 2, ..write }).is_none());
        res.light_range = Some((20, 3));
        assert!(light_write_value(&res, LightWrite { index: 2, ..write }).is_none());
        res.light_range = Some((20, 1));
        assert!(light_write_value(&res, write).is_none());
        res.light_range = Some((u32::MAX, 2));
        assert!(light_write_value(&res, write).is_none());
        res.light_range = None;
        assert!(light_write_value(&res, write).is_none());
        assert_eq!(res.lights[1].position, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn double_toggle_uploads_latest_flags_before_the_model_animation() {
        use crate::rendering::gpu_test::{map_read, test_device};
        use crate::rendering::light_anim::{LightSample, animated_light};
        use glam::{Mat3, Vec3};

        fn read_light(
            device: &wgpu::Device,
            queue: &wgpu::Queue,
            slab: &GpuSlab<GpuPlacedLight>,
            offset: u32,
        ) -> GpuPlacedLight {
            let size = std::mem::size_of::<GpuPlacedLight>() as u64;
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("reference light readback"),
                size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            encoder.copy_buffer_to_buffer(
                &slab.buffer,
                u64::from(offset) * size,
                &readback,
                0,
                size,
            );
            queue.submit([encoder.finish()]);
            bytemuck::pod_read_unaligned(&map_read(device, &readback))
        }

        let Some((device, queue)) = test_device("reference light visibility") else {
            return;
        };
        let mut slab = GpuSlab::<GpuPlacedLight>::new(&device, "reference light visibility");
        let offset = slab.allocate(1, &device, &queue).unwrap();
        let entity = refr_entity_id(ANY);
        let grid = (0, 0);
        for initially_on in [true, false] {
            let mut cell = CellResources {
                residency: 9,
                lights: vec![GpuPlacedLight {
                    position: [1.0, 2.0, 3.0],
                    color: [1.0, 0.5, 0.25],
                    radius: 10.0,
                    ..GpuPlacedLight::zeroed()
                }],
                light_range: Some((offset, 1)),
                ..CellResources::default()
            };
            cell.ref_lights.by_ref.insert(entity, vec![0]);
            if !initially_on {
                cell.ref_lights.switch(&mut cell.lights, entity, false);
            }
            let mut writes = Vec::new();
            for on in [!initially_on, initially_on] {
                writes.extend(
                    cell.ref_lights
                        .switch(&mut cell.lights, entity, on)
                        .into_iter()
                        .map(|index| LightWrite {
                            grid,
                            residency: 9,
                            index,
                        }),
                );
            }
            let cells = HashMap::from([(grid, cell)]);
            write_light_mirrors(&cells, &mut writes, &slab, &queue);
            assert!(writes.is_empty());
            let uploaded = read_light(&device, &queue, &slab, offset);
            assert_eq!(
                uploaded.flags & LIGHT_FLAG_OFF_BY_DEFAULT != 0,
                !initially_on
            );
            assert_eq!(uploaded.position, [1.0, 2.0, 3.0]);
            assert_eq!(uploaded.color, [1.0, 0.5, 0.25]);
            let animated = animated_light(
                &cells[&grid].lights[0],
                &Mat3::IDENTITY,
                &LightSample {
                    dimmer: 0.5,
                    tint: Vec3::ONE,
                    offset: Vec3::X,
                },
            );
            slab.write(offset, &[animated], &queue);
            let actual = read_light(&device, &queue, &slab, offset);
            assert_eq!(actual.flags & LIGHT_FLAG_OFF_BY_DEFAULT != 0, !initially_on);
            assert_eq!(actual.position, [2.0, 2.0, 3.0]);
            assert_eq!(actual.color, [0.5, 0.25, 0.125]);
        }
    }
}
