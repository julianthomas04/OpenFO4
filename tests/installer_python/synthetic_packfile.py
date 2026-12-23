"""Builds minimal Havok 2014.1 packfiles from plain numbers: one hknpCompressedMeshShape, one hknpConvexPolytopeShape,
a physics system whose one body is a compound shape with instances of such children, or a physics system of bodies
joined by constraint data objects.

Only the fields the collision decoder reads are written; every byte is synthetic.
"""

import struct
from dataclasses import dataclass, field
from typing import Dict, List, Optional, Sequence, Tuple, Union

DATA_ALIGN = 16
SHAPE_SIZE = 0xC0
PROPERTIES_SIZE = 0x20
MATERIAL_PROPERTIES_SIZE = 0x40
MESH_DATA_SIZE = 0xB0
SECTION_SIZE = 0x60
HEADER_SIZE = 0x100
POLYTOPE_SHAPE_SIZE = 0x50
PHYSICS_SYSTEM_SIZE = 0x70
BODY_SIZE = 0x60
COMPOUND_SIZE = 0x70
INSTANCE_SIZE = 0x80
UNKNOWN_SHAPE_SIZE = 0x40
STATIC_COMPOUND = "hknpStaticCompoundShape"
DYNAMIC_COMPOUND = "hknpDynamicCompoundShape"
UNDECODED_CHILD = "hknpConvexShape"
CLASSNAMES = ("hknpCompressedMeshShape", "hkRefCountedProperties", "hknpBSMaterialProperties",
              "hknpCompressedMeshShapeData", "hknpConvexPolytopeShape", "hknpPhysicsSystemData",
              STATIC_COMPOUND, DYNAMIC_COMPOUND, UNDECODED_CHILD)
NO_USER_DATA = 0xFCB37EA0
NO_MOTION = 0xFFFFFFFF
HAVOK_MAGIC = bytes((0x57, 0xE0, 0xE0, 0x57, 0x10, 0xC0, 0xC0, 0x10))

Vec3 = Tuple[float, float, float]
Mat3 = Tuple[Vec3, Vec3, Vec3]
IDENTITY: Mat3 = ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0))


def pack_run(material_index: int, first_quad: int, quad_count: int) -> int:
    return material_index | (first_quad << 16) | (quad_count << 24)


def pack_vertex(qx: int, qy: int, qz: int) -> int:
    return qx | (qy << 11) | (qz << 22)


class _DataSection:
    def __init__(self) -> None:
        self.bytes = bytearray()
        self.local: List[Tuple[int, int]] = []
        self.global_: List[Tuple[int, int]] = []
        self.objects: List[Tuple[int, str]] = []

    def reserve(self, size: int) -> int:
        offset = len(self.bytes)
        self.bytes.extend(b"\0" * size)
        self.bytes.extend(b"\0" * (-len(self.bytes) % DATA_ALIGN))
        return offset

    def put(self, offset: int, fmt: str, *values) -> None:
        struct.pack_into("<" + fmt, self.bytes, offset, *values)

    def array(self, field: int, target: int, count: int) -> None:
        self.local.append((field, target))
        self.put(field + 8, "II", count, count | 0x80000000)


@dataclass
class MeshChild:
    """A compressed mesh in one section with no material table: `vertices` are quantized at 1 m per step. Without
    `names_mesh_data` the shape does not point at its mesh data."""
    vertices: Sequence[Tuple[int, int, int]]
    quads: Sequence[Tuple[int, int, int, int]]
    names_mesh_data: bool = True


@dataclass
class PolytopeChild:
    vertices: Sequence[Vec3]
    faces: Sequence[Sequence[int]]


@dataclass
class UndecodedChild:
    """A child of a class the decoder does not read."""


@dataclass
class Instance:
    """Places `children[child]` (no child when None) at R * (scale * v) + translation in the compound's frame.
    `columns` is R as Havok stores it: the images of the x, y and z axes, in that order. A float scale is uniform."""
    child: Optional[int]
    columns: Mat3 = IDENTITY
    translation: Vec3 = (0.0, 0.0, 0.0)
    scale: Union[float, Vec3] = 1.0


Child = Union[MeshChild, PolytopeChild, UndecodedChild]


