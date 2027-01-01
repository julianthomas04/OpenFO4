#!/usr/bin/env python3
# -*- coding: utf-8 -*-
# Modified by OpenFO4 contributors, 2026: collision materials, transforms, nodes, ragdolls and compound shapes
# (static and dynamic compounds, compressed-mesh children, instance rotation, translation and scale).
# Based on the GPL-3.0 PyNifly helper; see SOURCE.md for provenance and source review baseline.
"""
bhk_autounpack.py
-----------------
Extract collision mesh from FO4 bhkPhysicsSystem Havok packfile bytes.

Can be run standalone against a .nif file:
  python bhk_autounpack.py <input.nif>
  Output is written to bhk_autounpack.obj next to this script.

Config flags (edit in this file):
  TRIANGULATE_OUTPUT   - triangulate polytopes (compressed mesh is always triangulated)

Notes:
  Convex polytopes are returned as the raw inner hull (no Minkowski expansion applied
  here).  The convexRadius per shape is returned alongside the geometry so the caller
  can apply expansion (e.g. Blender Displace + Bevel modifiers) at a higher level.

Pure packfile parsing — no heuristics, no buffer scoring, no guessing.
Uses local/virtual fixups and known hknpCompressedMeshShapeData layout.

hknpCompressedMeshShapeData layout (hk_2014.1.0):
  +0x10: hkArray<Section*>  (unused here)
  +0x20: aabb_min  (vec4)
  +0x30: aabb_max  (vec4)
  +0x50: hkArray<Section>   sections
  +0x60: hkArray<u32>       quadIndices
  +0x70: hkArray<u16>       sharedVertexMapping (per-section shidx -> global large vert)
  +0x80: hkArray<u32>       packedVertices
  +0x90: hkArray<u64>       sharedVertices (large 21-21-22 encoded, object-level AABB)
  +0xA0: hkArray<u32>       primitiveRuns (per-quad material index, run-length encoded per section)

Section struct (stride 0x60):
  +0x00: hkArray<u8>   treeNodes
  +0x10: aabb_min (vec4)
  +0x20: aabb_max (vec4)
  +0x30: base     (vec3)
  +0x3C: scaleX, +0x40: scaleY, +0x44: scaleZ
  +0x48: firstPackedVertex  (u32)
  +0x4C: packed(firstShidxEntry << 8 | numPackedVertices)  — byte-packed when fits u8
  +0x50: packed(firstQuad << 8 | numQuads)                 — byte-packed when fits u8
  +0x54: packed(firstRun << 8 | numRuns)                   — this section's slice of primitiveRuns
  +0x58: packed field (purpose TBD)
  +0x5C: (reserved)

Packed vertex: u32 -> 11-bit X | 11-bit Y | 10-bit Z
Quad: 4x u8 indices (or 4x u16 for large meshes)
Axis: OBJ writes (x, z, -y) for Creation Engine orientation.

hknpConvexPolytopeShape layout (hk_2014.1.0):
  +0x14: float convexRadius  — Minkowski expansion radius
  +0x30: [u16 numVertices, u16 verticesOffset]   base = +0x30
  +0x40: [u16 numFaces,    u16 planesOffset]     base = +0x40
  +0x44: [u16 numPlanes,   u16 facesOffset]      base = +0x44
  +0x48: [u16 numFVI,      u16 fviOffset]        base = +0x48
"""

import struct
import sys
from collections import Counter
from dataclasses import dataclass, field
from typing import Dict, List, Optional, Tuple
import math
from pathlib import Path

# ── helpers ──────────────────────────────────────────────────────────────────

def u8(data: bytes, off: int) -> int:
    return data[off]

def u16(data: bytes, off: int) -> int:
    return struct.unpack_from("<H", data, off)[0]

def u32(data: bytes, off: int) -> int:
    return struct.unpack_from("<I", data, off)[0]

def i32(data: bytes, off: int) -> int:
    return struct.unpack_from("<i", data, off)[0]

def u64(data: bytes, off: int) -> int:
    return struct.unpack_from("<Q", data, off)[0]

def f32(data: bytes, off: int) -> float:
    return struct.unpack_from("<f", data, off)[0]

def vec3(data: bytes, off: int) -> Tuple[float, float, float]:
    return struct.unpack_from("<fff", data, off)

def vec4(data: bytes, off: int) -> Tuple[float, float, float, float]:
    return struct.unpack_from("<ffff", data, off)

def trunc_f16_decode(data: bytes, off: int) -> float:
    """Decode a truncated float16 (upper 16 bits of float32) at offset."""
    return struct.unpack('<f', struct.pack('<I', u16(data, off) << 16))[0]

def trunc_f16_encode(value: float) -> int:
    """Encode a float as truncated float16 (upper 16 bits of float32)."""
    return struct.unpack('<I', struct.pack('<f', value))[0] >> 16

Vert3 = Tuple[float, float, float]
Tri = Tuple[int, int, int]
Face = Tuple[int, ...]
Mat3 = Tuple[Tuple[float, float, float],
             Tuple[float, float, float],
             Tuple[float, float, float]]

# Output triangulation toggle (polytopes only; compressed mesh stays triangulated)
TRIANGULATE_OUTPUT = False


def quat_to_matrix(qx: float, qy: float, qz: float, qw: float) -> Mat3:
    """Convert quaternion (x,y,z,w) to 3x3 rotation matrix (row-major)."""
    xx, yy, zz = qx * qx, qy * qy, qz * qz
    xy, xz, yz = qx * qy, qx * qz, qy * qz
    wx, wy, wz = qw * qx, qw * qy, qw * qz
    return (
        (1 - 2 * (yy + zz),     2 * (xy - wz),     2 * (xz + wy)),
        (    2 * (xy + wz), 1 - 2 * (xx + zz),     2 * (yz - wx)),
        (    2 * (xz - wy),     2 * (yz + wx), 1 - 2 * (xx + yy)),
    )


def mat3_mul(a: Mat3, b: Mat3) -> Mat3:
    """Multiply two 3x3 matrices."""
    return tuple(
        tuple(sum(a[i][k] * b[k][j] for k in range(3)) for j in range(3))
        for i in range(3)
    )  # type: ignore


def unpack_vertex(v: int) -> Tuple[int, int, int]:
    """11-11-10 packed vertex."""
    return (v & 0x7FF), ((v >> 11) & 0x7FF), ((v >> 22) & 0x3FF)


def decode_large_vertices(data: bytes, buf_abs: int, count: int,
                          bb_min: Tuple[float, float, float],
                          bb_max: Tuple[float, float, float]) -> List[Vert3]:
    """Decode count packed 21-21-22 large vertices (u64 each).

    Uses the object-level AABB for quantization boundaries.
    Format: x = bits[0:20], y = bits[21:41], z = bits[42:63].
    """
    verts: List[Vert3] = []
    sx = (bb_max[0] - bb_min[0]) / ((1 << 21) - 1)
    sy = (bb_max[1] - bb_min[1]) / ((1 << 21) - 1)
    sz = (bb_max[2] - bb_min[2]) / ((1 << 22) - 1)
    for i in range(count):
        off = buf_abs + i * 8
        if off + 8 > len(data):
            break
        v = u64(data, off)
        qx = v & 0x1FFFFF
        qy = (v >> 21) & 0x1FFFFF
        qz = (v >> 42) & 0x3FFFFF
        verts.append((bb_min[0] + qx * sx,
                      bb_min[1] + qy * sy,
                      bb_min[2] + qz * sz))
    return verts

# ── packfile parsing ─────────────────────────────────────────────────────────

@dataclass
class SectionHdr:
    name: str
    abs_start: int
    local_fix: int
    global_fix: int
    virt_fix: int
    exports: int
    end: int


def parse_section_headers(data: bytes) -> Dict[str, SectionHdr]:
    """Parse the 3 packfile section headers at offset 0x40."""
    hdrs: Dict[str, SectionHdr] = {}
    for i in range(3):
        base = 0x40 + i * 0x40
        raw = data[base:base + 19].split(b"\x00")[0]
        if not raw:
            continue
        name = raw.decode("ascii", errors="replace")
        s = u32(data, base + 0x14)
        hdrs[name] = SectionHdr(
            name=name, abs_start=s,
            local_fix=s + u32(data, base + 0x18),
            global_fix=s + u32(data, base + 0x1C),
            virt_fix=s + u32(data, base + 0x20),
            exports=s + u32(data, base + 0x24),
            end=s + u32(data, base + 0x2C),
        )
    return hdrs


def parse_local_fixups(data: bytes, hdr: SectionHdr) -> Dict[int, int]:
    """src_rel -> dst_rel within __data__ section."""
    fix: Dict[int, int] = {}
    pos = hdr.local_fix
    end = min(hdr.global_fix, len(data))
    while pos + 8 <= end:
        src = u32(data, pos)
        dst = u32(data, pos + 4)
        if src == 0xFFFFFFFF:
            break
        fix[src] = dst
        pos += 8
    return fix


def parse_virtual_fixups(data: bytes, hdr: SectionHdr, cn_start: int) -> List[Tuple[int, str]]:
    """Return list of (rel_offset, class_name) for objects in __data__."""
    objs: List[Tuple[int, str]] = []
    pos = hdr.virt_fix
    end = min(hdr.exports, len(data))
    while pos + 12 <= end:
        src = u32(data, pos)
        _sec = u32(data, pos + 4)
        name_off = u32(data, pos + 8)
        if src == 0xFFFFFFFF:
            break
        abs_name = cn_start + name_off
        cls = ""
        try:
            ne = data.index(b"\x00", abs_name, abs_name + 128)
            cls = data[abs_name:ne].decode("ascii", errors="replace")
        except ValueError:
            cls = f"?{name_off:#x}"
        objs.append((src, cls))
        pos += 12
    return objs


def parse_global_fixups(data: bytes, hdr: SectionHdr) -> Dict[int, Tuple[int, int]]:
    """src_rel -> (dst_section_index, dst_rel) for __data__ section."""
    fix: Dict[int, Tuple[int, int]] = {}
    pos = hdr.global_fix
    end = min(hdr.virt_fix, len(data))
    while pos + 12 <= end:
        src = u32(data, pos)
        sec = u32(data, pos + 4)
        dst = u32(data, pos + 8)
        if src == 0xFFFFFFFF:
            break
        fix[src] = (sec, dst)
        pos += 12
    return fix


