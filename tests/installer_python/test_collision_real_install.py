"""Compressed-mesh materials of real meshes, read straight from the Fallout 4 install named by OPENFO4_FO4_PATH
(the archives are read, nothing is converted or written to the repository). Skipped when the variable is unset."""

import contextlib
import io
import json
import os
import struct
import sys
import tempfile
import unittest
import zlib
from pathlib import Path
from typing import Dict, Optional

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT / "src" / "installer" / "python"))
import fo4_collision_worker as worker  # noqa: E402

MESH_ARCHIVES = ("Fallout4 - Meshes.ba2", "Fallout4 - MeshesExtra.ba2")
BA2_HEADER = struct.Struct("<4sI4sIQ")
BA2_GENERAL_ENTRY = struct.Struct("<IIIIQIII")

WOOD = 0x1DD9C611
STONE = 0xDF02F237
METAL = 0x064003D4
DIRT = 0xB9233EAA
DIRT_MUD = 0x58987081
DIRT_STAIRS = 0x4FE3937B
METAL_LIGHT = 0xE538F7DB
WOOD_HEAVY = 0xCF81E009


def read_general_ba2_entries(archive: Path, wanted: set) -> Dict[str, bytes]:
    found: Dict[str, bytes] = {}
    with archive.open("rb") as stream:
        _, _, kind, count, names_offset = BA2_HEADER.unpack(stream.read(BA2_HEADER.size))
        if kind != b"GNRL":
            return found
        entries = [BA2_GENERAL_ENTRY.unpack(stream.read(BA2_GENERAL_ENTRY.size)) for _ in range(count)]
        stream.seek(names_offset)
        names = []
        for _ in range(count):
            (length,) = struct.unpack("<H", stream.read(2))
            names.append(stream.read(length).decode().lower().replace("\\", "/"))
        for name, entry in zip(names, entries):
            if name in wanted:
                stream.seek(entry[4])
                packed, unpacked = entry[5], entry[6]
                raw = stream.read(packed or unpacked)
                found[name] = zlib.decompress(raw) if packed else raw
    return found


@unittest.skipUnless(os.environ.get("OPENFO4_FO4_PATH"), "OPENFO4_FO4_PATH names no Fallout 4 install.")
class RealMeshMaterialTests(unittest.TestCase):
    PROOF_MESHES = {
        "single material static (fence post)": ("meshes/setdressing/fencesgrates/wroughtiron/fencewipostlarge01.nif", {STONE}),
        "single material wall kit": ("meshes/interiors/building/woodb/med_wallkit/bldwoodbmdwallbotalcove02.nif", {WOOD}),
        "precombined object collision": ("meshes/precombined/000503c6_b18d3078_oc.nif", {METAL}),
        "precombined physics (nine entries)": ("meshes/precombined/0000e6ae_physics.nif",
                                                {WOOD, STONE, METAL, DIRT, DIRT_MUD, DIRT_STAIRS, METAL_LIGHT, WOOD_HEAVY}),
        "static collection": ("meshes/scol/fallout4.esm/cm00030fbe.nif", {DIRT_STAIRS, STONE, DIRT}),
    }

    @classmethod
    def setUpClass(cls):
        data_dir = Path(os.environ["OPENFO4_FO4_PATH"]) / "Data"
        wanted = {name for name, _ in cls.PROOF_MESHES.values()}
        cls.nifs: Dict[str, bytes] = {}
        for archive in MESH_ARCHIVES:
            cls.nifs.update(read_general_ba2_entries(data_dir / archive, wanted - set(cls.nifs)))

    def trimesh_materials(self, name: str) -> Optional[set]:
        with tempfile.TemporaryDirectory() as folder:
            nif = Path(folder) / "mesh.nif"
            sidecar = Path(folder) / "mesh.col.json"
            nif.write_bytes(self.nifs[name])
            worker.process_nif(nif, sidecar)
            shapes = json.loads(sidecar.read_text())["shapes"]
        return {shape["material"] for shape in shapes if shape["type"] == "trimesh"}

    def test_every_proof_mesh_resolves_to_the_materials_of_its_entry_table(self):
        for label, (name, expected) in self.PROOF_MESHES.items():
            with self.subTest(label):
                self.assertIn(name, self.nifs)
                self.assertEqual(self.trimesh_materials(name), expected)


