// Screen-space HUD art: quads in clip space drawn from the HUD art atlas, which holds every frame
// rasterised once at a fine resolution (see `hud/fine_raster.rs`). A pixel's coverage is the
// average of the fine coverage over its footprint, the fine texels the pixel spans, so the art is
// drawn at any size and sub-pixel place as a vector renderer would draw it there. The art is
// white mask art, so its colour is the HUD tint itself, as for an opaque white rectangle of
// hud.wgsl; coverage, the quad's alpha and the HUD opacity make the alpha. The tint is linear
// light; the colour is encoded here once, as the target is a view without sRGB encoding and the
// blend works on display values (see `hud/pipeline.rs`). The colour weight multiplies the encoded
// display bytes, not the linear light, and a weight above 1 is limited per channel at the byte
// range.
//
// A shadow quad (shadow alpha above 0) draws the black drop shadow beneath its art: the art swept
// down and right by the reach. A fine texel's swept coverage is the most of its own geometric
// coverage and the ramps of its three shadow distances against the reach in texels (each of the
// row and column ones times the extent of the art it was measured from); less the art's coverage
// it is the black the art leaves visible. The alpha is set so that once the art is blended over
// it, the pixel shows the art over its own coverage, black over the rest of the swept coverage
// and the world only beyond: under the art's left and top edges no shadow darkens the world.

struct HudTint {
    color: vec3<f32>,
    opacity: f32,
};

@group(0) @binding(0) var<uniform> tint: HudTint;
// Per texel: coverage, geometric coverage, the art height of the row distance, the art width of
// the column distance.
@group(1) @binding(0) var coverage_texels: texture_2d<f32>;
// Per texel: the diagonal, row and column shadow distances in fixed point.
@group(1) @binding(1) var distance_texels: texture_2d<u32>;

// The most fine texels a footprint spans on each axis: `MAX_TEXELS_PER_PX` in `hud/art.rs`, plus
// the one a footprint between texels reaches into.
const MAX_FOOTPRINT_TEXELS: i32 = 16;
// The fixed point of the shadow distances: `DISTANCE_STEPS_PER_TEXEL` and `DISTANCE_BIAS` in
// `hud/fine_raster.rs`.
const DISTANCE_STEPS_PER_TEXEL: f32 = 64.0;
const DISTANCE_BIAS: f32 = 1.0;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) texel: vec2<f32>,
    @location(1) @interpolate(flat) slot: vec4<f32>,
    @location(2) @interpolate(flat) texels_per_px: f32,
    @location(3) @interpolate(flat) alpha: f32,
    @location(4) @interpolate(flat) colour_weight: f32,
    @location(5) @interpolate(flat) shadow: f32,
    @location(6) @interpolate(flat) reach: f32,
};

@vertex
fn vs_main(
    @location(0) pos: vec2<f32>,
    @location(1) texel: vec2<f32>,
    @location(2) slot: vec4<f32>,
    @location(3) texels_per_px: f32,
    @location(4) alpha: f32,
    @location(5) colour_weight: f32,
    @location(6) shadow: f32,
    @location(7) reach: f32,
) -> VsOut {
    var out: VsOut;
    out.clip = vec4<f32>(pos, 0.0, 1.0);
    out.texel = texel;
    out.slot = slot;
    out.texels_per_px = texels_per_px;
    out.alpha = alpha;
    out.colour_weight = colour_weight;
    out.shadow = shadow;
    out.reach = reach;
    return out;
}

// The share of a texel the art swept by `reach` texels covers, by a stored shadow distance.
fn ramp(stored: u32, reach: f32) -> f32 {
    let distance = f32(stored) / DISTANCE_STEPS_PER_TEXEL - DISTANCE_BIAS;
    return clamp(0.5 + reach - distance, 0.0, 1.0);
}

struct Footprint {
    // The art's coverage of the pixel.
    own: f32,
    // The swept art's coverage of the pixel; 0 without a shadow.
    swept: f32,
};

// The coverages of the pixel whose footprint is centred on the fine texel position `centre`,
// `size` texels wide and tall, in the raster `slot`; the swept one by `reach` texels when
// `with_shadow`.
fn footprint(centre: vec2<f32>, size: f32, slot: vec4<f32>, reach: f32, with_shadow: bool) -> Footprint {
    let low = centre - vec2<f32>(0.5 * size);
    let high = centre + vec2<f32>(0.5 * size);
    let first = vec2<i32>(floor(low));
    let count = min(vec2<i32>(ceil(high)) - first, vec2<i32>(MAX_FOOTPRINT_TEXELS));
    let slot_low = vec2<i32>(slot.xy);
    let slot_high = vec2<i32>(slot.zw);
    var own = 0.0;
    var swept = 0.0;
    for (var row = 0; row < count.y; row++) {
        let y = first.y + row;
        let row_weight = min(high.y, f32(y + 1)) - max(low.y, f32(y));
        for (var column = 0; column < count.x; column++) {
            let texel = vec2<i32>(first.x + column, y);
            if any(texel < slot_low) || any(texel >= slot_high) {
                continue;
            }
            let weight = row_weight * (min(high.x, f32(texel.x + 1)) - max(low.x, f32(texel.x)));
            let cover = textureLoad(coverage_texels, texel, 0);
            own += weight * cover.r;
            if with_shadow {
                let distances = textureLoad(distance_texels, texel, 0);
                let by_row = cover.b * ramp(distances.y, reach);
                let by_column = cover.a * ramp(distances.z, reach);
                swept += weight * max(max(cover.g, ramp(distances.x, reach)), max(by_row, by_column));
            }
        }
    }
    let area = size * size;
    return Footprint(own / area, swept / area);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let with_shadow = in.shadow > 0.0;
    let reach = in.reach * in.texels_per_px;
    let covered = footprint(in.texel, in.texels_per_px, in.slot, reach, with_shadow);
    let art_alpha = covered.own * in.alpha * tint.opacity;
    if !with_shadow {
        let colour = min(linear_to_srgb(tint.color) * in.colour_weight, vec3<f32>(1.0));
        return vec4<f32>(colour, art_alpha);
    }
    // Blended beneath the art at `art_alpha`, this leaves the world `1 - darkness * (swept - own)
    // - art_alpha` of the pixel: black over the swept coverage the art does not cover.
    let darkness = in.shadow * tint.opacity;
    let black = max(covered.swept - covered.own, 0.0);
    let alpha = select(darkness * black / (1.0 - art_alpha), 0.0, art_alpha >= 1.0);
    return vec4<f32>(0.0, 0.0, 0.0, clamp(alpha, 0.0, 1.0));
}