@dataclass
class BodyTransform:
    """A body pose, or a compound instance placing its child: v -> rotation * (scale * v) + position."""
    position: Vert3
    rotation: Mat3  # from quaternion
    scale: Vert3 = (1.0, 1.0, 1.0)  # per axis; only compound instances carry one


@dataclass
class PhysicsProps:
    """Per-body physics properties from dyn_inertia / body_props arrays.

    Present only for dynamic bodies (is_dynamic=True).
    Static bodies have is_dynamic=False and all other fields at defaults.
    """
    is_dynamic: bool = False
    mass: float = 0.0                       # from dyn_inertia +0x04 (stored as 1/mass)
    density: float = 0.0                    # from dyn_inertia +0x08 (mass / collision_volume)
    inertia: Tuple[float, float, float] = (0.0, 0.0, 0.0)  # (Ixx, Iyy, Izz) from +0x20..+0x28
    body_props_raw: bytes = b""             # 16 bytes of body_props +0x10..+0x1F
    friction: float = 0.5                   # body_props +0x00 (truncated float16)
    restitution: float = 0.4               # body_props +0x04 (truncated float16)
    gravity_factor: float = 1.0            # body_props +0x48
    max_linear_velocity: float = 104.4     # body_props +0x50 (truncated float16)
    max_angular_velocity: float = 31.57    # body_props +0x54 (truncated float16)
    linear_damping: float = 0.1            # body_props +0x58 (truncated float16)
    angular_damping: float = 0.05          # body_props +0x5c (truncated float16)


@dataclass
class CollisionShape:
    """A single decoded collision shape from a Havok packfile.

    shape_type values:
      "compressed_mesh" — hknpCompressedMeshShapeData (triangle mesh)
      "polytope"        — hknpConvexPolytopeShape (convex hull)
      "sphere"          — hknpSphereShape (radius-based sphere)
      "capsule"         — hknpCapsuleShape (verts = [a, b] segment endpoints)
      "compound"        — hknpStaticCompoundShape or hknpDynamicCompoundShape container;
                          geometry in children, one per instance, compressed meshes included

    transform holds the body pose, or for a compound child its instance transform
    (rotation, translation and scale) from the packfile.
    Vertices are in local (untransformed) space; the caller applies transform.
    convex_radius is the Minkowski expansion radius (0.0 for non-polytope shapes).
    sphere_radius is set for shape_type="sphere" and "capsule" (Havok-space radius).
    physics holds mass/inertia/material data (None for shapes that haven't been parsed yet).
    """
    shape_type: str
    name: str
    transform: Optional[BodyTransform]      # None = identity
    verts: List[Vert3]                      # empty for compound and sphere; [a, b] for capsule
    faces: List[Face]                       # indices into verts; empty for compound, sphere and capsule
    convex_radius: float                    # 0.0 for compressed_mesh and compound
    children: List['CollisionShape']        # non-empty only for compound
    sphere_radius: float = 0.0             # Havok-space radius for sphere shapes
    physics: Optional[PhysicsProps] = None  # per-body physics data
    body_index: Optional[int] = None        # index into PSD body array
    material_hash: int = 0                  # low dword of hknpShape::m_userData: the BGS material hash (0 = none)
    face_materials: Optional[List[int]] = None  # compressed_mesh: BGS material hash per face (0 = none)
    dropped_children: List['DroppedChild'] = field(default_factory=list)  # compound: instances not decoded


def parse_body_transforms(
        data: bytes, data_start: int,
        fixups: Dict[int, int],
        gfixups: Dict[int, Tuple[int, int]],
        objects: List[Tuple[int, str]],
) -> Dict[int, BodyTransform]:
    """Parse hknpPhysicsSystemData to extract per-body transforms.

    Returns a mapping: shape_object_rel -> BodyTransform.

    Layout of hknpPhysicsSystemData:
      +0x40: hkArray<BodyCInfo>  (stride 0x60, pos at +0x30, quat at +0x40)
      +0x60: hkArray<ShapeEntry> (stride 0x30, shape pointer at +0x00/+0x08)
    Body N and ShapeEntry N are matched by index.
    """
    result: Dict[int, BodyTransform] = {}

    psd_list = [(rel, cls) for rel, cls in objects if "hknpPhysicsSystemData" in cls]
    if not psd_list:
        return result

    for psd_rel, _ in psd_list:
        psd_abs = data_start + psd_rel

        # Body array at +0x40 (stride 0x60, position at +0x30, quaternion at +0x40)
        body_count = u32(data, psd_abs + 0x40 + 8) & 0x3FFFFFFF
        body_arr_dst = fixups.get(psd_rel + 0x40)
        if body_arr_dst is None or body_count == 0:
            continue
        body_arr_abs = data_start + body_arr_dst

        BODY_STRIDE = 0x60
        BODY_POS_OFF = 0x30
        BODY_QUAT_OFF = 0x40

        for i in range(body_count):
            body_rel = body_arr_dst + i * BODY_STRIDE
            body_abs = body_arr_abs + i * BODY_STRIDE

            # Shape pointer at body+0x00 via global fixup
            gf = gfixups.get(body_rel + 0x00)
            if gf is None:
                continue
            shape_rel = gf[1]

            pos = (f32(data, body_abs + BODY_POS_OFF),
                   f32(data, body_abs + BODY_POS_OFF + 4),
                   f32(data, body_abs + BODY_POS_OFF + 8))
            q = vec4(data, body_abs + BODY_QUAT_OFF)
            rot = quat_to_matrix(q[0], q[1], q[2], q[3])
            bt = BodyTransform(position=pos, rotation=rot)
            result[shape_rel] = bt

            # Also map sub-objects (e.g. CompressedMeshShape -> ShapeData)
            for sub_off in range(0, 0x100, 8):
                sub_gf = gfixups.get(shape_rel + sub_off)
                if sub_gf is not None and sub_gf[1] != shape_rel:
                    result[sub_gf[1]] = bt

    return result


def parse_body_order(
        data: bytes, data_start: int,
        fixups: Dict[int, int],
        gfixups: Dict[int, Tuple[int, int]],
        objects: List[Tuple[int, str]],
) -> Dict[int, int]:
    """Return a mapping from shape-object relative offset to body index.

    Body N in the PSD BodyCInfo array points (via global fixup at body+0x00) to
    its shape object.  This function walks the bodies in order and records which
    object-relative offset belongs to each body index.  For shapes that have
    sub-objects (e.g. CompressedMeshShape → CompressedMeshShapeData), the
    sub-object offsets are also mapped to the same body index.
    """
    result: Dict[int, int] = {}

    psd_list = [(rel, cls) for rel, cls in objects if "hknpPhysicsSystemData" in cls]
    if not psd_list:
        return result

    for psd_rel, _ in psd_list:
        psd_abs = data_start + psd_rel

        body_count = u32(data, psd_abs + 0x40 + 8) & 0x3FFFFFFF
        body_arr_dst = fixups.get(psd_rel + 0x40)
        if body_arr_dst is None or body_count == 0:
            continue

        BODY_STRIDE = 0x60

        for i in range(body_count):
            body_rel = body_arr_dst + i * BODY_STRIDE

            gf = gfixups.get(body_rel + 0x00)
            if gf is None:
                continue
            shape_rel = gf[1]
            result[shape_rel] = i

            # Also map sub-objects (e.g. CompressedMeshShape -> ShapeData)
            for sub_off in range(0, 0x100, 8):
                sub_gf = gfixups.get(shape_rel + sub_off)
                if sub_gf is not None and sub_gf[1] != shape_rel:
                    result[sub_gf[1]] = i

    return result


def parse_physics_props(
        data: bytes, data_start: int,
        fixups: Dict[int, int],
        objects: List[Tuple[int, str]],
) -> Optional[PhysicsProps]:
    """Parse physics properties (mass, inertia, density, material) from PSD arrays.

    Returns a single PhysicsProps for the first hknpPhysicsSystemData found,
    or None if no PSD exists.
    """
    psd_list = [(rel, cls) for rel, cls in objects if "hknpPhysicsSystemData" in cls]
    if not psd_list:
        return None

    psd_rel = psd_list[0][0]
    psd_abs = data_start + psd_rel

    # body_props at PSD+0x10
    bp_dst = fixups.get(psd_rel + 0x10)
    body_props_raw = b"\x00" * 16
    # Base offset for BodyCInfo fields (bp_abs + 0x10 is where the 16-byte
    # body_props_raw starts; all decoded field offsets are relative to this).
    bp_base = 0
    if bp_dst is not None:
        bp_abs = data_start + bp_dst
        bp_base = bp_abs + 0x10
        body_props_raw = bytes(data[bp_base : bp_base + 0x10])

    # Decode physics fields from BodyCInfo region
    friction = 0.5
    restitution = 0.4
    gravity_factor = 1.0
    max_linear_velocity = 104.4
    max_angular_velocity = 31.57
    linear_damping = 0.1
    angular_damping = 0.05
    if bp_base and bp_base + 0x60 <= len(data):
        friction = trunc_f16_decode(data, bp_base + 0x02)
        restitution = trunc_f16_decode(data, bp_base + 0x06)
        # Fields at +0x48 onward are in the dyn_motion array (next structure
        # after body_props). Offsets from bp_base account for body_props size.
        gravity_factor = f32(data, bp_base + 0x48)
        max_linear_velocity = f32(data, bp_base + 0x50)
        max_angular_velocity = f32(data, bp_base + 0x54)
        linear_damping = f32(data, bp_base + 0x58)
        angular_damping = f32(data, bp_base + 0x5c)

    # Check for dynamic arrays (dyn_motion at +0x20, dyn_inertia at +0x30)
    has_dyn = fixups.get(psd_rel + 0x20) is not None
    if not has_dyn:
        return PhysicsProps(
            is_dynamic=False,
            body_props_raw=body_props_raw,
            friction=friction,
            restitution=restitution,
            gravity_factor=gravity_factor,
            max_linear_velocity=max_linear_velocity,
            max_angular_velocity=max_angular_velocity,
            linear_damping=linear_damping,
            angular_damping=angular_damping,
        )

    # dyn_inertia at PSD+0x30
    di_dst = fixups.get(psd_rel + 0x30)
    if di_dst is None:
        return PhysicsProps(is_dynamic=True, body_props_raw=body_props_raw,
                            friction=friction, restitution=restitution,
                            gravity_factor=gravity_factor,
                            max_linear_velocity=max_linear_velocity,
                            max_angular_velocity=max_angular_velocity,
                            linear_damping=linear_damping,
                            angular_damping=angular_damping)

    di_abs = data_start + di_dst
    inv_mass = f32(data, di_abs + 0x04)
    mass = 1.0 / inv_mass if inv_mass != 0 else 0.0
    density = f32(data, di_abs + 0x08)
    ixx = f32(data, di_abs + 0x20)
    iyy = f32(data, di_abs + 0x24)
    izz = f32(data, di_abs + 0x28)

    return PhysicsProps(
        is_dynamic=True,
        mass=mass,
        density=density,
        inertia=(ixx, iyy, izz),
        body_props_raw=body_props_raw,
        friction=friction,
        restitution=restitution,
        gravity_factor=gravity_factor,
        max_linear_velocity=max_linear_velocity,
        max_angular_velocity=max_angular_velocity,
        linear_damping=linear_damping,
        angular_damping=angular_damping,
    )