@unittest.skipUnless(os.environ.get("OPENFO4_FO4_PATH"), "OPENFO4_FO4_PATH names no Fallout 4 install.")
class RealPlainHingeTests(unittest.TestCase):
    """The plain hinge layout against real meshes, which the synthetic packfile cannot prove: a reader at wrong frame
    offsets gives pivots that do not meet. The list is every mesh whose physics system names the plain hinge class and no
    other constraint class, as found by scanning all meshes of the game; the scan is rerun when the hinge reader changes, to
    confirm the list is complete. Every count is read from the packfile."""

    HINGE_ONLY_MESHES = (
        "meshes/interiors/vault/rooms/v111gearroomgate02.nif",
        "meshes/interiors/vault/vault111/rooms/v111gearroomgate01.nif",
        "meshes/setdressing/lightfixtures/mirrorball.nif",
        "meshes/setdressing/lightfixtures/workshopceilingfanlight01.nif",
    )

    @classmethod
    def setUpClass(cls):
        data_dir = Path(os.environ["OPENFO4_FO4_PATH"]) / "Data"
        nifs: Dict[str, bytes] = {}
        cls.archives: Dict[str, str] = {}
        for archive in MESH_ARCHIVES:
            found = read_general_ba2_entries(data_dir / archive, set(cls.HINGE_ONLY_MESHES) - set(nifs))
            cls.archives.update({name: archive for name in found})
            nifs.update(found)
        cls.systems: Dict[str, list] = {}
        cls.sidecars: Dict[str, dict] = {}
        cls.reports: Dict[str, str] = {}
        for name in cls.HINGE_ONLY_MESHES:
            cls.systems[name] = cls.physics_systems(nifs[name])
            with tempfile.TemporaryDirectory() as folder, contextlib.redirect_stderr(io.StringIO()) as stderr:
                nif = Path(folder) / "mesh.nif"
                sidecar = Path(folder) / "mesh.col.json"
                nif.write_bytes(nifs[name])
                worker.process_nif(nif, sidecar)
                cls.sidecars[name] = json.loads(sidecar.read_text())
            cls.reports[name] = stderr.getvalue()

    @staticmethod
    def physics_systems(nif_bytes: bytes) -> list:
        blocks, _ = worker.bhk._parse_nif_blocks(nif_bytes)
        pids = sorted({pid for _, pid in worker.bhk._resolve_collision_physics_pairs(blocks)})
        blobs = [blocks[pid]["blob"] for pid in pids]
        return [worker.bhk.parse_physics_system_bodies(blob if blob.startswith(worker.bhk.HAVOK_MAGIC) else blob[4:])
                for blob in blobs]

    def test_every_listed_mesh_holds_plain_hinges_only(self):
        for name, systems in self.systems.items():
            with self.subTest(name):
                self.assertTrue(systems)
                for system in systems:
                    self.assertTrue(system.constraints)
                    self.assertEqual({c.kind for c in system.constraints}, {"hinge"})
                    self.assertEqual(system.problems, [])

    def test_every_listed_mesh_is_articulated_with_one_hinge_entry_per_plain_hinge_and_no_report(self):
        for name, systems in self.systems.items():
            bodies = sum(len(system.motions) for system in systems)
            hinges = sum(len(system.constraints) for system in systems)
            print(f"plain hinge, articulated: {name} (from {self.archives[name]}): {bodies} bodies, {hinges} hinges", file=sys.stderr)
            with self.subTest(name):
                sidecar = self.sidecars[name]
                self.assertEqual(sidecar["version"], 2)
                self.assertEqual(len(sidecar["bodies"]), bodies)
                self.assertEqual([c["type"] for c in sidecar["constraints"]], ["hinge"] * hinges)
                self.assertEqual(self.reports[name], "")

