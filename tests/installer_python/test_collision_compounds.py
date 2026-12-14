"""Compound shapes from synthetic packfiles: each instance places its child, compressed meshes included, and every
child takes the layer of the compound's body. Placement rule: a child vertex v lands at the owning node's world
transform applied to R * v + t / s (Havok metres), where R, t and s are the instance's rotation, translation and scale."""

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
QUARTER_TURN_ABOUT_Z = ((0.0, -1.0, 0.0), (1.0, 0.0, 0.0), (0.0, 0.0, 1.0))
STAIRS_LAYER = 31


def to_output(havok_point):
    """Havok metres to the sidecar's output space: (hx, hz, -hy) * S, as the worker's module docstring states."""
    x, y, z = havok_point
    return (x * worker.S, z * worker.S, -y * worker.S)


def rounded(points):
    return sorted(tuple(round(c, 4) for c in p) for p in points)


class CompoundDecodingTests(unittest.TestCase):
    def test_a_dynamic_compound_keeps_its_compressed_mesh_as_a_child_with_the_instance_transform(self):
        packfile = build_compound_packfile(DYNAMIC_COMPOUND, STAIRS_LAYER, [TRIANGLE],
                                           [Instance(0, QUARTER_TURN_ABOUT_Z, (1.0, 2.0, 3.0))])
        shapes = bhk.parse_bytes(packfile)
        self.assertEqual([s.shape_type for s in shapes], ["compound"])
        (child,) = shapes[0].children
        self.assertEqual(child.shape_type, "compressed_mesh")
        self.assertEqual((child.transform.rotation, child.transform.position), (QUARTER_TURN_ABOUT_Z, (1.0, 2.0, 3.0)))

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

    def test_a_child_of_an_undecoded_class_is_named_on_the_compound_and_the_others_stay(self):
        packfile = build_compound_packfile(DYNAMIC_COMPOUND, STAIRS_LAYER, [TRIANGLE, UndecodedChild()],
                                           [Instance(0), Instance(1)])
        (compound,) = bhk.parse_bytes(packfile)
        self.assertEqual(compound.dropped_child_classes, [UNDECODED_CHILD])
        self.assertEqual([c.shape_type for c in compound.children], ["compressed_mesh"])


class CompoundSidecarTests(unittest.TestCase):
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

    def test_a_rotated_and_translated_mesh_child_lands_at_its_instance_placement(self):
        packfile = build_compound_packfile(DYNAMIC_COMPOUND, STAIRS_LAYER, [TRIANGLE],
                                           [Instance(0, QUARTER_TURN_ABOUT_Z, (1.0, 2.0, 3.0))])
        shapes, problems, _ = self.process(packfile)
        (mesh,) = shapes
        # The quarter turn maps (x, y, z) to (-y, x, z); then the translation (1, 2, 3).
        expected = [to_output(p) for p in ((1.0, 3.0, 3.0), (0.0, 2.0, 3.0), (1.0, 2.0, 4.0))]
        self.assertEqual((mesh["type"], rounded(mesh["vertices"]), problems), ("trimesh", rounded(expected), 0))

    def test_a_scaled_instance_translation_is_divided_by_its_scale_before_the_node_scales_it(self):
        packfile = build_compound_packfile(STATIC_COMPOUND, STAIRS_LAYER, [TRIANGLE],
                                           [Instance(0, translation=(2.0, 0.0, 0.0), scale=1.25)])
        shapes, problems, _ = self.process(packfile, node_scale=1.25)
        # The node scales v + t / s by 1.25: the vertex (1, 0, 0) lands at 1.25 * (1 + 2 / 1.25) = 3.25, not 1.25 * 3.
        expected = [to_output(p) for p in ((3.25, 0.0, 0.0), (2.0, 1.25, 0.0), (2.0, 0.0, 1.25))]
        self.assertEqual((rounded(shapes[0]["vertices"]), problems), (rounded(expected), 0))

    def test_every_child_carries_the_layer_of_the_compound_body(self):
        for compound_class in (STATIC_COMPOUND, DYNAMIC_COMPOUND):
            with self.subTest(compound_class):
                packfile = build_compound_packfile(compound_class, STAIRS_LAYER, [TRIANGLE, TETRAHEDRON],
                                                   [Instance(0), Instance(1)])
                shapes, problems, _ = self.process(packfile)
                self.assertEqual(sorted((s["type"], s["layer"]) for s in shapes),
                                 [("convex", STAIRS_LAYER), ("trimesh", STAIRS_LAYER)])
                self.assertEqual(problems, 0)

    def test_an_instance_scale_other_than_the_node_scale_is_reported_once_and_the_child_kept(self):
        packfile = build_compound_packfile(STATIC_COMPOUND, STAIRS_LAYER, [TRIANGLE],
                                           [Instance(0, scale=1.25), Instance(0, scale=1.25)])
        shapes, problems, stderr = self.process(packfile, node_scale=1.0)
        self.assertEqual((len(shapes), problems), (2, 1))
        self.assertIn("2 instance scale(s) are not uniform or not the owning node's world scale", stderr)

    def test_an_undecoded_child_class_is_reported_once_and_the_other_children_kept(self):
        packfile = build_compound_packfile(DYNAMIC_COMPOUND, STAIRS_LAYER, [TRIANGLE, UndecodedChild()],
                                           [Instance(0), Instance(1), Instance(1)])
        shapes, problems, stderr = self.process(packfile)
        self.assertEqual(([s["type"] for s in shapes], problems), (["trimesh"], 1))
        self.assertIn(f"a compound child of class {UNDECODED_CHILD} is not decoded", stderr)


if __name__ == "__main__":
    unittest.main()