# ── hkArray read helpers ─────────────────────────────────────────────────────

def hkarray_abs(fixups: Dict[int, int], data_start: int, obj_rel: int, field_off: int) -> Optional[int]:
    """Resolve hkArray pointer via local fixup -> absolute file offset."""
    dst = fixups.get(obj_rel + field_off)
    return (data_start + dst) if dst is not None else None


def hkarray_size(data: bytes, obj_abs: int, field_off: int) -> int:
    """Read hkArray size (lower 30 bits of the size/capFlags field)."""
    return u32(data, obj_abs + field_off + 8) & 0x3FFFFFFF


# ── mesh extraction ──────────────────────────────────────────────────────────


def decode_vertices(data: bytes, buf_abs: int, count: int,
                    base: Tuple[float, float, float],
                    scale: Tuple[float, float, float]) -> List[Vert3]:
    """Decode count packed 11-11-10 vertices."""
    verts: List[Vert3] = []
    bx, by, bz = base
    sx, sy, sz = scale
    for i in range(count):
        off = buf_abs + i * 4
        if off + 4 > len(data):
            break
        v = u32(data, off)
        qx, qy, qz = unpack_vertex(v)
        verts.append((bx + qx * sx, by + qy * sy, bz + qz * sz))
    return verts


def decode_quads_u8(data: bytes, buf_abs: int, count: int,
                    num_local: int) -> Tuple[List[Tri], List[int]]:
    """Decode quads with u8 indices: the triangles and, per triangle, the index of its quad."""
    tris: List[Tri] = []
    quad_of_tri: List[int] = []
    for i in range(count):
        off = buf_abs + i * 4
        if off + 4 > len(data):
            break
        a, b, c, d = data[off], data[off + 1], data[off + 2], data[off + 3]
        if max(a, b, c, d) >= num_local:
            continue
        tris.append((a, b, c))
        quad_of_tri.append(i)
        if c != d:
            tris.append((a, c, d))
            quad_of_tri.append(i)
    return tris, quad_of_tri


# ── section struct parsing ───────────────────────────────────────────────────

SECTION_STRIDE = 0x60  # known stride for hknpCompressedMeshShapeData::Section

# Field offsets within Section struct
SEC_AABB_MIN       = 0x10
SEC_AABB_MAX       = 0x20
SEC_BASE           = 0x30
SEC_SCALE_X        = 0x3C
SEC_SCALE_Y        = 0x40
SEC_SCALE_Z        = 0x44
SEC_FIRST_VERTEX   = 0x48
SEC_VERT_PACKED    = 0x4C   # packed: (firstShidxEntry << 8) | numPackedVertices
SEC_QUAD_PACKED    = 0x50   # packed: (firstQuad << 8) | numQuads
SEC_RUN_PACKED     = 0x54   # packed: (firstPrimitiveRun << 8) | numPrimitiveRuns
SEC_UNK58          = 0x58
SEC_UNK5C          = 0x5C


def read_sections(data: bytes, sections_abs: int, count: int,
                  total_verts: int, total_quads: int,
                  total_shared: int, total_shidx: int) -> List[dict]:
    """Read all Section structs and compute derived counts.

    Packed fields at +0x4C, +0x50 always use the convention:
      low byte   = this section's count
      upper bytes = first-index (cumulative offset from preceding sections)
    This holds regardless of whether totals exceed 255.

    The per-section shared vertex count is determined by the shidx slice:
      this section's firstShidx .. next section's firstShidx
    (or total_shidx for the last section).
    """
    raw: List[dict] = []
    for i in range(count):
        o = sections_abs + i * SECTION_STRIDE

        # +0x4C: packed vertexInfo — low byte = numPackedVertices, upper = firstShidxEntry
        vert_raw = u32(data, o + SEC_VERT_PACKED)
        num_packed  = vert_raw & 0xFF
        first_shidx = (vert_raw >> 8) & 0xFFFFFF

        # +0x50: packed quadInfo — low byte = numQuads, upper = firstQuad
        quad_raw = u32(data, o + SEC_QUAD_PACKED)
        num_quads  = quad_raw & 0xFF
        first_quad = (quad_raw >> 8) & 0xFFFFFF

        # +0x54: packed run info: low byte = number of primitive runs, upper = first run
        run_raw = u32(data, o + SEC_RUN_PACKED)

        raw.append({
            "first_run":    (run_raw >> 8) & 0xFFFFFF,
            "num_runs":     run_raw & 0xFF,
            "base":         vec3(data, o + SEC_BASE),
            "scale":        (f32(data, o + SEC_SCALE_X),
                             f32(data, o + SEC_SCALE_Y),
                             f32(data, o + SEC_SCALE_Z)),
            "first_vertex": u32(data, o + SEC_FIRST_VERTEX),
            "num_quads":    num_quads,
            "first_quad":   first_quad,
            "first_shared": first_shidx,
        })

    # Compute num_vertices from firstVertex differences (always reliable).
    # Compute num_shared from firstShidx differences.
    sections: List[dict] = []
    for i, s in enumerate(raw):
        next_fv = raw[i + 1]["first_vertex"] if i + 1 < count else total_verts
        s["num_vertices"] = next_fv - s["first_vertex"]

        next_shidx = raw[i + 1]["first_shared"] if i + 1 < count else total_shidx
        s["num_shared"] = next_shidx - s["first_shared"]

        sections.append(s)

    return sections


# ── OBJ writer ───────────────────────────────────────────────────────────────

def write_obj(path: str, shapes: List[CollisionShape]) -> None:
    def _flat(ss: List[CollisionShape]) -> List[CollisionShape]:
        out: List[CollisionShape] = []
        for s in ss:
            if s.shape_type == "compound":
                out.extend(_flat(s.children))
            elif s.verts:
                out.append(s)
        return out

    flat = _flat(shapes)
    total_v = sum(len(s.verts) for s in flat)
    total_f = sum(len(s.faces) for s in flat)
    with open(path, "w", encoding="utf-8") as f:
        f.write("# bhkPhysicsSystem collision mesh\n")
        f.write(f"# verts={total_v} faces={total_f}\n\n")
        vert_base = 1
        for s in flat:
            f.write(f"\no {s.name}\ng {s.name}\n")
            for x, y, z in s.verts:
                f.write(f"v {x:.6f} {z:.6f} {-y:.6f}\n")
            for face in s.faces:
                f.write("f " + " ".join(str(i + vert_base) for i in face) + "\n")
            vert_base += len(s.verts)


# ── material hash ────────────────────────────────────────────────────────────

# hknpShape::m_userData holds the BGS material hash (CRC-32 of the lower-cased MATT name) for convex, capsule, sphere and compound shapes only. A compressed
# mesh keeps a constant there; its materials live in hknpBSMaterialProperties.
SHAPE_USER_DATA = 0x18

# hknpCompressedMeshShape: the hkRefCountedProperties pointer, and the hknpCompressedMeshShapeData pointer.
MESH_SHAPE_PROPERTIES = 0x20
MESH_SHAPE_DATA = 0x60
# hkRefCountedProperties: hkArray of 16-byte entries {object pointer, u16 key, u16 flags, u32 padding}.
PROPERTIES_ENTRIES = 0x00
PROPERTIES_ENTRY_STRIDE = 0x10
# hknpBSMaterialProperties: hkArray of 24-byte entries {16 zero bytes, u32 flags, u32 material hash}.
BS_MATERIAL_ENTRIES = 0x10
BS_MATERIAL_ENTRY_STRIDE = 0x18
BS_MATERIAL_ENTRY_HASH = 0x14
# hknpCompressedMeshShapeData: hkArray<u32> of primitive runs, bits 0-15 material index, 16-23 first quad
# within the section, 24-31 quad count.
MESH_DATA_PRIMITIVE_RUNS = 0xA0
BS_MATERIAL_PROPERTIES_CLASS = "hknpBSMaterialProperties"


def shape_material_hash(data: bytes, shape_abs: int) -> int:
    return u32(data, shape_abs + SHAPE_USER_DATA)


def compressed_mesh_material_table(data: bytes, data_start: int,
                                   fixups: Dict[int, int],
                                   gfixups: Dict[int, Tuple[int, int]],
                                   objects: List[Tuple[int, str]], mesh_data_rel: int) -> Optional[List[int]]:
    """Material hash per material index of the hknpCompressedMeshShape that owns the
    hknpCompressedMeshShapeData at `mesh_data_rel`; None when the shape has no hknpBSMaterialProperties."""
    classes = dict(objects)
    for rel, class_name in objects:
        if "CompressedMeshShape" not in class_name or "Data" in class_name:
            continue
        owned = gfixups.get(rel + MESH_SHAPE_DATA)
        if owned is None or owned[1] != mesh_data_rel:
            continue
        properties = gfixups.get(rel + MESH_SHAPE_PROPERTIES)
        if properties is None:
            return None
        entries_abs = hkarray_abs(fixups, data_start, properties[1], PROPERTIES_ENTRIES)
        entry_count = hkarray_size(data, data_start + properties[1], PROPERTIES_ENTRIES)
        if entries_abs is None:
            return None
        for i in range(entry_count):
            entry_rel = entries_abs - data_start + i * PROPERTIES_ENTRY_STRIDE
            target = gfixups.get(entry_rel)
            if target is not None and classes.get(target[1]) == BS_MATERIAL_PROPERTIES_CLASS:
                return _material_hashes(data, data_start, fixups, target[1])
    return None