def _put_compressed_mesh(data: _DataSection, material_hashes: Sequence[int], quads: Sequence[Tuple[int, int, int, int]],
                         runs: Sequence[int], vertices: Sequence[Tuple[int, int, int]], user_data: int,
                         with_materials: bool, names_mesh_data: bool = True) -> int:
    """One shape and its mesh data, one section holding every quad; `runs` are the section's primitive runs."""
    shape = data.reserve(SHAPE_SIZE)
    properties = data.reserve(PROPERTIES_SIZE)
    property_entries = data.reserve(0x10)
    material_properties = data.reserve(MATERIAL_PROPERTIES_SIZE)
    material_entries = data.reserve(0x18 * max(1, len(material_hashes)))
    mesh = data.reserve(MESH_DATA_SIZE)
    sections = data.reserve(SECTION_SIZE)
    quad_array = data.reserve(4 * len(quads))
    run_array = data.reserve(4 * len(runs))
    vertex_array = data.reserve(4 * len(vertices))

    data.put(shape + 0x18, "I", user_data)
    if names_mesh_data:
        data.global_.append((shape + 0x60, mesh))
    if with_materials:
        data.global_.append((shape + 0x20, properties))
        data.array(properties, property_entries, 1)
        data.global_.append((property_entries, material_properties))
        data.array(material_properties + 0x10, material_entries, len(material_hashes))
        for i, material_hash in enumerate(material_hashes):
            data.put(material_entries + 0x18 * i + 0x10, "II", 1, material_hash)

    data.array(mesh + 0x50, sections, 1)
    data.array(mesh + 0x60, quad_array, len(quads))
    data.array(mesh + 0xA0, run_array, len(runs))
    data.array(mesh + 0x80, vertex_array, len(vertices))
    data.put(mesh + 0x20, "ffff", 0.0, 0.0, 0.0, 0.0)
    data.put(mesh + 0x30, "ffff", 1.0, 1.0, 1.0, 0.0)
    data.put(sections + 0x30, "fff", 0.0, 0.0, 0.0)
    data.put(sections + 0x3C, "fff", 1.0, 1.0, 1.0)
    data.put(sections + 0x48, "I", 0)
    data.put(sections + 0x4C, "I", len(vertices))
    data.put(sections + 0x50, "I", len(quads))
    data.put(sections + 0x54, "I", len(runs))
    for i, (a, b, c, d) in enumerate(quads):
        data.put(quad_array + 4 * i, "BBBB", a, b, c, d)
    for i, run in enumerate(runs):
        data.put(run_array + 4 * i, "I", run)
    for i, (qx, qy, qz) in enumerate(vertices):
        data.put(vertex_array + 4 * i, "I", pack_vertex(qx, qy, qz))

    data.objects += [(shape, CLASSNAMES[0]), (mesh, CLASSNAMES[3])]
    if with_materials:
        data.objects += [(properties, CLASSNAMES[1]), (material_properties, CLASSNAMES[2])]
    return shape


def _put_polytope(data: _DataSection, vertices: Sequence[Vec3], faces: Sequence[Sequence[int]], radius: float,
                  user_data: int) -> int:
    shape = data.reserve(POLYTOPE_SHAPE_SIZE)
    vertex_array = data.reserve(16 * len(vertices))
    face_array = data.reserve(4 * len(faces))
    face_vertex_indices = [index for face in faces for index in face]
    index_array = data.reserve(len(face_vertex_indices))

    data.put(shape + 0x14, "f", radius)
    data.put(shape + 0x18, "I", user_data)
    data.put(shape + 0x30, "HH", len(vertices), vertex_array - (shape + 0x30))
    data.put(shape + 0x44, "HH", len(faces), face_array - (shape + 0x44))
    data.put(shape + 0x48, "HH", len(face_vertex_indices), index_array - (shape + 0x48))
    for i, (x, y, z) in enumerate(vertices):
        data.put(vertex_array + 16 * i, "ffff", x, y, z, 0.0)
    first = 0
    for i, face in enumerate(faces):
        data.put(face_array + 4 * i, "HB", first, len(face))
        first += len(face)
    for i, index in enumerate(face_vertex_indices):
        data.put(index_array + i, "B", index)
    data.objects.append((shape, CLASSNAMES[4]))
    return shape


def build_compressed_mesh_packfile(
        material_hashes: Sequence[int], quads: Sequence[Tuple[int, int, int, int]],
        runs: Sequence[int], vertices: Sequence[Tuple[int, int, int]],
        user_data: int = NO_USER_DATA, with_materials: bool = True) -> bytes:
    """One shape, one section holding every quad; `runs` are the section's primitive runs."""
    data = _DataSection()
    _put_compressed_mesh(data, material_hashes, quads, runs, vertices, user_data, with_materials)
    return _assemble(data)


