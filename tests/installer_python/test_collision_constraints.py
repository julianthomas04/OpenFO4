"""Constraint classes of Havok physics systems, from synthetic packfiles: the plain hinge is read and written without
friction or range, and every constraint class the worker cannot convert is reported once per class with its count,
never skipped silently."""

import contextlib
import io
import json
import math
import random
import sys
import tempfile
import unittest
from dataclasses import dataclass
from pathlib import Path
from types import SimpleNamespace
from typing import Sequence
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT / "src" / "installer" / "python"))
import fo4_collision_worker as worker  # noqa: E402
from synthetic_packfile import (ConstraintBody, ConstraintData, Frame, build_constraint_packfile,  # noqa: E402
                                build_polytope_packfile)

bhk = worker.bhk

HINGE = "hkpHingeConstraintData"
LIMITED_HINGE = "hkpLimitedHingeConstraintData"
RAGDOLL = "hkpRagdollConstraintData"
BALL_AND_SOCKET = "hkpBallAndSocketConstraintData"
PRISMATIC = "hkpPrismaticConstraintData"
LIMITED_HINGE_FRICTION_OFFSET = 0xF0
LIMITED_HINGE_LIMITS_OFFSET = 0xFC

HAVOK_UNITS_PER_METRE = worker.S / worker.SCALING
FLOAT32_AGREEMENT = 1e-4
PROPERTY_DRAWS = 25
X_AXIS = (1.0, 0.0, 0.0)

Mat3 = tuple


def rotation_about(axis, angle) -> Mat3:
    """Row-major rotation by `angle` about the unit `axis` (Rodrigues)."""
    x, y, z = axis
    c, s = math.cos(angle), math.sin(angle)
    k = 1.0 - c
    return ((c + x * x * k, x * y * k - z * s, x * z * k + y * s),
            (y * x * k + z * s, c + y * y * k, y * z * k - x * s),
            (z * x * k - y * s, z * y * k + x * s, c + z * z * k))


def transpose(m: Mat3) -> Mat3:
    return tuple(tuple(m[j][i] for j in range(3)) for i in range(3))


def columns_of(m: Mat3):
    return tuple(tuple(m[i][k] for i in range(3)) for k in range(3))


def random_unit(rng: random.Random):
    while True:
        v = [rng.uniform(-1.0, 1.0) for _ in range(3)]
        norm = math.sqrt(sum(c * c for c in v))
        if 0.1 < norm <= 1.0:
            return tuple(c / norm for c in v)


def random_rotation(rng: random.Random) -> Mat3:
    return rotation_about(random_unit(rng), rng.uniform(-math.pi, math.pi))


@dataclass
class Pose:
    """A body's node world pose in NIF space (game units): v -> rotation * v + translation."""
    rotation: Mat3 = ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0))
    translation: tuple = (0.0, 0.0, 0.0)


def frame_at(pose: Pose, world_rotation: Mat3, pivot) -> Frame:
    """The frame a body stores for a joint whose pivot is the world point `pivot` and whose frame has `world_rotation`
    (column 0 is the hinge axis), both in NIF space; its translation is in Havok metres."""
    inverse = transpose(pose.rotation)
    local_pivot = worker._mat_vec(inverse, [pivot[i] - pose.translation[i] for i in range(3)])
    return Frame(columns_of(bhk.mat3_mul(inverse, world_rotation)), tuple(c / HAVOK_UNITS_PER_METRE for c in local_pivot))


def hinge(child: int, parent: int, frame_child: Frame, frame_parent: Frame) -> ConstraintData:
    return ConstraintData(HINGE, child, parent, frame_child, frame_parent)


def anchor_and_leaf():
    return [ConstraintBody(), ConstraintBody(inverse_mass=0.1, damping=(0.1, 0.05))]