def _material_hashes(data: bytes, data_start: int, fixups: Dict[int, int], properties_rel: int) -> List[int]:
    table_abs = hkarray_abs(fixups, data_start, properties_rel, BS_MATERIAL_ENTRIES)
    count = hkarray_size(data, data_start + properties_rel, BS_MATERIAL_ENTRIES)
    if table_abs is None:
        return []
    return [u32(data, table_abs + i * BS_MATERIAL_ENTRY_STRIDE + BS_MATERIAL_ENTRY_HASH) for i in range(count)]


def expand_primitive_runs(runs: List[int], num_quads: int) -> List[int]:
    """Material index per quad of one section from its run-length encoded primitive runs.

    Raises ValueError when the runs do not tile the section's quads exactly."""
    indices: List[int] = []
    for run in runs:
        material_index = run & 0xFFFF
        first_quad = (run >> 16) & 0xFF
        quad_count = run >> 24
        if first_quad != len(indices):
            raise ValueError(f"primitive run starts at quad {first_quad}, expected {len(indices)}")
        indices.extend([material_index] * quad_count)
    if len(indices) != num_quads:
        raise ValueError(f"primitive runs cover {len(indices)} quads, the section has {num_quads}")
    return indices


def section_quad_materials(data: bytes, runs_abs: Optional[int], total_runs: int, section: dict,
                           table: Optional[List[int]]) -> Optional[List[int]]:
    """Material hash per quad of `section`; None when the shape has no material table. Raises
    ValueError for a run that cannot be read or a material index outside the table."""
    if table is None:
        return None
    first_run, num_runs = section["first_run"], section["num_runs"]
    if runs_abs is None or first_run + num_runs > total_runs:
        raise ValueError("primitive runs lie outside the run array")
    runs = [u32(data, runs_abs + 4 * (first_run + k)) for k in range(num_runs)]
    indices = expand_primitive_runs(runs, section["num_quads"])
    for index in indices:
        if index >= len(table):
            raise ValueError(f"material index {index} outside the {len(table)} material entries")
    return [table[index] for index in indices]


# ── convex polytope extraction ───────────────────────────────────────────────

def parse_convex_polytope(data: bytes, shape_abs: int) -> Optional[Tuple[List[Vert3], List[Face], float]]:
    """Parse an hknpConvexPolytopeShape and return (vertices, faces, convex_radius).

    Layout (hk_2014.1.0, all offsets relative to shape_abs):
      +0x14: float convexRadius  — Minkowski expansion radius; returned to caller
      +0x30: [u16 numVertices, u16 verticesOffset]   base = +0x30
      +0x40: [u16 numFaces,    u16 planesOffset]     base = +0x40
      +0x44: [u16 numPlanes,   u16 facesOffset]      base = +0x44
      +0x48: [u16 numFVI,      u16 fviOffset]        base = +0x48

    The returned vertices are the raw inner hull vertices (not Minkowski-expanded).
    The caller is responsible for applying convex_radius (e.g. via Blender modifiers).
    """
    if shape_abs + 0x50 > len(data):
        return None

    num_verts   = u16(data, shape_abs + 0x30)
    vert_offset = u16(data, shape_abs + 0x32)
    num_planes  = u16(data, shape_abs + 0x44)
    faces_off   = u16(data, shape_abs + 0x46)
    num_fvi     = u16(data, shape_abs + 0x48)
    fvi_off     = u16(data, shape_abs + 0x4A)

    if num_verts == 0 or num_planes == 0:
        return None

    vert_start  = shape_abs + 0x30 + vert_offset
    faces_start = shape_abs + 0x44 + faces_off
    fvi_start   = shape_abs + 0x48 + fvi_off

    # Read inner vertices (vec4 each, w component ignored)
    inner_verts: List[Vert3] = []
    for i in range(num_verts):
        vo = vert_start + i * 16
        if vo + 16 > len(data):
            return None
        v = vec4(data, vo)
        inner_verts.append((v[0], v[1], v[2]))

    if fvi_start + num_fvi > len(data):
        return None

    # Read face records (polygon winding per face)
    face_polys: List[List[int]] = []
    for fi in range(num_planes):
        fo = faces_start + fi * 4
        if fo + 4 > len(data):
            break
        first = u16(data, fo)
        cnt = u8(data, fo + 2)
        if cnt < 3 or first + cnt > num_fvi:
            face_polys.append([])
            continue
        poly: List[int] = []
        ok = True
        for k in range(cnt):
            idx = u8(data, fvi_start + first + k)
            if idx >= num_verts:
                ok = False
                break
            poly.append(idx)
        face_polys.append(poly if ok and len(set(poly)) >= 3 else [])

    # Read convexRadius — stored per-shape at +0x14
    convex_radius = f32(data, shape_abs + 0x14) if shape_abs + 0x18 <= len(data) else 0.0

    # Emit the raw inner polytope faces (no Minkowski expansion).
    # convex_radius is returned to the caller for application at a higher level.
    verts = list(inner_verts)
    tris: List[Face] = []
    tri_set: set = set()

    def add_tri(a: int, b: int, c: int) -> None:
        if a == b or b == c or a == c:
            return
        key = tuple(sorted((a, b, c)))
        if key not in tri_set:
            tri_set.add(key)
            tris.append((a, b, c))

    for poly in face_polys:
        for k in range(1, len(poly) - 1):
            add_tri(poly[0], poly[k], poly[k + 1])

    if not tris:
        return None
    return (verts, tris, convex_radius)



CONVEX_SHAPE_RADIUS = 0x14
CAPSULE_ENDPOINT_A = 0x50
CAPSULE_ENDPOINT_B = 0x60
CAPSULE_ENDPOINT_W = 1.0
CAPSULE_ENDPOINT_W_TOLERANCE = 1e-3


def parse_capsule(data: bytes, shape_abs: int) -> Tuple[Vert3, Vert3, float]:
    """Parse an hknpCapsuleShape into (endpoint a, endpoint b, radius), shape-local metres.

    The first two vertices of the convex vertex array are the segment endpoints (w == 1),
    the radius is the convex radius shared with hknpSphereShape. Raises ValueError for a
    layout that does not match."""
    a = vec4(data, shape_abs + CAPSULE_ENDPOINT_A)
    b = vec4(data, shape_abs + CAPSULE_ENDPOINT_B)
    radius = f32(data, shape_abs + CONVEX_SHAPE_RADIUS)
    for endpoint in (a, b):
        if abs(endpoint[3] - CAPSULE_ENDPOINT_W) > CAPSULE_ENDPOINT_W_TOLERANCE:
            raise ValueError("capsule endpoint vertices are not where expected")
    if not (math.isfinite(radius) and radius > 0.0
            and all(math.isfinite(c) for c in a[:3] + b[:3])):
        raise ValueError(f"capsule has invalid geometry (radius {radius})")
    return a[:3], b[:3], radius


def _parse_leaf_shape(data: bytes, shape_abs: int, class_name: str, name: str,
                      transform: Optional[BodyTransform],
                      body_index: Optional[int] = None) -> Optional[CollisionShape]:
    """CollisionShape for one leaf shape object (polytope, capsule or sphere), or None
    for another class or an empty polytope."""
    if "ConvexPolytopeShape" in class_name:
        parsed = parse_convex_polytope(data, shape_abs)
        if parsed is None:
            return None
        verts, faces, convex_radius = parsed
        return CollisionShape(shape_type="polytope", name=name, transform=transform,
                              verts=verts, faces=faces, convex_radius=convex_radius,
                              children=[], body_index=body_index,
                              material_hash=shape_material_hash(data, shape_abs))
    if "CapsuleShape" in class_name:
        a, b, radius = parse_capsule(data, shape_abs)
        return CollisionShape(shape_type="capsule", name=name, transform=transform,
                              verts=[a, b], faces=[], convex_radius=0.0, children=[],
                              sphere_radius=radius, body_index=body_index,
                              material_hash=shape_material_hash(data, shape_abs))
    if "SphereShape" in class_name:
        return CollisionShape(shape_type="sphere", name=name, transform=transform,
                              verts=[], faces=[], convex_radius=0.0, children=[],
                              sphere_radius=f32(data, shape_abs + CONVEX_SHAPE_RADIUS),
                              body_index=body_index,
                              material_hash=shape_material_hash(data, shape_abs))
    return None


