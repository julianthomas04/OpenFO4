struct Params {
    adaptation: f32,
    darkening: f32,
    target_luminance: f32,
    min_exposure: f32,
    max_exposure: f32,
    ev_scale: f32,
    auto_enabled: u32,
}

struct State {
    adapted_luminance: f32,
    exposure: f32,
    measured_luminance: f32,
}

const TILES_PER_AXIS: u32 = 32u;
const TILE_COUNT: u32 = TILES_PER_AXIS * TILES_PER_AXIS;
const THREADS: u32 = 256u;
const MIN_LUMINANCE: f32 = 1e-4;
const MAX_LUMINANCE: f32 = 1e6;
const EXPONENT_MASK: u32 = 0x7f800000u;

@group(0) @binding(0) var hdr_scene: texture_2d<f32>;
@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var<storage, read_write> state: State;

@group(0) @binding(3) var<storage, read_write> tile_sums: array<f32, TILE_COUNT>;

var<workgroup> partial_sums: array<f32, THREADS>;

fn luminance(rgb: vec3<f32>) -> f32 {
    return dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn is_finite(value: f32) -> bool {
    return (bitcast<u32>(value) & EXPONENT_MASK) != EXPONENT_MASK;
}

fn sample_luminance(rgb: vec3<f32>) -> f32 {
    let value = luminance(rgb);
    return select(MIN_LUMINANCE, clamp(value, MIN_LUMINANCE, MAX_LUMINANCE), is_finite(value));
}

// Towards a brighter picture `params.adaptation` is the blend factor; towards a darker one the
// adapted luminance keeps at least `params.darkening` of itself. Both are scaled by the frame time.
fn adapt(adapted: f32, measured: f32) -> f32 {
    if !is_finite(adapted) || adapted <= 0.0 {
        return measured;
    }
    if measured < adapted {
        return max(measured, adapted * params.darkening);
    }
    return adapted + (measured - adapted) * params.adaptation;
}

// Sums `partial_sums` over the workgroup into `partial_sums[0]`.
fn reduce_partial_sums(thread: u32) {
    for (var stride = THREADS / 2u; stride > 0u; stride = stride / 2u) {
        workgroupBarrier();
        if thread < stride {
            partial_sums[thread] += partial_sums[thread + stride];
        }
    }
}

// One workgroup per tile of the 32x32 grid laid over the picture. The integer division makes the
// tiles an exact partition: every pixel belongs to one tile, and a picture smaller than the grid
// leaves some tiles empty.
@compute @workgroup_size(256)
fn reduce(
    @builtin(workgroup_id) tile: vec3<u32>,
    @builtin(local_invocation_index) thread: u32,
) {
    let size = textureDimensions(hdr_scene);
    let first = tile.xy * size / TILES_PER_AXIS;
    let end = (tile.xy + 1u) * size / TILES_PER_AXIS;
    let extent = end - first;
    var total = 0.0;
    for (var index = thread; index < extent.x * extent.y; index = index + THREADS) {
        let pixel = first + vec2<u32>(index % extent.x, index / extent.x);
        total += sample_luminance(textureLoad(hdr_scene, pixel, 0).rgb);
    }
    partial_sums[thread] = total;

    reduce_partial_sums(thread);
    if thread == 0u {
        tile_sums[tile.y * TILES_PER_AXIS + tile.x] = partial_sums[0];
    }
}

@compute @workgroup_size(256)
fn adapt_exposure(@builtin(local_invocation_index) thread: u32) {
    var total = 0.0;
    for (var tile = thread; tile < TILE_COUNT; tile = tile + THREADS) {
        total += tile_sums[tile];
    }
    partial_sums[thread] = total;

    reduce_partial_sums(thread);
    if thread == 0u {
        let size = vec2<f32>(textureDimensions(hdr_scene));
        let measured = partial_sums[0] / (size.x * size.y);
        let adapted = adapt(state.adapted_luminance, measured);
        state.adapted_luminance = adapted;
        state.measured_luminance = measured;
        let automatic = clamp(params.target_luminance / adapted, params.min_exposure, params.max_exposure);
        state.exposure = select(1.0, automatic, params.auto_enabled != 0u) * params.ev_scale;
    }
}
