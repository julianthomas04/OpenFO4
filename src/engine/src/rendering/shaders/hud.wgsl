// Screen-space HUD overlay: solid colored triangles in clip space, multiplied
// by the global HUD tint. The CPU emits clip-space positions directly (no
// view-projection), so the vertex stage is pass-through. The tint reproduces
// FO4's white/greyscale art * fPipboyEffectColor multiply (Pip-Boy green).
// A vertex's tint weight blends that multiply away for colours that must reach
// the screen as they are (a warning); the opacity always applies.
//
// The target is a view without sRGB encoding, so the blend works on display values. `fs_main`
// writes the colour as it is handed over (display values); `fs_from_linear` takes linear-light
// colours and tint, multiplies them there and encodes the product once.

struct HudTint {
    color: vec3<f32>,
    opacity: f32,
};

@group(0) @binding(0) var<uniform> tint: HudTint;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) tint_weight: f32,
};

@vertex
fn vs_main(
    @location(0) pos: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) tint_weight: f32,
) -> VsOut {
    var out: VsOut;
    out.clip = vec4<f32>(pos, 0.0, 1.0);
    out.color = color;
    out.tint_weight = tint_weight;
    return out;
}

fn tinted(in: VsOut) -> vec4<f32> {
    let rgb = mix(in.color.rgb, in.color.rgb * tint.color, in.tint_weight);
    return vec4<f32>(rgb, in.color.a * tint.opacity);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return tinted(in);
}

@fragment
fn fs_from_linear(in: VsOut) -> @location(0) vec4<f32> {
    let linear = tinted(in);
    return vec4<f32>(linear_to_srgb(linear.rgb), linear.a);
}