def parse_compressed_mesh_data(
        data: bytes, data_start: int,
        fixups: Dict[int, int],
        gfixups: Dict[int, Tuple[int, int]],
        objects: List[Tuple[int, str]],
        obj_rel: int,
) -> Optional[Tuple[List[Vert3], List[Face], Optional[List[int]]]]:
    """(vertices, faces, BGS material hash per face or None without a material table) of one
    hknpCompressedMeshShapeData, local space; None when it holds no triangles."""
    obj_abs = data_start + obj_rel
    sections_abs   = hkarray_abs(fixups, data_start, obj_rel, 0x50)
    sections_count = hkarray_size(data, obj_abs, 0x50)
    quads_abs      = hkarray_abs(fixups, data_start, obj_rel, 0x60)
    total_quads    = hkarray_size(data, obj_abs, 0x60)
    shidx_abs      = hkarray_abs(fixups, data_start, obj_rel, 0x70)
    total_shidx    = hkarray_size(data, obj_abs, 0x70)
    verts_abs      = hkarray_abs(fixups, data_start, obj_rel, 0x80)
    total_verts    = hkarray_size(data, obj_abs, 0x80)
    shared_abs     = hkarray_abs(fixups, data_start, obj_rel, 0x90)
    total_shared   = hkarray_size(data, obj_abs, 0x90)

    runs_abs       = hkarray_abs(fixups, data_start, obj_rel, MESH_DATA_PRIMITIVE_RUNS)
    total_runs     = hkarray_size(data, obj_abs, MESH_DATA_PRIMITIVE_RUNS)
    material_table = compressed_mesh_material_table(data, data_start, fixups, gfixups, objects, obj_rel)

    obj_bb_min = vec3(data, obj_abs + 0x20)
    obj_bb_max = vec3(data, obj_abs + 0x30)

    if sections_abs is None or sections_count == 0:
        return None
    if verts_abs is None or quads_abs is None:
        return None
    if total_verts == 0 or total_quads == 0:
        return None

    quad_stride = 4

    secs = read_sections(data, sections_abs, sections_count,
                         total_verts, total_quads, total_shared, total_shidx)

    global_large: Optional[List[Vert3]] = None
    shape_verts: List[Vert3] = []
    shape_faces: List[Face] = []
    face_materials: List[int] = []

    for sec in secs:
        first_v   = sec["first_vertex"]
        num_v     = sec["num_vertices"]
        num_q     = sec["num_quads"]
        first_q   = sec["first_quad"]
        first_sh  = sec["first_shared"]
        num_sh    = sec["num_shared"]

        if num_q == 0:
            continue
        if num_v == 0 and num_sh == 0:
            continue

        v_buf = verts_abs + first_v * 4
        local_verts = decode_vertices(data, v_buf, num_v,
                                      sec["base"], sec["scale"])

        shared_verts: List[Vert3] = []
        if shared_abs is not None and num_sh > 0:
            if global_large is None:
                global_large = decode_large_vertices(data, shared_abs, total_shared, obj_bb_min, obj_bb_max)

            if shidx_abs is not None and total_shidx > 0:
                for k in range(num_sh):
                    map_off = shidx_abs + (first_sh + k) * 2
                    if map_off + 2 <= len(data):
                        gi = u16(data, map_off)
                        if gi < len(global_large):
                            shared_verts.append(global_large[gi])
                        else:
                            shared_verts.append((0.0, 0.0, 0.0))
                    else:
                        shared_verts.append((0.0, 0.0, 0.0))
            else:
                for k in range(num_sh):
                    if first_sh + k < len(global_large):
                        shared_verts.append(global_large[first_sh + k])
                    else:
                        shared_verts.append((0.0, 0.0, 0.0))

        idx_limit = len(local_verts) + len(shared_verts)
        q_buf = quads_abs + first_q * quad_stride

        tris, quad_of_tri = decode_quads_u8(data, q_buf, num_q, idx_limit)
        quad_materials = section_quad_materials(data, runs_abs, total_runs, sec, material_table)
        if quad_materials is not None:
            face_materials.extend(quad_materials[q] for q in quad_of_tri)

        # Face indices are relative to this shape's local vertex list
        base_idx = len(shape_verts)
        shape_verts.extend(local_verts + shared_verts)
        shape_faces.extend((a + base_idx, b + base_idx, c + base_idx)
                           for a, b, c in tris)

    if not (shape_verts and shape_faces):
        return None
    return shape_verts, shape_faces, face_materials if material_table is not None else None


COMPOUND_CLASSES = ("hknpStaticCompoundShape", "hknpDynamicCompoundShape")
COMPOUND_INSTANCES = 0x60
INSTANCE_STRIDE = 0x80
INSTANCE_TRANSLATION = 0x30
INSTANCE_SCALE = 0x40
INSTANCE_SHAPE = 0x50
COMPRESSED_MESH_DATA = 0x60
LEAF_CLASS_MARKERS = ("ConvexPolytopeShape", "CapsuleShape", "SphereShape")


@dataclass
class CompoundInstance:
    """One instance of a compound shape: its index in the instance array, its transform and its child shape."""
    index: int
    transform: BodyTransform
    shape_rel: int


@dataclass
class DroppedChild:
    """A compound instance whose child is not decoded: the instance index, the child's class ("" when the
    instance names no child) and why."""
    index: int
    class_name: str
    reason: str


def walk_compound(
        data: bytes, data_start: int,
        fixups: Dict[int, int],
        gfixups: Dict[int, Tuple[int, int]],
        obj_map: Dict[int, str],
        comp_rel: int,
) -> Tuple[List[CompoundInstance], List[DroppedChild]]:
    """The instances of a compound shape, and those that are malformed: an instance beyond the end of the
    packfile ends the walk, one without a child shape or with a non-finite transform is skipped alone.

    An instance is 0x80 bytes: three rotation columns at +0x00, the translation at +0x30 (its w is
    not part of it), the per-axis scale at +0x40 and the child shape at +0x50, through a global fixup."""
    instances: List[CompoundInstance] = []
    dropped: List[DroppedChild] = []
    inst_arr_ptr = fixups.get(comp_rel + COMPOUND_INSTANCES)
    if inst_arr_ptr is None:
        return instances, dropped
    inst_count = u32(data, data_start + comp_rel + COMPOUND_INSTANCES + 8) & 0x3FFFFFFF
    for i in range(inst_count):
        inst_rel = inst_arr_ptr + i * INSTANCE_STRIDE
        inst_abs = data_start + inst_rel
        if inst_abs + INSTANCE_STRIDE > len(data):
            dropped.append(DroppedChild(
                i, "", f"the instances from index {i} on lie beyond the end of the packfile ({inst_count} declared)"))
            break
        gf = gfixups.get(inst_rel + INSTANCE_SHAPE)
        if gf is None:
            dropped.append(DroppedChild(i, "", "the instance names no child shape"))
            continue
        class_name = obj_map.get(gf[1], "")
        r0 = vec4(data, inst_abs + 0x00)
        r1 = vec4(data, inst_abs + 0x10)
        r2 = vec4(data, inst_abs + 0x20)
        # Havok stores the rotation as three column vectors (hkRotation column-major).
        # Transpose to row-major so standard M*v multiplication works correctly.
        rot: Mat3 = ((r0[0], r1[0], r2[0]),
                     (r0[1], r1[1], r2[1]),
                     (r0[2], r1[2], r2[2]))
        trans = vec4(data, inst_abs + INSTANCE_TRANSLATION)[:3]
        scale = vec4(data, inst_abs + INSTANCE_SCALE)[:3]
        if not all(math.isfinite(c) for c in r0[:3] + r1[:3] + r2[:3] + trans + scale):
            dropped.append(DroppedChild(i, class_name, "the instance transform is not finite"))
            continue
        instances.append(CompoundInstance(i, BodyTransform(position=trans, rotation=rot, scale=scale), gf[1]))
    return instances, dropped


CompoundWalks = Dict[int, Tuple[List[CompoundInstance], List[DroppedChild]]]


def walk_compounds(
        data: bytes, data_start: int,
        fixups: Dict[int, int],
        gfixups: Dict[int, Tuple[int, int]],
        objects: List[Tuple[int, str]],
) -> CompoundWalks:
    """walk_compound of every compound shape, by compound offset in object order."""
    obj_map = dict(objects)
    return {rel: walk_compound(data, data_start, fixups, gfixups, obj_map, rel)
            for rel, cls in objects if cls in COMPOUND_CLASSES}


def compound_child_rels(gfixups: Dict[int, Tuple[int, int]], objects: List[Tuple[int, str]],
                        walks: CompoundWalks) -> set:
    """Offsets of the objects reached through a compound instance: every child shape and, for a
    compressed mesh child, its mesh data. These are never top-level shapes."""
    obj_map = dict(objects)
    rels: set = set()
    for instances, _ in walks.values():
        for instance in instances:
            rels.add(instance.shape_rel)
            if "CompressedMeshShape" in obj_map.get(instance.shape_rel, ""):
                data_gf = gfixups.get(instance.shape_rel + COMPRESSED_MESH_DATA)
                if data_gf is not None:
                    rels.add(data_gf[1])
    return rels


def _compressed_mesh_child(
        data: bytes, data_start: int,
        fixups: Dict[int, int],
        gfixups: Dict[int, Tuple[int, int]],
        objects: List[Tuple[int, str]],
        shape_rel: int, name: str, transform: BodyTransform,
        decoded_meshes: Dict[int, Optional[Tuple[List[Vert3], List[Face], Optional[List[int]]]]],
) -> Tuple[Optional[CollisionShape], str]:
    """The "compressed_mesh" child of one compound instance, or None and why there is none.
    Instances of the same mesh share its decoded geometry (`decoded_meshes`, by mesh data offset)."""
    data_gf = gfixups.get(shape_rel + COMPRESSED_MESH_DATA)
    if data_gf is None:
        return None, "the compressed mesh names no mesh data"
    mesh_rel = data_gf[1]
    if mesh_rel not in decoded_meshes:
        decoded_meshes[mesh_rel] = parse_compressed_mesh_data(data, data_start, fixups, gfixups, objects, mesh_rel)
    decoded = decoded_meshes[mesh_rel]
    if decoded is None:
        return None, "the mesh data holds no triangles"
    verts, faces, face_materials = decoded
    child = CollisionShape(shape_type="compressed_mesh", name=name, transform=transform,
                           verts=verts, faces=faces, convex_radius=0.0, children=[],
                           face_materials=face_materials)
    return child, ""


