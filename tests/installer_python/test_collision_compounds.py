"""Compound shapes from synthetic packfiles: each instance places its child, compressed meshes included, and every
child takes the layer of the compound's body. Placement rule: a child vertex v lands at the owning node's world
transform applied to R * v + t / s (Havok metres), where R, t and s are the instance's rotation, translation and scale.
A malformed instance is reported and skipped on its own; its valid siblings stay."""

import contextlib
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT / "src" / "installer" / "python"))
import fo4_collision_worker as worker  # noqa: E402
from synthetic_packfile import (DYNAMIC_COMPOUND, STATIC_COMPOUND, UNDECODED_CHILD, Instance,  # noqa: E402
                                MeshChild, PolytopeChild, UndecodedChild, build_compound_packfile)

bhk = worker.bhk

TRIANGLE = MeshChild(vertices=[(1, 0, 0), (0, 1, 0), (0, 0, 1)], quads=[(0, 1, 2, 2)])
TETRAHEDRON = PolytopeChild(vertices=[(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)],
                            faces=[(0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3)])
# A quarter turn about z as Havok stores it, column by column: x goes to y, y goes to -x.
QUARTER_TURN_COLUMNS = ((0.0, 1.0, 0.0), (-1.0, 0.0, 0.0), (0.0, 0.0, 1.0))
QUARTER_TURN_ROWS = ((0.0, -1.0, 0.0), (1.0, 0.0, 0.0), (0.0, 0.0, 1.0))
STAIRS_LAYER = 31


def to_output(havok_point):
    """Havok metres to the sidecar's output space: (hx, hz, -hy) * S, as the worker's module docstring states."""
    x, y, z = havok_point
    return (x * worker.S, z * worker.S, -y * worker.S)


def rounded(points):
    return sorted(tuple(round(c, 4) for c in p) for p in points)


def triangle_at(*havok_points):
    return rounded(to_output(p) for p in havok_points)


class CompoundDecodingTests(unittest.TestCase):
    def test_a_dynamic_compound_keeps_its_compressed_mesh_as_a_child_with_the_instance_transform(self):
        packfile = build_compound_packfile(DYNAMIC_COMPOUND, STAIRS_LAYER, [TRIANGLE],
                                           [Instance(0, QUARTER_TURN_COLUMNS, (1.0, 2.0, 3.0))])
        shapes = bhk.parse_bytes(packfile)
        self.assertEqual([s.shape_type for s in shapes], ["compound"])
        (child,) = shapes[0].children
        self.assertEqual(child.shape_type, "compressed_mesh")
        self.assertEqual((child.transform.rotation, child.transform.position), (QUARTER_TURN_ROWS, (1.0, 2.0, 3.0)))

    def test_a_static_compound_is_walked_and_its_children_carry_the_instance_scale(self):
        packfile = build_compound_packfile(STATIC_COMPOUND, STAIRS_LAYER, [TRIANGLE], [Instance(0, scale=1.25)])
        shapes = bhk.parse_bytes(packfile)
        self.assertEqual([(s.shape_type, s.body_index) for s in shapes], [("compound", 0)])
        self.assertEqual(shapes[0].children[0].transform.scale, (1.25, 1.25, 1.25))

    def test_instances_sharing_a_mesh_give_one_child_each(self):
        packfile = build_compound_packfile(DYNAMIC_COMPOUND, STAIRS_LAYER, [TRIANGLE],
                                           [Instance(0, translation=(1.0, 0.0, 0.0)), Instance(0, translation=(0.0, 5.0, 0.0))])
        children = bhk.parse_bytes(packfile)[0].children
        self.assertEqual([c.transform.position for c in children], [(1.0, 0.0, 0.0), (0.0, 5.0, 0.0)])
        self.assertEqual(children[0].verts, children[1].verts)

    def test_a_compressed_mesh_naming_no_mesh_data_is_named_on_the_compound(self):
        unlinked = MeshChild(vertices=TRIANGLE.vertices, quads=TRIANGLE.quads, names_mesh_data=False)
        packfile = build_compound_packfile(DYNAMIC_COMPOUND, STAIRS_LAYER, [TRIANGLE, unlinked],
                                           [Instance(0), Instance(1)])
        compound = next(s for s in bhk.parse_bytes(packfile) if s.shape_type == "compound")
        self.assertEqual([(d.index, d.reason) for d in compound.dropped_children],
                         [(1, "the compressed mesh names no mesh data")])
        self.assertEqual(len(compound.children), 1)

    def test_a_child_of_an_undecoded_class_is_named_on_the_compound_and_the_others_stay(self):
        packfile = build_compound_packfile(DYNAMIC_COMPOUND, STAIRS_LAYER, [TRIANGLE, UndecodedChild()],
                                           [Instance(0), Instance(1)])
        (compound,) = bhk.parse_bytes(packfile)
        self.assertEqual([(d.index, d.class_name) for d in compound.dropped_children], [(1, UNDECODED_CHILD)])
        self.assertEqual([c.shape_type for c in compound.children], ["compressed_mesh"])