NAVCUT_LAYER = 49  # bhkRigidBody layer L_NAVCUT, https://ck.uesp.net/wiki/NAVCUT (not in third_party/pynifly)
JUNK_WALL_DOOR = "meshes/setdressing/junkwalls/junkwalldoor01.nif"
NAVCUT_NODES = ("c_navcut01", "c_navcut02", "c_navcut03")


@unittest.skipUnless(os.environ.get("OPENFO4_FO4_PATH"), "OPENFO4_FO4_PATH names no Fallout 4 install.")
class RealShapeLayerTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        data_dir = Path(os.environ["OPENFO4_FO4_PATH"]) / "Data"
        nifs: Dict[str, bytes] = {}
        for archive in MESH_ARCHIVES:
            nifs.update(read_general_ba2_entries(data_dir / archive, {JUNK_WALL_DOOR} - set(nifs)))
        with tempfile.TemporaryDirectory() as folder:
            nif = Path(folder) / "mesh.nif"
            sidecar = Path(folder) / "mesh.col.json"
            nif.write_bytes(nifs[JUNK_WALL_DOOR])
            worker.process_nif(nif, sidecar)
            cls.shapes = json.loads(sidecar.read_text())["shapes"]

    def test_the_navcut_shapes_carry_the_navcut_layer(self):
        navcut = {shape["node"].lower(): shape for shape in self.shapes if shape["node"].lower() in NAVCUT_NODES}
        self.assertEqual(sorted(navcut), sorted(NAVCUT_NODES))
        self.assertEqual({shape["layer"] for shape in navcut.values()}, {NAVCUT_LAYER})

    def test_the_wall_trimesh_does_not_carry_the_navcut_layer(self):
        walls = [shape for shape in self.shapes if shape["type"] == "trimesh" and shape["node"].lower() not in NAVCUT_NODES]
        self.assertTrue(walls)
        for wall in walls:
            self.assertIn("layer", wall)
            self.assertNotEqual(wall["layer"], NAVCUT_LAYER)



@unittest.skipUnless(os.environ.get("OPENFO4_FO4_PATH"), "OPENFO4_FO4_PATH names no Fallout 4 install.")
class RealConvexRadiusTests(unittest.TestCase):
    """The radius offset read by the decoder against real hulls, which the synthetic packfile cannot prove: a wrong
    offset reads a float of the hull data (a plane or a vertex) instead. The Havok radius of an item hull is 1 cm for
    most items and 0.1 m at most (surveyed over 35 item meshes)."""

    FUSE = "meshes/props/fuse01.nif"
    NUKA_BOTTLE = "meshes/props/nukacolabottleempty.nif"
    SURVEYED_MAX_RADIUS = 0.1 * worker.S
    ONE_CENTIMETRE = 0.01 * worker.S

    @classmethod
    def setUpClass(cls):
        data_dir = Path(os.environ["OPENFO4_FO4_PATH"]) / "Data"
        wanted = {cls.FUSE, cls.NUKA_BOTTLE}
        nifs: Dict[str, bytes] = {}
        for archive in MESH_ARCHIVES:
            nifs.update(read_general_ba2_entries(data_dir / archive, wanted - set(nifs)))
        cls.radii: Dict[str, list] = {}
        for name in wanted:
            with tempfile.TemporaryDirectory() as folder:
                nif = Path(folder) / "mesh.nif"
                sidecar = Path(folder) / "mesh.col.json"
                nif.write_bytes(nifs[name])
                worker.process_nif(nif, sidecar)
                shapes = json.loads(sidecar.read_text())["shapes"]
            cls.radii[name] = [shape["convex_radius"] for shape in shapes if shape["type"] == "convex"]

    def test_every_item_hull_has_a_radius_within_the_surveyed_range(self):
        for name, radii in self.radii.items():
            with self.subTest(name):
                self.assertTrue(radii)
                for radius in radii:
                    self.assertGreater(radius, 0.0)
                    self.assertLessEqual(radius, self.SURVEYED_MAX_RADIUS)

    def test_the_fuse_hull_is_one_centimetre_rounded(self):
        self.assertEqual(len(self.radii[self.FUSE]), 1)
        self.assertAlmostEqual(self.radii[self.FUSE][0], self.ONE_CENTIMETRE, places=3)

    def test_the_bottle_hulls_are_one_centimetre_rounded(self):
        for radius in self.radii[self.NUKA_BOTTLE]:
            self.assertAlmostEqual(radius, self.ONE_CENTIMETRE, places=3)