def extract_compound_polytopes(
        data: bytes, data_start: int,
        fixups: Dict[int, int],
        gfixups: Dict[int, Tuple[int, int]],
        objects: List[Tuple[int, str]],
        body_transforms: Dict[int, BodyTransform],
        walks: CompoundWalks,
        child_rels: set,
        body_order: Optional[Dict[int, int]] = None,
) -> List[CollisionShape]:
    """Extract compound shapes and the standalone convex polytope, capsule and sphere shapes.

    Returns a list of CollisionShape objects.  Each hknpStaticCompoundShape and
    hknpDynamicCompoundShape becomes a "compound" CollisionShape (no geometry) with one
    child per instance: a "compressed_mesh", "polytope", "capsule" or "sphere"
    CollisionShape carrying local-space geometry and its instance transform. `walks` are
    the compounds' instances (walk_compounds); a malformed instance, or a child of another
    class, is not decoded and is listed in the compound's dropped_children. Standalone
    shapes of the leaf classes (outside `child_rels`, compound_child_rels) are returned
    as top-level shapes.

    Transforms are NOT applied to vertices; they are stored on each shape so
    the caller (e.g. Blender) can set object location/rotation accordingly.
    """
    result: List[CollisionShape] = []

    obj_map = {rel: cls for rel, cls in objects}

    decoded_meshes: Dict[int, Optional[Tuple[List[Vert3], List[Face], Optional[List[int]]]]] = {}

    for comp_idx, (comp_rel, (instances, dropped)) in enumerate(walks.items()):
        comp_name = "Compound" if len(walks) == 1 else f"Compound_{comp_idx}"
        compound_shape = CollisionShape(
            shape_type="compound",
            name=comp_name,
            transform=body_transforms.get(comp_rel),
            verts=[],
            faces=[],
            convex_radius=0.0,
            children=[],
            body_index=body_order.get(comp_rel) if body_order else None,
            material_hash=shape_material_hash(data, data_start + comp_rel),
            dropped_children=list(dropped),
        )

        for instance in instances:
            class_name = obj_map.get(instance.shape_rel, "")
            name = f"Leaf_{instance.index}"
            if "CompressedMeshShape" in class_name:
                child, missing = _compressed_mesh_child(data, data_start, fixups, gfixups, objects,
                                                        instance.shape_rel, name, instance.transform, decoded_meshes)
            elif any(marker in class_name for marker in LEAF_CLASS_MARKERS):
                child = _parse_leaf_shape(data, data_start + instance.shape_rel, class_name, name, instance.transform)
                missing = "the child holds no geometry"
            else:
                child, missing = None, "its class is not decoded"
            if child is None:
                compound_shape.dropped_children.append(DroppedChild(instance.index, class_name, missing))
            else:
                compound_shape.children.append(child)

        if compound_shape.children or compound_shape.dropped_children:
            result.append(compound_shape)

    standalone = [(rel, cls) for rel, cls in objects if rel not in child_rels]
    # Spheres follow every other standalone shape, matching the order sidecars always had.
    for sphere_pass in (False, True):
        for shape_rel, class_name in standalone:
            if ("SphereShape" in class_name) != sphere_pass:
                continue
            shape = _parse_leaf_shape(
                data, data_start + shape_rel, class_name,
                f"Standalone_{shape_rel:#x}", body_transforms.get(shape_rel),
                body_order.get(shape_rel) if body_order else None)
            if shape is not None:
                result.append(shape)

    return result


def _load_packfile(data: bytes):
    """(data_start, local fixups, global fixups, objects) of a packfile."""
    hdrs = parse_section_headers(data)
    if "__data__" not in hdrs or "__classnames__" not in hdrs:
        raise RuntimeError("Missing __data__ or __classnames__ section header.")
    data_hdr = hdrs["__data__"]
    return (data_hdr.abs_start,
            parse_local_fixups(data, data_hdr),
            parse_global_fixups(data, data_hdr),
            parse_virtual_fixups(data, data_hdr, hdrs["__classnames__"].abs_start))


# ── main extraction ──────────────────────────────────────────────────────────

def extract_bhk_physics_system(
        in_path: Optional[str] = None,
        out_path: Optional[str] = None,
        raw_data: Optional[bytes] = None,
) -> List[CollisionShape]:
    """Extract all collision geometry from a raw Havok packfile blob.

    Returns a list of CollisionShape objects.  Vertices are in local space;
    each shape carries its own transform (body or instance position/rotation)
    so the caller can apply it at the object level.

    Args:
        in_path:  Path to a raw packfile .bin (optional; use raw_data instead).
        out_path: If given, writes an OBJ file at this path.
        raw_data: Raw packfile bytes (preferred when called from pynifly).
    """
    if raw_data is not None:
        data = raw_data
    else:
        if in_path is None:
            raise RuntimeError("in_path or raw_data must be provided")
        data = open(in_path, "rb").read()

    # ── parse packfile ──
    data_start, fixups, gfixups, objects = _load_packfile(data)

    # ── parse body transforms, body order, and physics properties from PSD ──
    body_transforms = parse_body_transforms(data, data_start, fixups, gfixups, objects)
    body_order = parse_body_order(data, data_start, fixups, gfixups, objects)
    physics_props = parse_physics_props(data, data_start, fixups, objects)

    all_shapes: List[CollisionShape] = []

    # ── extract compressed mesh shapes; those of compound instances are compound children ──
    walks = walk_compounds(data, data_start, fixups, gfixups, objects)
    child_rels = compound_child_rels(gfixups, objects, walks)
    mesh_shapes = [(rel, cls) for rel, cls in objects
                   if "hknpCompressedMeshShapeData" in cls and rel not in child_rels]

    for shape_idx, (obj_rel, _) in enumerate(mesh_shapes):
        decoded = parse_compressed_mesh_data(data, data_start, fixups, gfixups, objects, obj_rel)
        if decoded is None:
            continue
        shape_verts, shape_faces, face_materials = decoded
        mesh_name = "CompressedMesh" if len(mesh_shapes) == 1 else f"CompressedMesh_{shape_idx}"
        all_shapes.append(CollisionShape(
            shape_type="compressed_mesh",
            name=mesh_name,
            transform=body_transforms.get(obj_rel),
            verts=shape_verts,
            faces=shape_faces,
            convex_radius=0.0,
            children=[],
            body_index=body_order.get(obj_rel),
            face_materials=face_materials,
        ))

    # ── extract convex polytope shapes ──
    all_shapes.extend(extract_compound_polytopes(
        data, data_start, fixups, gfixups, objects, body_transforms, walks, child_rels, body_order))

    if not all_shapes:
        shape_classes = sorted({cls for _, cls in objects
                                if cls.endswith("Shape") or cls.endswith("ShapeData")})
        raise RuntimeError(f"No geometry decoded (shape classes: {', '.join(shape_classes) or 'none'}).")

    # Sort shapes by body index so sequential assignment matches PSD body order.
    # Shapes without a body_index (shouldn't normally happen) go to the end.
    all_shapes.sort(key=lambda s: s.body_index if s.body_index is not None else 999999)

    # Attach physics properties to all top-level shapes
    if physics_props is not None:
        for s in all_shapes:
            s.physics = physics_props

    if out_path is not None:
        write_obj(out_path, all_shapes)

    return all_shapes


# ── ragdoll bodies and constraints ───────────────────────────────────────────

PSD_MOTION_PROPERTIES = 0x20
PSD_MOTION_CINFO = 0x30
PSD_BODY_CINFO = 0x40
PSD_CONSTRAINT_CINFO = 0x50

MOTION_PROPERTIES_STRIDE = 0x40
MOTION_PROPERTIES_LINEAR_DAMPING = 0x18
MOTION_PROPERTIES_ANGULAR_DAMPING = 0x1C
MOTION_CINFO_STRIDE = 0x70
MOTION_CINFO_INVERSE_MASS = 0x04
BODY_CINFO_STRIDE = 0x60
BODY_CINFO_MOTION_ID = 0x0C
BODY_CINFO_FILTER_INFO = 0x14          # hknpBodyCinfo::m_collisionFilterInfo
COLLISION_LAYER_MASK = 0x7F            # filter bits 0-6: Havok collision layer
RAGDOLL_PART_SHIFT = 8                 # filter bits 8-12: ragdoll part id
RAGDOLL_PART_MASK = 0x1F
CONSTRAINT_CINFO_STRIDE = 0x18
CONSTRAINT_CINFO_BODY_CHILD = 0x08
CONSTRAINT_CINFO_BODY_PARENT = 0x0C
WORLD_BODY_ID = 0x7FFFFFFF           # constraint partner "the world" (no body)

# The supported constraint classes share the frame layout (see "Constraint data objects" in
# fo4_havok_packfile_format.md): the child frame as three column vec4s followed by a
# translation vec4, then the same for the parent frame.
CONSTRAINT_FRAME_CHILD = 0x30
CONSTRAINT_FRAME_PARENT = 0x70
FRAME_TRANSLATION = 0x30

HINGE_CLASS = "hkpHingeConstraintData"
RAGDOLL_CLASS = "hkpRagdollConstraintData"
RAGDOLL_FRICTION = 0x128
RAGDOLL_TWIST = 0x138
RAGDOLL_CONE = 0x158
RAGDOLL_PLANE = 0x178
LIMITED_HINGE_CLASS = "hkpLimitedHingeConstraintData"
LIMITED_HINGE_FRICTION = 0xF0
LIMITED_HINGE_LIMITS = 0xFC

# Stock "no lower cone bound" marker found in the ragdoll cone atom's minimum.
CONE_UNBOUNDED_SENTINEL = -100.0
# A frame whose columns deviate from orthonormal by more than this is not a rotation.
FRAME_ORTHONORMAL_TOLERANCE = 1e-3


@dataclass
class BodyMotion:
    """Per-body dynamics from the motion arrays (Havok units). An anchor has no
    usable motion entry (or an infinite-mass one) and stays fixed."""
    anchor: bool
    mass: float = 0.0
    linear_damping: float = 0.0
    angular_damping: float = 0.0


@dataclass
class BodyConstraint:
    """A decoded constraint between two bodies of one physics system.

    The frames are in the owning body's node-local space (Havok metres); column 0
    of each frame rotation is the twist (ragdoll) or hinge (hinge, limited hinge) axis.
    Angles are radians. cone_min is None unless the data carries a real lower cone
    bound (the stock sentinel for "none" is not stored). A plain hinge has neither
    friction nor a range: both are None."""
    kind: str                                   # "ragdoll" | "limited_hinge" | "hinge"
    child: int
    parent: int
    frame_child: BodyTransform
    frame_parent: BodyTransform
    friction: Optional[float]
    twist: Optional[Tuple[float, float]] = None
    cone_max: Optional[float] = None
    cone_min: Optional[float] = None
    plane: Optional[Tuple[float, float]] = None
    hinge: Optional[Tuple[float, float]] = None


@dataclass
class PhysicsSystemBodies:
    motions: List[BodyMotion]
    shape_classes: List[str]                    # Havok class of each body's shape ("?" if none)
    constraints: List[BodyConstraint]
    problems: List[str]                         # skipped constraints, one message each