class SidecarCase(unittest.TestCase):
    """process_nif on a synthetic packfile; only the NIF block layer is stubbed: a root node, the physics system and
    the owning node (scaled by `node_scale`) that holds the collision."""

    def process(self, packfile, node_scale=1.0):
        node = {"id": 2, "type": "NiNode", "name": "Owner",
                "transform": {"t": (0.0, 0.0, 0.0), "r": worker._IDENTITY_ROT, "s": node_scale, "children": []}}
        blocks = [{"id": 0, "type": "NiNode", "name": "Root",
                   "transform": {"t": (0.0, 0.0, 0.0), "r": worker._IDENTITY_ROT, "s": 1.0, "children": [2]}},
                  {"id": 1, "type": "bhkPhysicsSystem", "blob": packfile},
                  node]
        patches = [mock.patch.object(bhk, "_parse_nif_blocks", return_value=(blocks, None)),
                   mock.patch.object(bhk, "_resolve_collision_physics_pairs", return_value=[(2, 1)]),
                   mock.patch.object(bhk, "resolve_collision_body_owners", return_value={})]
        worker._take_problem_count()
        with tempfile.TemporaryDirectory() as tmp, contextlib.ExitStack() as stack, \
                contextlib.redirect_stderr(io.StringIO()) as stderr:
            for patch in patches:
                stack.enter_context(patch)
            nif = Path(tmp) / "a.nif"
            nif.write_bytes(b"bhkPhysicsSystem")
            out = Path(tmp) / "a.col.json"
            worker.process_nif(nif, out)
            shapes = json.loads(out.read_text())["shapes"]
        return shapes, worker._take_problem_count(), stderr.getvalue()


class CompoundSidecarTests(SidecarCase):
    def test_a_rotated_and_translated_mesh_child_lands_at_its_instance_placement(self):
        # The columns are stated here independently of the decoder: Havok's hkRotation stores the axis images.
        packfile = build_compound_packfile(DYNAMIC_COMPOUND, STAIRS_LAYER, [TRIANGLE],
                                           [Instance(0, QUARTER_TURN_COLUMNS, (1.0, 2.0, 3.0))])
        shapes, problems, _ = self.process(packfile)
        (mesh,) = shapes
        # The quarter turn maps (x, y, z) to (-y, x, z); then the translation (1, 2, 3).
        self.assertEqual((mesh["type"], rounded(mesh["vertices"]), problems),
                         ("trimesh", triangle_at((1.0, 3.0, 3.0), (0.0, 2.0, 3.0), (1.0, 2.0, 4.0)), 0))

    def test_a_scaled_instance_translation_is_divided_by_its_scale_before_the_node_scales_it(self):
        packfile = build_compound_packfile(STATIC_COMPOUND, STAIRS_LAYER, [TRIANGLE],
                                           [Instance(0, translation=(2.0, 0.0, 0.0), scale=1.25)])
        shapes, problems, _ = self.process(packfile, node_scale=1.25)
        # The node scales v + t / s by 1.25: the vertex (1, 0, 0) lands at 1.25 * (1 + 2 / 1.25) = 3.25, not 1.25 * 3.
        self.assertEqual((rounded(shapes[0]["vertices"]), problems),
                         (triangle_at((3.25, 0.0, 0.0), (2.0, 1.25, 0.0), (2.0, 0.0, 1.25)), 0))

    def test_a_rotated_and_scaled_instance_rotates_the_vertex_then_adds_the_translation_over_the_scale(self):
        packfile = build_compound_packfile(STATIC_COMPOUND, STAIRS_LAYER, [TRIANGLE],
                                           [Instance(0, QUARTER_TURN_COLUMNS, (2.0, 0.0, 0.0), scale=1.25)])
        shapes, problems, _ = self.process(packfile, node_scale=1.25)
        # 1.25 * (R * v + (1.6, 0, 0)): (1, 0, 0) -> 1.25 * (1.6, 1, 0); rotating after the shift would give (0, 3.25, 0).
        self.assertEqual((rounded(shapes[0]["vertices"]), problems),
                         (triangle_at((2.0, 1.25, 0.0), (0.75, 0.0, 0.0), (2.0, 0.0, 1.25)), 0))

    def test_every_child_carries_the_layer_of_the_compound_body(self):
        for compound_class in (STATIC_COMPOUND, DYNAMIC_COMPOUND):
            with self.subTest(compound_class):
                packfile = build_compound_packfile(compound_class, STAIRS_LAYER, [TRIANGLE, TETRAHEDRON],
                                                   [Instance(0), Instance(1)])
                shapes, problems, _ = self.process(packfile)
                self.assertEqual(sorted((s["type"], s["layer"]) for s in shapes),
                                 [("convex", STAIRS_LAYER), ("trimesh", STAIRS_LAYER)])
                self.assertEqual(problems, 0)

    def test_an_instance_scale_other_than_the_node_scale_is_reported_once_and_the_children_placed(self):
        packfile = build_compound_packfile(STATIC_COMPOUND, STAIRS_LAYER, [TRIANGLE],
                                           [Instance(0, scale=1.25), Instance(0, scale=1.25)])
        shapes, problems, stderr = self.process(packfile, node_scale=1.0)
        self.assertEqual((len(shapes), problems), (2, 1))
        self.assertIn("compound compressed_mesh child: scale 1.2500 is not the owning node's world scale 1.0000; "
                      "placed as if it were (2 instances)", stderr)