def ninode(block_id: int, name: str, pose: Pose, children=()) -> dict:
    return {"id": block_id, "type": "NiNode", "name": name,
            "transform": {"t": pose.translation, "r": pose.rotation, "s": 1.0, "co": -1, "children": list(children)}}


def sphere_of_body(index: int, dynamic: bool):
    shape = bhk.CollisionShape(shape_type="sphere", name="s", transform=None, verts=[], faces=[], convex_radius=0.0,
                               children=[], sphere_radius=0.5, material_hash=0)
    shape.body_index = index
    if dynamic:
        shape.physics = SimpleNamespace(is_dynamic=True, mass=10.0)
    return shape


@dataclass
class Processed:
    payload: dict
    manifest_row: list
    problems: int
    stderr: str


@dataclass
class System:
    bodies: Sequence[ConstraintBody]
    poses: Sequence[Pose]
    constraints: Sequence[ConstraintData]


def process_systems(systems: Sequence[System], missing_owner=None) -> Processed:
    """process_nif of a NIF whose physics systems are the synthetic packfiles of `systems`, numbered from 1; the body i of
    the k-th system is owned by the node `Bone<i>` (`Bone<k>_<i>` after the first system) of world pose `poses[i]`.
    Only the NIF block layer is stubbed; the Havok decoding is real, except that every body gets one sphere as its decoded
    shape."""
    physics_blocks = [{"id": 1 + k, "type": "bhkPhysicsSystem",
                       "blob": build_constraint_packfile(system.bodies, system.constraints)}
                      for k, system in enumerate(systems)]
    bone_blocks, owners, shapes = [], {}, []
    for k, system in enumerate(systems):
        for i, pose in enumerate(system.poses):
            block_id = 1 + len(systems) + len(bone_blocks)
            bone_blocks.append(ninode(block_id, f"Bone{i}" if k == 0 else f"Bone{k}_{i}", pose))
            if (1 + k, i) != missing_owner:
                owners[(1 + k, i)] = block_id
        shapes.append([sphere_of_body(i, body.inverse_mass is not None) for i, body in enumerate(system.bodies)])
    root = ninode(0, "Root", Pose(), children=[block["id"] for block in bone_blocks])
    blocks = [root, *physics_blocks, *bone_blocks]
    patches = [mock.patch.object(bhk, "_parse_nif_blocks", return_value=(blocks, None)),
               mock.patch.object(bhk, "_resolve_collision_physics_pairs",
                                 return_value=[(0, block["id"]) for block in physics_blocks]),
               mock.patch.object(bhk, "resolve_collision_body_owners", return_value=owners),
               mock.patch.object(bhk, "parse_bytes", side_effect=shapes)]
    worker._take_problem_count()
    with tempfile.TemporaryDirectory() as tmp, contextlib.ExitStack() as stack, \
            contextlib.redirect_stderr(io.StringIO()) as stderr:
        for patch in patches:
            stack.enter_context(patch)
        nif = Path(tmp) / "model.nif"
        nif.write_bytes(b"bhkPhysicsSystem")
        out = Path(tmp) / "model.col.json"
        result = worker.process_nif(nif, out)
        payload = json.loads(out.read_text())
    return Processed(payload, result.manifest_row, worker._take_problem_count(), stderr.getvalue().replace(str(nif), "<nif>"))


def process_system(bodies: Sequence[ConstraintBody], poses: Sequence[Pose], constraints) -> Processed:
    return process_systems([System(bodies, poses, constraints)])


def world_pivot(payload: dict, side: str, entry: dict):
    body = payload["bodies"][entry[side]]
    frame = entry["frame_" + side]
    offset = worker._quat_rotate(body["rest"]["r"], frame["t"])
    return [body["rest"]["t"][i] + offset[i] for i in range(3)]


def world_axis(payload: dict, side: str, entry: dict):
    body = payload["bodies"][entry[side]]
    return worker._quat_rotate(body["rest"]["r"], worker._quat_rotate(entry["frame_" + side]["r"], list(X_AXIS)))


