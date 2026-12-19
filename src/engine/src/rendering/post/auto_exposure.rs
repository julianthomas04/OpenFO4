use std::time::Instant;

use wgpu::util::DeviceExt;

use crate::rendering::{
    device_loss::DeviceLossMonitor,
    gpu_profiler::{GpuPass, GpuProfiler, SpanPart},
    lighting::state::ExposureReadout,
    readback_ring::{ReadbackError, ReadbackRing},
    shaders,
};

mod trace;

use trace::{ExposureTrace, trace_enabled};

const STATE_BYTES: u64 = std::mem::size_of::<ExposureReadout>() as u64;

/// Layout mirrored by `Params` in `shaders/auto_exposure.wgsl`.
#[repr(C)]
#[derive(Debug, Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct AutoExposureParams {
    /// The share of the way towards a brighter picture the adapted luminance moves this frame.
    pub adaptation: f32,
    /// The least share of itself the adapted luminance keeps this frame towards a darker picture.
    pub darkening: f32,
    /// The luminance times exposure the automatic exposure settles at.
    pub target_luminance: f32,
    pub min: f32,
    pub max: f32,
    pub ev_scale: f32,
    pub auto: u32,
}

const AT_ONCE_ADAPTATION: f32 = 1.0;
const AT_ONCE_DARKENING: f32 = 0.0;

impl AutoExposureParams {
    /// The same parameters with the eye adapting fully within one frame, as if it had converged.
    #[must_use]
    pub fn adapted_at_once(self) -> Self {
        Self {
            adaptation: AT_ONCE_ADAPTATION,
            darkening: AT_ONCE_DARKENING,
            ..self
        }
    }

    /// Whether the eye adapts fully within one frame.
    #[must_use]
    pub fn adapts_at_once(&self) -> bool {
        self.adaptation == AT_ONCE_ADAPTATION && self.darkening == AT_ONCE_DARKENING
    }
}

/// Tiles per axis of the grid the meter lays over the picture, whatever its size. A tile covers
/// `width / 32 x height / 32` pixels, so the largest picture the device allows (8192 x 8192 at the
/// default wgpu limits) needs no more than the 1024 sums the buffer holds.
const TILES_PER_AXIS: u32 = 32;
const TILE_SUMS_BYTES: u64 =
    (TILES_PER_AXIS * TILES_PER_AXIS) as u64 * std::mem::size_of::<f32>() as u64;

/// Measures the mean luminance of the HDR target on the GPU and adapts
/// the exposure the tonemap reads towards it. The mean covers every pixel: one dispatch sums the
/// guarded luminance of each tile, a second sums the tiles and adapts.
/// `ExposureReadout` doubles as the layout of the state buffer, which starts zeroed: the first
/// frame snaps.
pub struct AutoExposure {
    reduce_pipeline: wgpu::ComputePipeline,
    adapt_pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    params: wgpu::Buffer,
    pub state: wgpu::Buffer,
    tile_sums: wgpu::Buffer,
    ring: ReadbackRing,
    trace: Option<ExposureTrace>,
}

impl AutoExposure {
    pub fn new(device: &wgpu::Device, hdr_view: &wgpu::TextureView) -> Self {
        let shader = shaders::AUTO_EXPOSURE.compile(device);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("auto_exposure_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<
                            AutoExposureParams,
                        >() as u64),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(STATE_BYTES),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(TILE_SUMS_BYTES),
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("auto_exposure_pipeline_layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |label, entry_point| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                module: &shader,
                entry_point: Some(entry_point),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        };
        let reduce_pipeline = pipeline("auto_exposure_reduce_pipeline", "reduce");
        let adapt_pipeline = pipeline("auto_exposure_adapt_pipeline", "adapt_exposure");

        let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("auto_exposure_params"),
            contents: bytemuck::bytes_of(&<AutoExposureParams as bytemuck::Zeroable>::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let state = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("auto_exposure_state"),
            size: STATE_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let tile_sums = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("auto_exposure_tile_sums"),
            size: TILE_SUMS_BYTES,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let bind_group =
            Self::create_bind_group(device, &layout, hdr_view, &params, &state, &tile_sums);

        Self {
            reduce_pipeline,
            adapt_pipeline,
            layout,
            bind_group,
            params,
            state,
            tile_sums,
            ring: ReadbackRing::new(device, "auto_exposure", STATE_BYTES),
            trace: trace_enabled(crate::utils::env_flag).then(ExposureTrace::default),
        }
    }

    pub fn rebind_source(&mut self, device: &wgpu::Device, hdr_view: &wgpu::TextureView) {
        self.bind_group = Self::create_bind_group(
            device,
            &self.layout,
            hdr_view,
            &self.params,
            &self.state,
            &self.tile_sums,
        );
    }

    pub fn write_params(&self, queue: &wgpu::Queue, params: &AutoExposureParams) {
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(params));
        if let Some(trace) = &self.trace {
            trace.step_written(params);
        }
    }

    pub fn encode(&mut self, encoder: &mut wgpu::CommandEncoder, profiler: &GpuProfiler) {
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("auto_exposure"),
                timestamp_writes: profiler.compute_writes(GpuPass::AutoExposure, SpanPart::Whole),
            });
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_pipeline(&self.reduce_pipeline);
            pass.dispatch_workgroups(TILES_PER_AXIS, TILES_PER_AXIS, 1);
            pass.set_pipeline(&self.adapt_pipeline);
            pass.dispatch_workgroups(1, 1, 1);
        }
        let slot = self.ring.acquire();
        if let Some(slot) = slot {
            encoder.copy_buffer_to_buffer(&self.state, 0, self.ring.buffer(slot), 0, STATE_BYTES);
        }
        if let Some(trace) = &mut self.trace {
            trace.encoded(slot);
        }
    }

    pub fn post_submit(&mut self) {
        self.ring.post_submit();
    }

    /// Non-blocking: the newest completed readback, if any arrived. Called once per frame.
    pub fn poll(
        &mut self,
        device: &wgpu::Device,
        device_loss: &DeviceLossMonitor,
    ) -> Result<Option<ExposureReadout>, ReadbackError> {
        let trace = &mut self.trace;
        if let Some(line) = trace
            .as_mut()
            .and_then(|trace| trace.start_frame(Instant::now()))
        {
            tracing::info!("{line}");
        }
        let mut latest = None;
        self.ring.poll(device, device_loss, |slot, data| {
            let readout = *bytemuck::from_bytes::<ExposureReadout>(data);
            if let Some(trace) = trace {
                trace.arrived(slot, readout);
            }
            latest = Some(readout);
        })?;
        Ok(latest)
    }

    fn create_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        hdr_view: &wgpu::TextureView,
        params: &wgpu::Buffer,
        state: &wgpu::Buffer,
        tile_sums: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("auto_exposure_bind_group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(hdr_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: state.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: tile_sums.as_entire_binding(),
                },
            ],
        })
    }
}

#[cfg(test)]
mod gpu_tests;