class MalformedInstanceTests(SidecarCase):
    """Each malformed instance sits beside a valid one at x = 5: the valid one stays, the malformed one is
    reported once by its kind and writes nothing."""

    VALID = Instance(0, translation=(5.0, 0.0, 0.0))
    VALID_TRIANGLE = triangle_at((6.0, 0.0, 0.0), (5.0, 1.0, 0.0), (5.0, 0.0, 1.0))

    def assertOnlyTheValidInstanceRemains(self, packfile, message):
        shapes, problems, stderr = self.process(packfile)
        self.assertEqual(([rounded(s["vertices"]) for s in shapes], problems), ([self.VALID_TRIANGLE], 1))
        self.assertIn(message, stderr)

    def test_an_undecoded_child_class_is_reported_once_and_the_other_children_kept(self):
        packfile = build_compound_packfile(DYNAMIC_COMPOUND, STAIRS_LAYER, [TRIANGLE, UndecodedChild()],
                                           [self.VALID, Instance(1), Instance(1)])
        self.assertOnlyTheValidInstanceRemains(
            packfile, f"compound child of class {UNDECODED_CHILD} dropped: its class is not decoded (2 instances)")

    def test_an_instance_without_a_child_is_reported(self):
        packfile = build_compound_packfile(DYNAMIC_COMPOUND, STAIRS_LAYER, [TRIANGLE], [self.VALID, Instance(None)])
        self.assertOnlyTheValidInstanceRemains(
            packfile, "compound instance dropped: the instance names no child shape")

    def test_a_count_past_the_instance_array_reports_the_extra_instances(self):
        packfile = build_compound_packfile(DYNAMIC_COMPOUND, STAIRS_LAYER, [TRIANGLE], [self.VALID], instance_count=3)
        self.assertOnlyTheValidInstanceRemains(
            packfile, "compound instance dropped: the instance names no child shape (2 instances)")

    def test_a_count_past_the_end_of_the_packfile_ends_the_walk_with_a_report(self):
        packfile = build_compound_packfile(DYNAMIC_COMPOUND, STAIRS_LAYER, [TRIANGLE], [self.VALID],
                                           instance_count=100000)
        shapes, problems, stderr = self.process(packfile)
        self.assertEqual([rounded(s["vertices"]) for s in shapes], [self.VALID_TRIANGLE])
        self.assertRegex(stderr, r"compound instance dropped: the instances from index \d+ on lie beyond the end of "
                                 r"the packfile \(100000 declared\)")
        self.assertEqual(problems, 2)  # the beyond-the-end report and the instances read before it, named no child

    def test_a_compressed_mesh_without_triangles_is_reported(self):
        empty = MeshChild(vertices=[(0, 0, 0)], quads=[])
        packfile = build_compound_packfile(DYNAMIC_COMPOUND, STAIRS_LAYER, [TRIANGLE, empty], [self.VALID, Instance(1)])
        self.assertOnlyTheValidInstanceRemains(
            packfile, "compound child of class hknpCompressedMeshShape dropped: the mesh data holds no triangles")

    def test_a_non_finite_transform_is_reported(self):
        for scale in (float("nan"), float("inf")):
            with self.subTest(scale=scale):
                packfile = build_compound_packfile(DYNAMIC_COMPOUND, STAIRS_LAYER, [TRIANGLE],
                                                   [self.VALID, Instance(0, scale=scale)])
                self.assertOnlyTheValidInstanceRemains(
                    packfile, "compound child of class hknpCompressedMeshShape dropped: the instance transform is not finite")

    def test_a_scale_that_is_not_uniform_and_positive_is_reported_and_not_placed(self):
        for scale in ((0.0, 0.0, 0.0), (-1.0, 1.0, 1.0), (1.0, -1.0, 1.0), (1.0, 2.0, 1.0)):
            with self.subTest(scale=scale):
                packfile = build_compound_packfile(DYNAMIC_COMPOUND, STAIRS_LAYER, [TRIANGLE],
                                                   [self.VALID, Instance(0, scale=scale)])
                expected = (f"compound compressed_mesh child: scale ({scale[0]:g}, {scale[1]:g}, {scale[2]:g}) is not "
                            "uniform and positive; not placed")
                self.assertOnlyTheValidInstanceRemains(packfile, expected)


if __name__ == "__main__":
    unittest.main()