class PlainHingeReaderTests(unittest.TestCase):
    """The decoder against a packfile whose constraint data objects are the synthetic ones."""

    def system(self, constraints):
        return bhk.parse_physics_system_bodies(build_constraint_packfile(anchor_and_leaf(), constraints))

    def test_a_plain_hinge_is_read_with_both_frames_and_without_friction_or_range(self):
        child = Frame(columns=((0.0, 0.0, 1.0), (-1.0, 0.0, 0.0), (0.0, -1.0, 0.0)), translation=(0.25, 0.5, 0.75))
        parent = Frame(columns=((0.0, 1.0, 0.0), (0.0, 0.0, 1.0), (1.0, 0.0, 0.0)), translation=(-1.0, 2.0, -3.0))
        system = self.system([hinge(1, 0, child, parent)])
        (constraint,) = system.constraints
        self.assertEqual((constraint.kind, constraint.child, constraint.parent), ("hinge", 1, 0))
        self.assertEqual((constraint.friction, constraint.hinge, system.problems), (None, None, []))
        self.assertEqual(constraint.frame_child.position, child.translation)
        self.assertEqual(constraint.frame_parent.position, parent.translation)
        self.assertEqual(columns_of(constraint.frame_child.rotation), child.columns)
        self.assertEqual(columns_of(constraint.frame_parent.rotation), parent.columns)

    def test_a_limited_hinge_keeps_its_friction_and_range(self):
        limited = ConstraintData(LIMITED_HINGE, 1, 0, values={LIMITED_HINGE_FRICTION_OFFSET: [0.25],
                                                              LIMITED_HINGE_LIMITS_OFFSET: [-1.5, 0.5]})
        (constraint,) = self.system([limited]).constraints
        self.assertEqual((constraint.kind, constraint.friction, constraint.hinge), ("limited_hinge", 0.25, (-1.5, 0.5)))

    def test_unsupported_constraints_are_counted_per_class(self):
        constraints = [ConstraintData(BALL_AND_SOCKET, 1, 0)] * 3 + [ConstraintData(PRISMATIC, 1, 0)] * 2
        system = self.system(constraints)
        self.assertEqual(system.constraints, [])
        self.assertEqual(system.problems, [f"3 constraints: unsupported type {BALL_AND_SOCKET}",
                                           f"2 constraints: unsupported type {PRISMATIC}"])

    def test_a_single_unsupported_constraint_is_counted_in_the_singular(self):
        self.assertEqual(self.system([ConstraintData(PRISMATIC, 1, 0)]).problems,
                         [f"1 constraint: unsupported type {PRISMATIC}"])

    def test_constraints_attached_to_the_world_are_counted_per_class(self):
        world = bhk.WORLD_BODY_ID
        system = self.system([ConstraintData(HINGE, 1, world)] * 4 + [ConstraintData(LIMITED_HINGE, world, 0)])
        self.assertEqual(system.problems, [f"4 constraints ({HINGE}): attached to the world, not representable",
                                           f"1 constraint ({LIMITED_HINGE}): attached to the world, not representable"])

    def test_a_supported_constraint_beside_an_unsupported_one_is_read_and_the_other_reported(self):
        system = self.system([ConstraintData(HINGE, 1, 0), ConstraintData(PRISMATIC, 1, 0)])
        self.assertEqual([c.kind for c in system.constraints], ["hinge"])
        self.assertEqual(system.problems, [f"1 constraint: unsupported type {PRISMATIC}"])

    def test_a_constraint_of_a_malformed_frame_is_reported_on_its_own(self):
        skewed = Frame(columns=((2.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)))
        system = self.system([hinge(1, 0, skewed, Frame()), hinge(1, 0, Frame(), Frame())])
        self.assertEqual(len(system.constraints), 1)
        self.assertEqual(system.problems, [f"constraint 0 ({HINGE}): frame columns are not orthonormal"])