def build_polytope_packfile(vertices: Sequence[Vec3],
                            faces: Sequence[Sequence[int]], radius: float, user_data: int = 0) -> bytes:
    """One standalone hknpConvexPolytopeShape: `vertices` in Havok metres, `faces` as vertex index polygons,
    `radius` at +0x14, `user_data` (the material hash) at +0x18."""
    data = _DataSection()
    _put_polytope(data, vertices, faces, radius, user_data)
    return _assemble(data)


def build_compound_packfile(compound_class: str, filter_info: int, children: Sequence[Child],
                            instances: Sequence[Instance], instance_count: Optional[int] = None) -> bytes:
    """A physics system with one anchored body, whose collision filter is `filter_info`, of identity pose; its shape
    is a compound of `compound_class` holding `instances` of `children` (instances may share a child). The compound
    declares `instance_count` instances, by default as many as it holds."""
    data = _DataSection()
    system = data.reserve(PHYSICS_SYSTEM_SIZE)
    body = data.reserve(BODY_SIZE)
    compound = data.reserve(COMPOUND_SIZE)
    instance_array = data.reserve(INSTANCE_SIZE * len(instances))
    child_shapes = [_put_child(data, child) for child in children]

    data.array(system + 0x40, body, 1)
    data.global_.append((body, compound))
    data.put(body + 0x0C, "I", NO_MOTION)
    data.put(body + 0x14, "I", filter_info)
    data.put(body + 0x40, "ffff", 0.0, 0.0, 0.0, 1.0)

    data.array(compound + 0x60, instance_array, len(instances) if instance_count is None else instance_count)
    for i, instance in enumerate(instances):
        entry = instance_array + INSTANCE_SIZE * i
        for column, image in enumerate(instance.columns):
            data.put(entry + 0x10 * column, "ffff", *image, 0.0)
        data.put(entry + 0x30, "ffff", *instance.translation, 0.5)
        scale = (instance.scale,) * 3 if isinstance(instance.scale, float) else instance.scale
        data.put(entry + 0x40, "ffff", *scale, 0.0)
        if instance.child is not None:
            data.global_.append((entry + 0x50, child_shapes[instance.child]))

    data.objects += [(system, CLASSNAMES[5]), (compound, compound_class)]
    return _assemble(data)


@dataclass
class Frame:
    """A constraint frame as the packfile stores it: `columns` are the images of the frame's x, y and z axes (column 0 is
    the hinge axis), `translation` is the pivot in the owning body's local space, in Havok metres."""
    columns: Mat3 = IDENTITY
    translation: Vec3 = (0.0, 0.0, 0.0)


@dataclass
class ConstraintBody:
    """One body of a constraint packfile: fixed when `inverse_mass` is None, else simulated with that inverse mass."""
    inverse_mass: Optional[float] = None
    damping: Tuple[float, float] = (0.0, 0.0)
    filter_info: int = 0


@dataclass
class ConstraintData:
    """One constraint of class `class_name` between two bodies. `values` writes floats at byte offsets of the constraint
    data object (the offsets the decoder reads friction, limits and the like from)."""
    class_name: str
    child: int
    parent: int
    frame_child: Frame = field(default_factory=Frame)
    frame_parent: Frame = field(default_factory=Frame)
    values: Dict[int, Sequence[float]] = field(default_factory=dict)


FRAME_CHILD_OFFSET = 0x30
FRAME_PARENT_OFFSET = 0x70
FRAME_TRANSLATION_OFFSET = 0x30
CONSTRAINT_CINFO_SIZE = 0x18
CONSTRAINT_OBJECT_SIZE = 0x180
MOTION_CINFO_SIZE = 0x70
MOTION_PROPERTIES_SIZE = 0x40


