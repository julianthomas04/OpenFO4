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