class ConstraintLimitDefectTests(unittest.TestCase):
    def test_nan_friction_is_reported_as_a_limit_defect(self):
        constraint = SimpleNamespace(child=1, parent=0, friction=math.nan, twist=None, plane=None,
                                     hinge=None, cone_max=None)
        self.assertEqual(worker._constraint_limit_defect(constraint), "constraint 1->0 has a NaN friction limit")

    def test_missing_friction_on_a_plain_hinge_is_not_a_defect(self):
        constraint = SimpleNamespace(child=1, parent=0, friction=None, twist=None, plane=None,
                                     hinge=None, cone_max=None)
        self.assertIsNone(worker._constraint_limit_defect(constraint))


class ConstraintPreCheckTests(unittest.TestCase):
    def test_a_packfile_naming_any_constraint_class_is_looked_at(self):
        for class_name in (HINGE, LIMITED_HINGE, RAGDOLL, BALL_AND_SOCKET, PRISMATIC):
            with self.subTest(class_name):
                packfile = build_constraint_packfile(anchor_and_leaf(), [ConstraintData(class_name, 1, 0)])
                self.assertTrue(bhk.packfile_names_constraint_class(packfile))

    def test_a_packfile_without_a_constraint_class_is_not(self):
        packfile = build_polytope_packfile([(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)],
                                           [(0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3)], 0.0)
        self.assertFalse(bhk.packfile_names_constraint_class(packfile))


class PlainHingeSidecarTests(unittest.TestCase):
    """What a physics system of plain hinges becomes in the sidecar."""

    def test_two_leaves_on_hinges_to_a_fixed_anchor_become_an_articulated_ragdoll(self):
        pivots = [(10.0, 20.0, 30.0), (10.0, 90.0, 30.0)]
        poses = [Pose(), Pose(translation=(10.0, 20.0, 20.0)), Pose(translation=(10.0, 90.0, 20.0))]
        constraints = [hinge(1, 0, frame_at(poses[1], rotation_about(X_AXIS, 0.3), pivots[0]),
                             frame_at(poses[0], rotation_about(X_AXIS, 0.3), pivots[0])),
                       hinge(2, 0, frame_at(poses[2], rotation_about(X_AXIS, 0.1), pivots[1]),
                             frame_at(poses[0], rotation_about(X_AXIS, 0.1), pivots[1]))]
        bodies = [ConstraintBody(), *[ConstraintBody(inverse_mass=0.1, damping=(0.1, 0.05))] * 2]
        result = process_system(bodies, poses, constraints)
        self.assertEqual((result.payload["version"], len(result.payload["bodies"]), result.problems, result.stderr),
                         (2, 3, 0, ""))
        self.assertEqual([b["anchor"] for b in result.payload["bodies"]], [True, False, False])
        self.assertEqual([(c["type"], c["child"], c["parent"]) for c in result.payload["constraints"]],
                         [("hinge", 1, 0), ("hinge", 2, 0)])
        self.assertEqual(result.manifest_row[2], 1)

    def test_a_plain_hinge_entry_carries_neither_a_range_nor_a_friction(self):
        poses = [Pose(), Pose(translation=(0.0, 0.0, -5.0))]
        pivot = (0.0, 0.0, 0.0)
        result = process_system(anchor_and_leaf(), poses, [hinge(1, 0, frame_at(poses[1], rotation_about(X_AXIS, 0.0), pivot),
                                                                 frame_at(poses[0], rotation_about(X_AXIS, 0.0), pivot))])
        (entry,) = result.payload["constraints"]
        self.assertEqual(sorted(entry), ["child", "frame_child", "frame_parent", "parent", "type"])

    def test_a_limited_hinge_still_carries_its_range_and_friction(self):
        limited = ConstraintData(LIMITED_HINGE, 1, 0, values={LIMITED_HINGE_FRICTION_OFFSET: [0.25],
                                                              LIMITED_HINGE_LIMITS_OFFSET: [-1.5, 0.5]})
        result = process_system(anchor_and_leaf(), [Pose(), Pose()], [limited])
        (entry,) = result.payload["constraints"]
        self.assertEqual((entry["type"], entry["hinge"], entry["friction"]), ("limited_hinge", [-1.5, 0.5], 0.25))

    def test_the_pivots_meet_and_the_axes_agree_for_any_two_body_poses_pivot_and_axis(self):
        for seed in range(PROPERTY_DRAWS):
            with self.subTest(seed=seed):
                rng = random.Random(seed)
                poses = [Pose(random_rotation(rng), tuple(rng.uniform(-500, 500) for _ in range(3))) for _ in range(2)]
                pivot = tuple(rng.uniform(-500, 500) for _ in range(3))
                axis_rotation = random_rotation(rng)
                child_world = bhk.mat3_mul(axis_rotation, rotation_about(X_AXIS, rng.uniform(-math.pi, math.pi)))
                parent_world = bhk.mat3_mul(axis_rotation, rotation_about(X_AXIS, rng.uniform(-math.pi, math.pi)))
                constraints = [hinge(1, 0, frame_at(poses[1], child_world, pivot), frame_at(poses[0], parent_world, pivot))]
                result = process_system(anchor_and_leaf(), poses, constraints)
                self.assertEqual((result.problems, result.stderr), (0, ""))
                (entry,) = result.payload["constraints"]
                expected = worker._nif_translation_to_godot(pivot)
                for side in ("child", "parent"):
                    for actual, wanted in zip(world_pivot(result.payload, side, entry), expected):
                        self.assertAlmostEqual(actual, wanted, delta=FLOAT32_AGREEMENT)
                axis = worker._swap_axes(worker._mat_vec(axis_rotation, X_AXIS))
                for side in ("child", "parent"):
                    for actual, wanted in zip(world_axis(result.payload, side, entry), axis):
                        self.assertAlmostEqual(actual, wanted, delta=FLOAT32_AGREEMENT)


