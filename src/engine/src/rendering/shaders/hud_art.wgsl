// Screen-space HUD art: textured quads in clip space from the HUD art atlas, which holds only
// coverage, each raster made at the size and place it is drawn at and laid texel for pixel. The
// art is white mask art, so its colour is the HUD tint itself, as for an opaque white rectangle of
// hud.wgsl; coverage, the quad's alpha and the HUD opacity make the alpha. The tint is linear
// light; the colour is encoded here once, as the target is a view without sRGB encoding and the
// blend works on display values (see `hud/pipeline.rs`). The colour weight multiplies the encoded
// display bytes, not the linear light, and a weight above 1 is limited per channel at the byte
// range.
//
// A shadow quad (shadow alpha above 0) draws the black drop shadow beneath its art: the art swept
// down and right by the reach, as the most coverage of copies moved by every step of at most one
// pixel from 0 to the reach on each axis, less what the art itself covers there. Its alpha is set
// so that once the art is blended over it, the pixel shows the art over its own coverage, black
// over the rest of the swept coverage and the world only beyond: under the art's anti-aliased
// left and top edges no shadow darkens the world.

struct HudTint {
    color: vec3<f32>,
    opacity: f32,
};

@group(0) @binding(0) var<uniform> tint: HudTint;
@group(1) @binding(0) var atlas: texture_2d<f32>;
@group(1) @binding(1) var atlas_sampler: sampler;

// The largest step between two copies of the sweep, in pixels: copies a pixel apart leave no gap
// between them for art strokes at least a pixel wide.
const SWEEP_STEP_PX: f32 = 1.0;
// A bound on the steps per axis, far above the 2 px shadow at 1080p (3 copies per axis).
const MAX_SWEEP_STEPS: i32 = 8;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) texel: vec2<f32>,
    @location(1) @interpolate(flat) slot: vec4<f32>,
    @location(2) @interpolate(flat) alpha: f32,
    @location(3) @interpolate(flat) colour_weight: f32,
    @location(4) @interpolate(flat) shadow: f32,
    @location(5) @interpolate(flat) reach: f32,
};

@vertex
fn vs_main(
    @location(0) pos: vec2<f32>,
    @location(1) texel: vec2<f32>,
    @location(2) slot: vec4<f32>,
    @location(3) alpha: f32,
    @location(4) colour_weight: f32,
    @location(5) shadow: f32,
    @location(6) reach: f32,
) -> VsOut {
    var out: VsOut;
    out.clip = vec4<f32>(pos, 0.0, 1.0);
    out.texel = texel;
    out.slot = slot;
    out.alpha = alpha;
    out.colour_weight = colour_weight;
    out.shadow = shadow;
    out.reach = reach;
    return out;
}

// The art's coverage at the atlas texel position `texel`, none outside the raster `slot`.
fn coverage(texel: vec2<f32>, slot: vec4<f32>) -> f32 {
    let inside = all(texel >= slot.xy) && all(texel < slot.zw);
    let size = vec2<f32>(textureDimensions(atlas));
    let sampled = textureSampleLevel(atlas, atlas_sampler, texel / size, 0.0).r;
    return select(0.0, sampled, inside);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let own = coverage(in.texel, in.slot);
    let art_alpha = own * in.alpha * tint.opacity;
    if in.shadow <= 0.0 {
        let colour = min(linear_to_srgb(tint.color) * in.colour_weight, vec3<f32>(1.0));
        return vec4<f32>(colour, art_alpha);
    }
    let steps = clamp(i32(ceil(in.reach / SWEEP_STEP_PX)), 1, MAX_SWEEP_STEPS);
    let step = in.reach / f32(steps);
    var swept = own;
    for (var down = 0; down <= steps; down++) {
        for (var right = 0; right <= steps; right++) {
            let moved = in.texel - vec2<f32>(f32(right), f32(down)) * step;
            swept = max(swept, coverage(moved, in.slot));
        }
    }
    // Blended beneath the art at `art_alpha`, this leaves the world `1 - darkness * (swept - own)
    // - art_alpha` of the pixel: black over the swept coverage the art does not cover.
    let darkness = in.shadow * tint.opacity;
    let alpha = select(darkness * (swept - own) / (1.0 - art_alpha), 0.0, art_alpha >= 1.0);
    return vec4<f32>(0.0, 0.0, 0.0, clamp(alpha, 0.0, 1.0));
}
