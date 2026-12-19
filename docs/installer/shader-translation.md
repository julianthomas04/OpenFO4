# Shader translation

`shader_translator/` translates the game's shaders from its shader archive into
WGSL. `archive/` reads the shader package, `dxbc/` decodes the compiled DirectX
bytecode, and `wgsl/` writes the WGSL.

`shader_manifest.json` lists which shaders to translate and where each of their
resources lands in WGSL. The output is functions and their interface types
rather than complete shaders; the engine's wrappers supply the rest (see
[rendering](../engine/rendering/README.md)).

A manifest shader names its DXBC by `sha256`, the SHA-256 of the DXBC bytes, so
its position in the archive does not matter. When several archive entries share
the hash, the one with the lowest blob id is used. The output manifest records
the blob id that was used as `source_blob`.

A family is located by `fxp_group` and verified by `fingerprint` before any of
its shaders is read. The byte layout of the fingerprint is defined by
`FxpFamilyLocator` in `step/fxp_family_locator.cs`. The effect shader catalog
that NIF conversion uses locates its group through the same family record.

A hash or fingerprint the archive does not match stops the run, naming the
shader or family.

The shaders folder is replaced as a whole, so a failed run leaves the previous
one untouched.

## Stand-ins

Where the bytecode lacks information the WGSL needs, the translator substitutes
an approximation. Each one is named `Stand-in L<n>` in the code and in a
comment line of the generated WGSL where it is used.

**L1, typed UAV format.** The texel format of a typed UAV is in the game's
D3D view of the texture, not in the bytecode. `ShaderBindingMap.Sequential`,
which builds the bindings when the translator is given none, chooses
`r32`, `rg32` or `rgba32` with `float`, `uint` or `sint`: the scalar kind comes
from the declared return type, the channel count from the channels the loads
read (all four when the UAV is only stored to or never loaded). A UAV that is
both read and written with more than one channel is rejected, because WGSL
allows `read_write` only for one 32-bit channel. A `uav_format` in a manifest
binding always wins, and a manifest binding without one is still an error. The
default is not faithful in channel width and in unorm, snorm and half
quantisation, which differ when the game's texture is not 32 bits per channel.

**L2, `lod`.** WGSL has no equivalent of the `lod` instruction. In pixel
shaders on 2D textures, the only case translated, it is emulated as the base-2
logarithm of the larger screen-space derivative of the coordinate in texels.
The first component is clamped to `[0, mip count - 1]` of the bound texture,
the second is left unclamped. A zero derivative is floored to a finite value
(about -49.8) where hardware gives negative infinity. WGSL's uniformity
analysis rejects derivatives in non-uniform control flow unless the diagnostic
is switched off, which the engine's module composition (`MODULE_PRELUDE` in
`composition.rs`) does for every module with translated parts; their values
there are then indeterminate, where D3D computes them across the quad. The
emulation is not faithful to the hardware's derivative precision and LOD
rounding, to anisotropic filtering, to the sampler's minimum and maximum LOD
and bias, and to the mip count of the game's own texture.