class UnsupportedClassReportTests(unittest.TestCase):
    """Systems the worker cannot convert are reported with the model, the class and the count: no silent skip."""

    def test_a_system_of_one_unsupported_class_gives_one_line_naming_the_class_and_the_count(self):
        constraints = [ConstraintData(BALL_AND_SOCKET, 1, 0)] * 30
        result = process_system(anchor_and_leaf(), [Pose(), Pose()], constraints)
        self.assertEqual(result.problems, 1)
        self.assertEqual(result.stderr.count("\n"), 1)
        self.assertIn(f"<nif>: physics system 1 is not a complete ragdoll, legacy shapes only: "
                      f"30 constraints: unsupported type {BALL_AND_SOCKET}", result.stderr)
        self.assertNotIn("bodies", result.payload)
        self.assertTrue(result.payload["shapes"])

    def test_every_unsupported_class_of_a_system_is_named_on_the_same_line_with_its_own_count(self):
        constraints = [ConstraintData(BALL_AND_SOCKET, 1, 0)] * 3 + [ConstraintData(PRISMATIC, 1, 0)] * 2
        result = process_system(anchor_and_leaf(), [Pose(), Pose()], constraints)
        self.assertEqual(result.stderr.count("\n"), 1)
        self.assertIn(f"3 constraints: unsupported type {BALL_AND_SOCKET}; 2 constraints: unsupported type {PRISMATIC}",
                      result.stderr)

    def test_a_plain_hinge_beside_an_unsupported_constraint_stays_legacy_and_is_reported(self):
        constraints = [ConstraintData(HINGE, 1, 0), ConstraintData(PRISMATIC, 1, 0)]
        result = process_system(anchor_and_leaf(), [Pose(), Pose()], constraints)
        self.assertNotIn("bodies", result.payload)
        self.assertIn(f"1 constraint: unsupported type {PRISMATIC}", result.stderr)
        self.assertEqual(result.problems, 1)

    def test_a_system_of_an_unsupported_class_does_not_take_the_ragdoll_of_the_other_system_with_it(self):
        hinged = System(anchor_and_leaf(), [Pose(), Pose()], [ConstraintData(HINGE, 1, 0)])
        balls = System(anchor_and_leaf(), [Pose(), Pose()], [ConstraintData(BALL_AND_SOCKET, 1, 0)] * 30)
        result = process_systems([hinged, balls])
        self.assertEqual([body["node"] for body in result.payload["bodies"]], ["Bone0", "Bone1"])
        self.assertEqual(result.problems, 1)
        self.assertIn(f"physics system 2 is not a complete ragdoll, legacy shapes only: "
                      f"30 constraints: unsupported type {BALL_AND_SOCKET}", result.stderr)

    def test_an_undecodable_unsupported_system_does_not_discard_another_ragdoll(self):
        hinged = System(anchor_and_leaf(), [Pose(), Pose()], [ConstraintData(HINGE, 1, 0)])
        balls = System(anchor_and_leaf(), [Pose(), Pose()], [ConstraintData(BALL_AND_SOCKET, 1, 0)])
        result = process_systems([hinged, balls], missing_owner=(2, 0))
        self.assertIn("bodies", result.payload)
        self.assertEqual([body["node"] for body in result.payload["bodies"]], ["Bone0", "Bone1"])
        self.assertEqual(result.problems, 1)
        self.assertEqual(result.stderr.count("\n"), 1)
        self.assertIn("ragdoll bodies of physics system 2 undecodable", result.stderr)

    def test_an_undecodable_supported_system_keeps_the_whole_nif_legacy(self):
        hinged = System(anchor_and_leaf(), [Pose(), Pose()], [ConstraintData(HINGE, 1, 0)])
        result = process_systems([hinged, hinged], missing_owner=(2, 0))
        self.assertNotIn("bodies", result.payload)
        self.assertEqual(result.problems, 1)
        self.assertEqual(result.stderr.count("\n"), 1)
        self.assertIn("ragdoll bodies of physics system 2 undecodable", result.stderr)

    def test_unsupported_class_is_reported_despite_many_other_constraint_problems(self):
        skewed = Frame(columns=((2.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)))
        constraints = [hinge(1, 0, skewed, Frame())] * 6 + [ConstraintData(PRISMATIC, 1, 0)]
        result = process_system(anchor_and_leaf(), [Pose(), Pose()], constraints)
        self.assertEqual(result.problems, 1)
        self.assertEqual(result.stderr.count("\n"), 1)
        self.assertIn(f"1 constraint: unsupported type {PRISMATIC}", result.stderr)

    def test_world_attached_class_is_reported_despite_many_other_constraint_problems(self):
        skewed = Frame(columns=((2.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)))
        constraints = [hinge(1, 0, skewed, Frame())] * 6 + [ConstraintData(HINGE, 1, bhk.WORLD_BODY_ID)] * 2
        result = process_system(anchor_and_leaf(), [Pose(), Pose()], constraints)
        self.assertEqual(result.problems, 1)
        self.assertEqual(result.stderr.count("\n"), 1)
        self.assertIn(f"2 constraints ({HINGE}): attached to the world, not representable", result.stderr)

    def test_a_system_with_a_supported_class_and_a_defect_keeps_the_whole_nif_legacy(self):
        hinged = System(anchor_and_leaf(), [Pose(), Pose()], [ConstraintData(HINGE, 1, 0)])
        mixed = System(anchor_and_leaf(), [Pose(), Pose()],
                       [ConstraintData(HINGE, 1, 0), ConstraintData(PRISMATIC, 1, 0)])
        result = process_systems([hinged, mixed])
        self.assertNotIn("bodies", result.payload)
        self.assertIn("physics system 2 is not a complete ragdoll", result.stderr)


if __name__ == "__main__":
    unittest.main()
