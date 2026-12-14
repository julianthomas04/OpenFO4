// Screen-space HUD art: textured quads in clip space from the HUD art atlas, which holds only
// coverage. The art is white mask art, so its colour is the HUD tint itself, as for an opaque
// white rectangle of hud.wgsl, or black for a shadow (colour weight 0); coverage, the quad's alpha
// and the HUD opacity make the alpha.

struct HudTint {
    color: vec3<f32>,
    opacity: f32,
};

@group(0) @binding(0) var<uniform> tint: HudTint;
@group(1) @binding(0) var atlas: texture_2d<f32>;
@group(1) @binding(1) var atlas_sampler: sampler;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) alpha: f32,
    @location(2) colour_weight: f32,
};

@vertex
fn vs_main(
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) alpha: f32,
    @location(3) colour_weight: f32,
) -> VsOut {
    var out: VsOut;
    out.clip = vec4<f32>(pos, 0.0, 1.0);
    out.uv = uv;
    out.alpha = alpha;
    out.colour_weight = colour_weight;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let coverage = textureSample(atlas, atlas_sampler, in.uv).r;
    return vec4<f32>(tint.color * in.colour_weight, coverage * in.alpha * tint.opacity);
}