GAME_UNITS_PER_OUTPUT_UNIT = 10.0  # the engine scale is 0.1: one sidecar unit is ten game units
STAIRS = "meshes/landscape/roads/sanctuary/sancstairs01.nif"
COFFEE_TABLE = "meshes/setdressing/moderndomestic/moderndomesticcoffeetable01.nif"
SCALED_SCOL = "meshes/scol/fallout4.esm/cm00231330.nif"
L_STATIC = 1


def nif_local_bounds(shapes) -> list:
    """[(min, max)] per NIF axis, game units, of every vertex of `shapes` (output axes are (x, z, -y))."""
    points = [(x * GAME_UNITS_PER_OUTPUT_UNIT, -z * GAME_UNITS_PER_OUTPUT_UNIT, y * GAME_UNITS_PER_OUTPUT_UNIT)
              for shape in shapes for x, y, z in shape["vertices"]]
    return [(min(p[axis] for p in points), max(p[axis] for p in points)) for axis in range(3)]


@unittest.skipUnless(os.environ.get("OPENFO4_FO4_PATH"), "OPENFO4_FO4_PATH names no Fallout 4 install.")
class RealCompoundPlacementTests(unittest.TestCase):
    """Compound children where Havok places them: the owning node's world transform applied to R * v + t / s. The
    expected bounds are that rule's, checked against each NIF's visual mesh (BSTriShapes) before they were pinned;
    the coffee table's were predicted from the Havok data before its visual mesh was read."""

    @classmethod
    def setUpClass(cls):
        data_dir = Path(os.environ["OPENFO4_FO4_PATH"]) / "Data"
        wanted = {STAIRS, COFFEE_TABLE, SCALED_SCOL}
        nifs: Dict[str, bytes] = {}
        for archive in MESH_ARCHIVES:
            nifs.update(read_general_ba2_entries(data_dir / archive, wanted - set(nifs)))
        cls.shapes: Dict[str, list] = {}
        for name in wanted:
            with tempfile.TemporaryDirectory() as folder:
                nif = Path(folder) / "mesh.nif"
                sidecar = Path(folder) / "mesh.col.json"
                nif.write_bytes(nifs[name])
                worker.process_nif(nif, sidecar)
                cls.shapes[name] = json.loads(sidecar.read_text())["shapes"]

    def assertBoundsNear(self, actual, expected, tolerance):
        for axis, ((low, high), (want_low, want_high)) in enumerate(zip(actual, expected)):
            with self.subTest(axis="xyz"[axis]):
                self.assertAlmostEqual(low, want_low, delta=tolerance)
                self.assertAlmostEqual(high, want_high, delta=tolerance)

    def test_the_stairs_steps_lie_under_the_visual_steps_and_carry_the_compound_layer(self):
        # Visual stairs: x -258..8, y -96..96, z -16..50; the steps mesh is the compound's translated instance.
        steps = [s for s in self.shapes[STAIRS] if s["type"] == "trimesh" and s["node"] == "SancStairs01"]
        self.assertTrue(steps)
        self.assertBoundsNear(nif_local_bounds(steps), [(-256.0, 0.0), (-88.0, 88.0), (-16.0, 48.0)], 2.0)
        self.assertEqual({s["layer"] for s in steps}, {L_STATIC})

    def test_the_coffee_table_has_one_leg_at_each_corner_on_the_floor(self):
        predicted_legs = {(False, True): [(-46.7, -23.4), (11.1, 20.8), (0.0, 21.1)],
                          (False, False): [(-46.7, -23.4), (-21.7, -12.1), (0.0, 21.1)],
                          (True, True): [(23.8, 47.1), (11.1, 20.8), (-0.2, 19.9)],
                          (True, False): [(23.9, 47.3), (-21.8, -12.1), (-0.3, 19.8)]}
        legs = [nif_local_bounds([s]) for s in self.shapes[COFFEE_TABLE] if s["type"] == "trimesh"]
        corners = {(leg[0][0] > 0.0, leg[1][0] > 0.0): leg for leg in legs}
        self.assertEqual((len(legs), sorted(corners)), (4, sorted(predicted_legs)))
        for corner, predicted in predicted_legs.items():
            with self.subTest(corner=corner):
                self.assertBoundsNear(corners[corner], predicted, 3.0)
        lowest = min(nif_local_bounds([s])[2][0] for s in self.shapes[COFFEE_TABLE] if "vertices" in s)
        self.assertAlmostEqual(lowest, -0.3, delta=1.0)
        self.assertEqual({s["layer"] for s in self.shapes[COFFEE_TABLE]}, {L_STATIC})

    def test_the_scaled_pistol_s_translation_is_scaled_by_the_node_only_once(self):
        # The pistol's instances have scale 1.25 and a translation; visual pistol y -18.0..3.2. The node scaling the
        # raw translation again would put it at y -21.9..0.7.
        pistol = [s for s in self.shapes[SCALED_SCOL] if s["node"] == "LoadScreenLaserPistol01"]
        self.assertTrue(pistol)
        (low, high) = nif_local_bounds(pistol)[1]
        self.assertAlmostEqual(low, -18.1, delta=1.0)
        self.assertAlmostEqual(high, 2.3, delta=1.0)
        self.assertTrue(all("layer" in s for s in self.shapes[SCALED_SCOL]))


