"""Behaviour of the release inventory check: which shipped dependencies and referenced inputs it rejects."""

import hashlib
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT / "tools" / "licensing"))
import release  # noqa: E402

LICENSE_BYTES = b"Permission is hereby granted, free of charge."


def component(ident, license_path=None, license_bytes=LICENSE_BYTES, role="development"):
    files = []
    if license_path:
        files = [{"path": license_path, "sha256": hashlib.sha256(license_bytes).hexdigest()}]
    return {"id": ident, "role": role, "licenseFiles": files, "sourceInputs": []}


class InventoryCheckTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.repo = Path(directory.name)
        (self.repo / "tools/licensing").mkdir(parents=True)
        (self.repo / "LICENSE").write_bytes(LICENSE_BYTES)

    def write_ledger(self, *components):
        path = self.repo / "tools/licensing/reviewed-packages.json"
        path.write_text(json.dumps({"schema": 1, "components": list(components)}), encoding="utf-8")

    def problems(self, cargo_ids=(), nuget_ids=()):
        return release.inventory_problems(self.repo, set(cargo_ids), set(nuget_ids))

    def test_inventoried_dependencies_pass(self):
        self.write_ledger(component("cargo:serde/1.0.0", "LICENSE"), component("nuget:avalonia", "LICENSE"))
        self.assertEqual([], self.problems(["cargo:serde/1.0.0"], ["nuget:avalonia"]))

    def test_missing_dependencies_are_all_listed(self):
        self.write_ledger(component("cargo:serde/1.0.0", "LICENSE"))
        self.assertEqual(["Missing inventory: cargo:log/0.4.0", "Missing inventory: cargo:serde/2.0.0",
                          "Missing inventory: nuget:newpackage"],
                         self.problems(["cargo:serde/1.0.0", "cargo:serde/2.0.0", "cargo:log/0.4.0"], ["nuget:newpackage"]))

    def test_a_different_version_is_not_inventoried(self):
        self.write_ledger(component("cargo:serde/1.0.0", "LICENSE"))
        self.assertEqual(["Missing inventory: cargo:serde/1.0.1"], self.problems(["cargo:serde/1.0.1"]))

    def test_nuget_ids_match_case_insensitively(self):
        self.write_ledger(component("nuget:SkiaSharp", "LICENSE"))
        self.assertEqual([], self.problems(nuget_ids=["nuget:skiasharp"]))

    def test_workspace_crates_and_the_shared_runtime_need_no_inventory(self):
        self.write_ledger()
        self.assertEqual([], self.problems(["cargo:openfo4/0.3.0"], ["nuget:microsoft.netcore.app.runtime.win-x64"]))

    def test_inventory_for_dependencies_that_are_not_shipped_is_ignored(self):
        self.write_ledger(component("cargo:unused/1.0.0", "missing/LICENSE"))
        self.assertEqual([], self.problems())

    def test_changed_license_bytes_are_reported(self):
        self.write_ledger(component("cargo:serde/1.0.0", "LICENSE", license_bytes=b"older text"))
        (problem,) = self.problems(["cargo:serde/1.0.0"])
        self.assertIn("cargo:serde/1.0.0: hash mismatch", problem)

    def test_a_missing_license_file_is_reported(self):
        self.write_ledger(component("cargo:serde/1.0.0", "docs/LICENSE"))
        (problem,) = self.problems(["cargo:serde/1.0.0"])
        self.assertIn("cargo:serde/1.0.0: missing", problem)

    def test_inputs_that_prepare_downloads_later_are_not_required(self):
        self.write_ledger(component("cargo:serde/1.0.0", "build/cache/legal-sources/serde.crate"))
        self.assertEqual([], self.problems(["cargo:serde/1.0.0"]))

    def test_a_nonportable_input_path_is_reported(self):
        self.write_ledger(component("cargo:serde/1.0.0", "C:/Users/someone/LICENSE"))
        (problem,) = self.problems(["cargo:serde/1.0.0"])
        self.assertIn("Nonportable input path", problem)


class CheckCommandTests(unittest.TestCase):
    def test_failure_lists_every_missing_dependency(self):
        with tempfile.TemporaryDirectory() as directory:
            repo = Path(directory)
            (repo / "tools/licensing").mkdir(parents=True)
            (repo / "tools/licensing/reviewed-packages.json").write_text('{"schema": 1, "components": []}', encoding="utf-8")
            with mock.patch.object(release, "cargo_dependency_ids", return_value={"cargo:a/1.0.0", "cargo:b/2.0.0"}):
                with self.assertRaises(release.ReleaseError) as raised:
                    release.check(repo)
        self.assertEqual("Missing inventory: cargo:a/1.0.0\nMissing inventory: cargo:b/2.0.0", str(raised.exception))

    def test_package_preparation_rejects_missing_inventory_with_the_same_message(self):
        with self.assertRaisesRegex(release.ReleaseError, "Add license/source inventory for dependencies: cargo:a/1.0.0, cargo:b/2.0.0"):
            release.require_reviewed({"cargo:b/2.0.0", "cargo:a/1.0.0"}, [])


if __name__ == "__main__":
    unittest.main()