def build_constraint_packfile(bodies: Sequence[ConstraintBody], constraints: Sequence[ConstraintData]) -> bytes:
    """A physics system of `bodies` (no shapes) joined by `constraints`, whose class-name table names the system and every
    constraint class used."""
    data = _DataSection()
    system = data.reserve(PHYSICS_SYSTEM_SIZE)
    body_array = data.reserve(BODY_SIZE * len(bodies))
    simulated = [index for index, body in enumerate(bodies) if body.inverse_mass is not None]
    motion_array = data.reserve(MOTION_CINFO_SIZE * len(simulated)) if simulated else None
    properties_array = data.reserve(MOTION_PROPERTIES_SIZE * len(simulated)) if simulated else None
    cinfo_array = data.reserve(CONSTRAINT_CINFO_SIZE * len(constraints))
    objects = [data.reserve(CONSTRAINT_OBJECT_SIZE) for _ in constraints]

    data.array(system + 0x40, body_array, len(bodies))
    for index, body in enumerate(bodies):
        entry = body_array + BODY_SIZE * index
        data.put(entry + 0x0C, "I", simulated.index(index) if body.inverse_mass is not None else NO_MOTION)
        data.put(entry + 0x14, "I", body.filter_info)
        data.put(entry + 0x40, "ffff", 0.0, 0.0, 0.0, 1.0)
    if simulated:
        data.array(system + 0x30, motion_array, len(simulated))
        data.array(system + 0x20, properties_array, len(simulated))
        for motion, index in enumerate(simulated):
            data.put(motion_array + MOTION_CINFO_SIZE * motion, "H", motion)
            data.put(motion_array + MOTION_CINFO_SIZE * motion + 0x04, "f", bodies[index].inverse_mass)
            data.put(properties_array + MOTION_PROPERTIES_SIZE * motion + 0x18, "ff", *bodies[index].damping)

    data.array(system + 0x50, cinfo_array, len(constraints))
    data.objects.append((system, CLASSNAMES[5]))
    for index, (constraint, obj) in enumerate(zip(constraints, objects)):
        entry = cinfo_array + CONSTRAINT_CINFO_SIZE * index
        data.global_.append((entry, obj))
        data.put(entry + 0x08, "II", constraint.child, constraint.parent)
        _put_frame(data, obj + FRAME_CHILD_OFFSET, constraint.frame_child)
        _put_frame(data, obj + FRAME_PARENT_OFFSET, constraint.frame_parent)
        for offset, floats in constraint.values.items():
            data.put(obj + offset, "f" * len(floats), *floats)
        data.objects.append((obj, constraint.class_name))
    names = (CLASSNAMES[5], *dict.fromkeys(constraint.class_name for constraint in constraints))
    return _assemble(data, names)


def _put_frame(data: _DataSection, base: int, frame: Frame) -> None:
    for column, image in enumerate(frame.columns):
        data.put(base + 0x10 * column, "ffff", *image, 0.0)
    data.put(base + FRAME_TRANSLATION_OFFSET, "ffff", *frame.translation, 0.0)


def _put_child(data: _DataSection, child: Child) -> int:
    if isinstance(child, MeshChild):
        return _put_compressed_mesh(data, [], child.quads, [], child.vertices, NO_USER_DATA, with_materials=False,
                                    names_mesh_data=child.names_mesh_data)
    if isinstance(child, PolytopeChild):
        return _put_polytope(data, child.vertices, child.faces, 0.0, 0)
    shape = data.reserve(UNKNOWN_SHAPE_SIZE)
    data.objects.append((shape, UNDECODED_CHILD))
    return shape


def _assemble(data: _DataSection, classnames: Sequence[str] = CLASSNAMES) -> bytes:
    names = bytearray()
    name_offsets = {}
    for name in classnames:
        name_offsets[name] = len(names)
        names += struct.pack("<IB", 0, 9) + name.encode() + b"\0"
    names += b"\xff" * (-len(names) % DATA_ALIGN)

    local = b"".join(struct.pack("<II", src, dst) for src, dst in data.local) + b"\xff" * 8
    global_ = b"".join(struct.pack("<III", src, 2, dst) for src, dst in data.global_) + b"\xff" * 12
    virtual = b"".join(struct.pack("<III", rel, 0, name_offsets[name] + 5) for rel, name in data.objects) + b"\xff" * 12

    classnames_start = HEADER_SIZE
    data_start = classnames_start + len(names)
    local_rel = len(data.bytes)
    global_rel = local_rel + len(local)
    virtual_rel = global_rel + len(global_)
    exports_rel = virtual_rel + len(virtual)

    header = bytearray(HEADER_SIZE)
    header[0:8] = HAVOK_MAGIC
    header[0x40:0x40 + 14] = b"__classnames__"
    struct.pack_into("<I", header, 0x40 + 0x14, classnames_start)
    header[0xC0:0xC0 + 8] = b"__data__"
    struct.pack_into("<IIIIII", header, 0xC0 + 0x14, data_start, local_rel, global_rel, virtual_rel, exports_rel, exports_rel)
    struct.pack_into("<I", header, 0xC0 + 0x2C, exports_rel)
    return bytes(header) + bytes(names) + bytes(data.bytes) + local + global_ + virtual