MUSEUM = "meshes/architecture/unique/concordmuseum01.nif"
MUSEUM_NODE = "ConcordMuseum01"
# The museum's visual mesh (its BSTriShapes) spans these NIF-local bounds in game units.
MUSEUM_VISUAL_BOUNDS = [(-923.5, 923.5), (-1401.0, 1304.0), (-259.5, 1233.0)]


@unittest.skipUnless(os.environ.get("OPENFO4_FO4_PATH"), "OPENFO4_FO4_PATH names no Fallout 4 install.")
class RealMuseumOfFreedomTests(unittest.TestCase):
    """The Museum of Freedom in Concord: its walls are compressed meshes inside a compound, each placed by an instance
    translation. Dropping that translation put them 704 units along y off the building."""

    @classmethod
    def setUpClass(cls):
        data_dir = Path(os.environ["OPENFO4_FO4_PATH"]) / "Data"
        nifs: Dict[str, bytes] = {}
        for archive in MESH_ARCHIVES:
            nifs.update(read_general_ba2_entries(data_dir / archive, {MUSEUM} - set(nifs)))
        with tempfile.TemporaryDirectory() as folder:
            nif = Path(folder) / "mesh.nif"
            sidecar = Path(folder) / "mesh.col.json"
            nif.write_bytes(nifs[MUSEUM])
            worker.process_nif(nif, sidecar)
            shapes = json.loads(sidecar.read_text())["shapes"]
        cls.walls = [s for s in shapes if s["type"] == "trimesh" and s["node"] == MUSEUM_NODE]

    def test_every_wall_mesh_lies_within_the_visual_building_and_carries_the_static_layer(self):
        self.assertEqual(len(self.walls), 8)
        for wall in self.walls:
            with self.subTest(vertices=len(wall["vertices"])):
                for (low, high), (visual_low, visual_high) in zip(nif_local_bounds([wall]), MUSEUM_VISUAL_BOUNDS):
                    self.assertGreaterEqual(low, visual_low - 10.0)
                    self.assertLessEqual(high, visual_high + 10.0)
                self.assertEqual(wall.get("layer"), L_STATIC)

    def test_the_largest_wall_mesh_spans_the_visual_building(self):
        largest = max(self.walls, key=lambda wall: len(wall["vertices"]))
        for axis, ((low, high), (visual_low, visual_high)) in enumerate(zip(nif_local_bounds([largest]),
                                                                            MUSEUM_VISUAL_BOUNDS)):
            with self.subTest(axis="xyz"[axis]):
                self.assertAlmostEqual(low, visual_low, delta=8.0)
                self.assertAlmostEqual(high, visual_high, delta=8.0)


if __name__ == "__main__":
    unittest.main()