def _parse_body_motions(data: bytes, data_start: int, fixups: Dict[int, int],
                        psd_rel: int, body_count: int) -> List[BodyMotion]:
    psd_abs = data_start + psd_rel
    body_arr = hkarray_abs(fixups, data_start, psd_rel, PSD_BODY_CINFO)
    motion_arr = hkarray_abs(fixups, data_start, psd_rel, PSD_MOTION_CINFO)
    props_arr = hkarray_abs(fixups, data_start, psd_rel, PSD_MOTION_PROPERTIES)
    motion_count = hkarray_size(data, psd_abs, PSD_MOTION_CINFO)
    props_count = hkarray_size(data, psd_abs, PSD_MOTION_PROPERTIES)
    motions: List[BodyMotion] = []
    for i in range(body_count):
        motion_id = u32(data, body_arr + i * BODY_CINFO_STRIDE + BODY_CINFO_MOTION_ID)
        if motion_arr is None or motion_id >= motion_count:
            motions.append(BodyMotion(anchor=True))
            continue
        entry = motion_arr + motion_id * MOTION_CINFO_STRIDE
        inverse_mass = f32(data, entry + MOTION_CINFO_INVERSE_MASS)
        if inverse_mass <= 0.0 or not math.isfinite(inverse_mass):
            motions.append(BodyMotion(anchor=True))
            continue
        props_id = u16(data, entry)
        if props_arr is None or props_id >= props_count:
            raise ValueError(f"body {i}: motion properties id {props_id} out of range ({props_count})")
        props = props_arr + props_id * MOTION_PROPERTIES_STRIDE
        motions.append(BodyMotion(
            anchor=False,
            mass=1.0 / inverse_mass,
            linear_damping=f32(data, props + MOTION_PROPERTIES_LINEAR_DAMPING),
            angular_damping=f32(data, props + MOTION_PROPERTIES_ANGULAR_DAMPING),
        ))
    return motions


@dataclass
class BodyPhysics:
    """Per-body data of one physics system that water physics needs: the collision filter
    (layer and ragdoll part id) and the motion (mass, or anchor for a fixed body)."""
    filter_info: int
    motion: BodyMotion

    @property
    def layer(self) -> int:
        return self.filter_info & COLLISION_LAYER_MASK

    @property
    def part(self) -> int:
        return (self.filter_info >> RAGDOLL_PART_SHIFT) & RAGDOLL_PART_MASK


def parse_body_physics(data: bytes) -> List[BodyPhysics]:
    """One BodyPhysics per body of the first physics system of a Havok packfile, in body order
    (the same index as CollisionShape.body_index and PhysicsSystemBodies.motions). Empty when the
    packfile has no physics system or no bodies. Raises like parse_physics_system_bodies."""
    data_start, fixups, _, objects = _load_packfile(data)
    psd_list = [rel for rel, cls in objects if "hknpPhysicsSystemData" in cls]
    if not psd_list:
        return []
    psd_rel = psd_list[0]
    body_count = hkarray_size(data, data_start + psd_rel, PSD_BODY_CINFO)
    body_arr = hkarray_abs(fixups, data_start, psd_rel, PSD_BODY_CINFO)
    if body_arr is None or body_count == 0:
        return []
    motions = _parse_body_motions(data, data_start, fixups, psd_rel, body_count)
    return [BodyPhysics(u32(data, body_arr + i * BODY_CINFO_STRIDE + BODY_CINFO_FILTER_INFO), motions[i])
            for i in range(body_count)]


def _read_constraint_frame(data: bytes, base: int) -> BodyTransform:
    """Frame at `base`: three column vec4s then a translation vec4. Raises ValueError
    unless the columns form a proper rotation (orthonormal, determinant +1)."""
    cols = [vec4(data, base + 16 * k)[:3] for k in range(3)]
    for a in range(3):
        for b in range(a, 3):
            dot = sum(cols[a][k] * cols[b][k] for k in range(3))
            if abs(dot - (1.0 if a == b else 0.0)) > FRAME_ORTHONORMAL_TOLERANCE:
                raise ValueError("frame columns are not orthonormal")
    c0, c1, c2 = cols
    cross = (c0[1] * c1[2] - c0[2] * c1[1],
             c0[2] * c1[0] - c0[0] * c1[2],
             c0[0] * c1[1] - c0[1] * c1[0])
    if sum(cross[k] * c2[k] for k in range(3)) < 0.0:
        raise ValueError("frame is a reflection (determinant -1)")
    rotation: Mat3 = tuple(tuple(cols[j][i] for j in range(3)) for i in range(3))  # type: ignore
    return BodyTransform(position=vec3(data, base + FRAME_TRANSLATION), rotation=rotation)


def _read_constraint(data: bytes, class_name: str, obj_abs: int,
                     child: int, parent: int) -> BodyConstraint:
    frame_child = _read_constraint_frame(data, obj_abs + CONSTRAINT_FRAME_CHILD)
    frame_parent = _read_constraint_frame(data, obj_abs + CONSTRAINT_FRAME_PARENT)
    if class_name == RAGDOLL_CLASS:
        cone_min = f32(data, obj_abs + RAGDOLL_CONE)
        return BodyConstraint(
            kind="ragdoll", child=child, parent=parent,
            frame_child=frame_child, frame_parent=frame_parent,
            friction=f32(data, obj_abs + RAGDOLL_FRICTION),
            twist=(f32(data, obj_abs + RAGDOLL_TWIST), f32(data, obj_abs + RAGDOLL_TWIST + 4)),
            cone_max=f32(data, obj_abs + RAGDOLL_CONE + 4),
            cone_min=None if cone_min <= CONE_UNBOUNDED_SENTINEL else cone_min,
            plane=(f32(data, obj_abs + RAGDOLL_PLANE), f32(data, obj_abs + RAGDOLL_PLANE + 4)),
        )
    if class_name == HINGE_CLASS:
        return BodyConstraint(
            kind="hinge", child=child, parent=parent,
            frame_child=frame_child, frame_parent=frame_parent, friction=None,
        )
    return BodyConstraint(
        kind="limited_hinge", child=child, parent=parent,
        frame_child=frame_child, frame_parent=frame_parent,
        friction=f32(data, obj_abs + LIMITED_HINGE_FRICTION),
        hinge=(f32(data, obj_abs + LIMITED_HINGE_LIMITS), f32(data, obj_abs + LIMITED_HINGE_LIMITS + 4)),
    )


SUPPORTED_CONSTRAINT_CLASSES = (RAGDOLL_CLASS, LIMITED_HINGE_CLASS, HINGE_CLASS)
CONSTRAINT_CLASS_NAME_SUFFIX = "ConstraintData"


def packfile_names_constraint_class(data: bytes) -> bool:
    """Cheap pre-check on the raw packfile: the class-name table names a constraint data
    class, supported or not (every class name seen ends in ConstraintData). False means the
    packfile has no constraint for parse_physics_system_bodies to decode or to report."""
    return CONSTRAINT_CLASS_NAME_SUFFIX.encode("ascii") in data


def packfile_names_supported_constraint_class(data: bytes) -> bool:
    """The class-name table names a constraint class this reader converts. A system that names a
    constraint class but none of these is reported and left out of the ragdoll, without taking
    the NIF's other systems with it."""
    return any(name.encode("ascii") in data for name in SUPPORTED_CONSTRAINT_CLASSES)


def _count_phrase(count: int) -> str:
    return f"{count} constraint" + ("" if count == 1 else "s")


def parse_physics_system_bodies(data: bytes) -> Optional[PhysicsSystemBodies]:
    """Decode per-body motion and the constraint list of a Havok packfile.

    Returns None when the physics system has no constraints (not a ragdoll). Raises
    RuntimeError/ValueError/IndexError/struct.error on malformed packfile structure.
    A constraint that is unsupported or malformed on its own is skipped and reported in
    `problems`; the bodies and the remaining constraints are still returned. Unsupported
    and world-attached constraints are reported once per class with their count, so a
    system of hundreds of one class is one line and hides no other problem."""
    data_start, fixups, gfixups, objects = _load_packfile(data)
    psd_list = [rel for rel, cls in objects if "hknpPhysicsSystemData" in cls]
    if not psd_list:
        return None
    psd_rel = psd_list[0]
    psd_abs = data_start + psd_rel
    constraint_count = hkarray_size(data, psd_abs, PSD_CONSTRAINT_CINFO)
    constraint_arr_rel = fixups.get(psd_rel + PSD_CONSTRAINT_CINFO)
    if constraint_count == 0 or constraint_arr_rel is None:
        return None
    body_count = hkarray_size(data, psd_abs, PSD_BODY_CINFO)
    if fixups.get(psd_rel + PSD_BODY_CINFO) is None:
        raise ValueError("constraints present but no body array")

    class_of = dict(objects)
    problems: List[str] = []
    unsupported: Counter = Counter()
    world_attached: Counter = Counter()
    constraints: List[BodyConstraint] = []
    for i in range(constraint_count):
        entry_rel = constraint_arr_rel + i * CONSTRAINT_CINFO_STRIDE
        entry_abs = data_start + entry_rel
        gf = gfixups.get(entry_rel)
        class_name = class_of.get(gf[1], "?") if gf is not None else "?"
        if class_name not in SUPPORTED_CONSTRAINT_CLASSES:
            unsupported[class_name] += 1
            continue
        child = u32(data, entry_abs + CONSTRAINT_CINFO_BODY_CHILD)
        parent = u32(data, entry_abs + CONSTRAINT_CINFO_BODY_PARENT)
        if WORLD_BODY_ID in (child, parent):
            world_attached[class_name] += 1
            continue
        if child >= body_count or parent >= body_count:
            problems.append(f"constraint {i} ({class_name}): body index out of range "
                            f"({child}, {parent} of {body_count})")
            continue
        try:
            constraints.append(_read_constraint(data, class_name, data_start + gf[1], child, parent))
        except (ValueError, struct.error) as e:
            problems.append(f"constraint {i} ({class_name}): {e}")
    problems.extend(f"{_count_phrase(count)}: unsupported type {class_name}"
                    for class_name, count in unsupported.items())
    problems.extend(f"{_count_phrase(count)} ({class_name}): attached to the world, not representable"
                    for class_name, count in world_attached.items())
    body_arr_rel = fixups[psd_rel + PSD_BODY_CINFO]
    shape_classes = []
    for i in range(body_count):
        shape_gf = gfixups.get(body_arr_rel + i * BODY_CINFO_STRIDE)
        shape_classes.append(class_of.get(shape_gf[1], "?") if shape_gf is not None else "?")
    return PhysicsSystemBodies(
        motions=_parse_body_motions(data, data_start, fixups, psd_rel, body_count),
        shape_classes=shape_classes,
        constraints=constraints,
        problems=problems,
    )


# ── pynifly compatibility wrapper ────────────────────────────────────────────

def parse_bytes(data: bytes) -> List[CollisionShape]:
    """Parse a raw Havok packfile and return a list of CollisionShape objects.

    This is the primary entry point used by bhkPhysicsSystem.geometry in pynifly.
    Each shape carries local-space geometry and a transform (position/rotation)
    that the caller should apply at the object level.
    """
    return extract_bhk_physics_system(raw_data=data)


# ── NIF-level entry point ─────────────────────────────────────────────────────

HAVOK_MAGIC = bytes((0x57, 0xE0, 0xE0, 0x57, 0x10, 0xC0, 0xC0, 0x10))


def _read_len_u8_string(data: bytes, off: int) -> Tuple[str, int]:
    ln = u8(data, off)
    off += 1
    s = data[off:off + ln].decode("utf-8", errors="replace")
    off += ln
    if s.endswith("\x00"):
        s = s[:-1]
    return s, off


NINODE_TYPES = frozenset((
    "NiNode", "BSFadeNode", "BSLeafAnimNode", "BSTreeNode", "BSMultiBoundNode", "BSOrderedNode", "BSValueNode",
    "BSBlastNode", "BSDamageStage", "BSDebrisNode", "BSMasterParticleSystem", "NiBillboardNode", "NiSwitchNode",
    "NiLODNode", "NiSortAdjustNode", "BSRangeNode",
))


def _is_ninode_like(btype: str) -> bool:
    """NiNode and its FO4 subclasses share the NiAVObject prefix (name, extras, controller, flags,
    transform, collision object, children). Only blocks that really derive from NiNode qualify: names
    that merely end in "Node" are not necessarily nodes (BSFurnitureMarkerNode is extra data)."""
    return btype in NINODE_TYPES


def _ninode_name(block: bytes, strings: List[str]) -> Optional[str]:
    """NiObjectNET.Name is the first field of every NiNode-like block: an index into
    the header string table (0xFFFFFFFF = unnamed)."""
    index = u32(block, 0)
    return strings[index] if index < len(strings) else None


def _ninode_transform_offset(block: bytes) -> int:
    """Offset of NiAVObject.Translation: Name (4), NumExtraData (4), the extra data refs,
    Controller (4) and Flags (4) precede it, so it moves with the number of extra data refs."""
    extra_data_count = u32(block, 4)
    if extra_data_count > (len(block) - 0x10) // 4:
        raise RuntimeError(f"NiNode claims {extra_data_count} extra data refs in a block of {len(block)} bytes")
    return 0x10 + extra_data_count * 4


def _extract_ninode_transform(block: bytes, num_blocks: int) -> dict:
    t_off = _ninode_transform_offset(block)
    tx, ty, tz = f32(block, t_off + 0x00), f32(block, t_off + 0x04), f32(block, t_off + 0x08)
    rot: Mat3 = (
        (f32(block, t_off + 0x0C), f32(block, t_off + 0x10), f32(block, t_off + 0x14)),
        (f32(block, t_off + 0x18), f32(block, t_off + 0x1C), f32(block, t_off + 0x20)),
        (f32(block, t_off + 0x24), f32(block, t_off + 0x28), f32(block, t_off + 0x2C)),
    )
    scale = f32(block, t_off + 0x30)
    co = i32(block, t_off + 0x34)
    nchild = i32(block, t_off + 0x38) if t_off + 0x3C <= len(block) else 0
    children: List[int] = []
    cl_off = t_off + 0x3C
    if 0 <= nchild <= 4096 and cl_off + nchild * 4 <= len(block):
        for i in range(nchild):
            children.append(i32(block, cl_off + i * 4))
    return {"t": (tx, ty, tz), "r": rot, "s": scale if math.isfinite(scale) else 1.0, "co": co, "children": children}


def _parse_nif_blocks(nif_data: bytes) -> Tuple[List[dict], int]:
    nl = nif_data.find(b"\n")
    if nl < 0:
        raise RuntimeError("NIF header newline not found")
    off = nl + 1
    file_version = u32(nif_data, off)
    off += 4
    if file_version != 0x14020007:
        raise RuntimeError("Only FO4 NIF version 0x14020007 is supported")
    off += 1  # endian flag
    off += 4  # user version
    num_blocks = u32(nif_data, off)
    off += 4
    off += 4  # user version2
    for _ in range(4):
        _, off = _read_len_u8_string(nif_data, off)

    num_block_types = u16(nif_data, off)
    off += 2
    block_types: List[str] = []
    for _ in range(num_block_types):
        ln = u32(nif_data, off)
        off += 4
        block_types.append(nif_data[off:off + ln].decode("utf-8", errors="replace"))
        off += ln
    block_type_index = [u16(nif_data, off + i * 2) for i in range(num_blocks)]
    off += num_blocks * 2
    block_sizes = [u32(nif_data, off + i * 4) for i in range(num_blocks)]
    off += num_blocks * 4
    num_strings = u32(nif_data, off)
    off += 4
    off += 4  # max_string_len
    strings: List[str] = []
    for _ in range(num_strings):
        ln = u32(nif_data, off)
        off += 4
        strings.append(nif_data[off:off + ln].decode("utf-8", errors="replace"))
        off += ln
    num_groups = u32(nif_data, off)
    off += 4
    for _ in range(num_groups):
        n = u32(nif_data, off)
        off += 4 + n * 4

    cur = off
    blocks: List[dict] = []
    for i in range(num_blocks):
        btype = block_types[block_type_index[i]]
        sz = block_sizes[i]
        blob = nif_data[cur:cur + sz]
        info = {"id": i, "type": btype, "offset": cur, "size": sz, "blob": blob, "transform": None}
        if _is_ninode_like(btype) and len(blob) >= 0x44:
            try:
                info["transform"] = _extract_ninode_transform(blob, num_blocks)
            except RuntimeError as e:
                raise RuntimeError(f"block {i} ({btype}): {e}") from e
            info["name"] = _ninode_name(blob, strings)
        blocks.append(info)
        cur += sz
    return blocks, num_blocks


def _resolve_collision_physics_pairs(blocks: List[dict]) -> List[Tuple[int, int]]:
    pairs: List[Tuple[int, int]] = []
    for b in blocks:
        if not _is_ninode_like(b["type"]) or b["transform"] is None:
            continue
        co = b["transform"]["co"]
        if not (0 <= co < len(blocks)):
            continue
        if blocks[co]["type"] != "bhkNPCollisionObject":
            continue
        co_blob: bytes = blocks[co]["blob"]
        phys = set()
        for o in range(0, max(0, len(co_blob) - 3)):
            v = i32(co_blob, o)
            if 0 <= v < len(blocks) and blocks[v]["type"] == "bhkPhysicsSystem":
                phys.add(v)
        for pid in sorted(phys):
            pairs.append((b["id"], pid))
    return pairs


def resolve_collision_body_owners(blocks: List[dict]) -> Dict[Tuple[int, int], int]:
    """(bhkPhysicsSystem id, body id) -> id of the NiNode whose bhkNPCollisionObject
    drives that body. Layout (nif.xml): Target ptr i32, Flags u16, Data ref i32,
    Body ID u32. When several nodes name the same body the lowest block id wins."""
    owners: Dict[Tuple[int, int], int] = {}
    for b in blocks:
        if not _is_ninode_like(b["type"]) or b["transform"] is None:
            continue
        co = b["transform"]["co"]
        if not (0 <= co < len(blocks)) or blocks[co]["type"] != "bhkNPCollisionObject":
            continue
        co_blob: bytes = blocks[co]["blob"]
        if len(co_blob) < 14:
            continue
        data_ref = i32(co_blob, 6)
        if 0 <= data_ref < len(blocks) and blocks[data_ref]["type"] == "bhkPhysicsSystem":
            owners.setdefault((data_ref, u32(co_blob, 10)), b["id"])
    return owners


def extract_havok_from_nif(in_path: str, out_path: str) -> None:
    """Standalone entry point: read a .nif, extract all collision geometry, write OBJ."""
    nif_data = Path(in_path).read_bytes()
    blocks, _ = _parse_nif_blocks(nif_data)
    pairs = _resolve_collision_physics_pairs(blocks)
    if not pairs:
        raise RuntimeError("No NiNode->bhkNPCollisionObject->bhkPhysicsSystem links found.")

    # Same bhkPhysicsSystem can be referenced by several NiNodes.
    # Decode each only once.
    phys_ids: List[int] = []
    seen_phys = set()
    for _, phys_id in pairs:
        if phys_id not in seen_phys:
            seen_phys.add(phys_id)
            phys_ids.append(phys_id)

    all_shapes: List[CollisionShape] = []
    decoded = 0

    for phys_id in phys_ids:
        blob: bytes = blocks[phys_id]["blob"]
        if blob.startswith(HAVOK_MAGIC):
            hk = blob
        elif len(blob) >= 12 and blob[4:12] == HAVOK_MAGIC:
            hk = blob[4:]
        else:
            continue

        shapes = extract_bhk_physics_system(raw_data=hk)
        prefix = f"phys_{phys_id}"
        for s in shapes:
            s.name = f"{prefix}_{s.name}"
        all_shapes.extend(shapes)
        decoded += 1

    if decoded == 0 or not all_shapes:
        raise RuntimeError("No embedded Havok payloads decoded from linked bhkPhysicsSystem blocks.")
    write_obj(out_path, all_shapes)


def _main() -> int:
    if len(sys.argv) != 2:
        print("Usage: python bhk_autounpack.py <input.nif>")
        return 1
    in_path = sys.argv[1]
    if not in_path.lower().endswith(".nif"):
        print("Input must be a .nif file.")
        return 1
    out_path = str((Path(__file__).resolve().parent / "bhk_autounpack.obj"))
    extract_havok_from_nif(in_path, out_path)
    print(out_path)
    return 0

if __name__ == "__main__":
    sys.exit(_main())
