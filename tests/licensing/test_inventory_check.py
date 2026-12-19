"""Behaviour of the release inventory check: which shipped dependencies and referenced inputs it rejects."""

import contextlib
import hashlib
import io
import json
import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT / "tools" / "licensing"))
import release  # noqa: E402

FIXTURES = Path(__file__).resolve().parent / "fixtures" / "release-graph"
LICENSE_BYTES = b"Permission is hereby granted, free of charge."


def component(ident, license_path=None, license_bytes=LICENSE_BYTES, role="development"):
    files = []
    if license_path:
        files = [{"path": license_path, "sha256": hashlib.sha256(license_bytes).hexdigest()}]
    return {"id": ident, "role": role, "licenseFiles": files, "sourceInputs": []}


class TempRepo(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.repo = Path(directory.name)
        (self.repo / "tools/licensing").mkdir(parents=True)
        (self.repo / "LICENSE").write_bytes(LICENSE_BYTES)


class InventoryCheckTests(TempRepo):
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

    def test_an_entry_without_path_or_hash_is_reported(self):
        malformed = component("cargo:serde/1.0.0")
        malformed["licenseFiles"] = [{"path": "LICENSE"}]
        malformed["sourceInputs"] = [{"sha256": hashlib.sha256(LICENSE_BYTES).hexdigest()}]
        self.write_ledger(malformed)
        self.assertEqual(["cargo:serde/1.0.0: entry lacks path/sha256"] * 2, self.problems(["cargo:serde/1.0.0"]))

    def test_license_files_extracted_from_a_source_archive_are_left_to_prepare(self):
        extracted = component("cargo:serde/1.0.0")
        extracted["licenseFiles"] = [{"path": "docs/COPYING", "sha256": "0" * 64,
                                      "fromSource": {"path": "build/cache/legal-sources/serde.tar.xz", "member": "COPYING"}}]
        self.write_ledger(extracted)
        self.assertEqual([], self.problems(["cargo:serde/1.0.0"]))

    def test_additional_sources_are_verified(self):
        supplemented = component("nuget:nifly/0.1.0")
        supplemented["sourceInputs"] = [{"path": "build/cache/legal-sources/nifly.zip", "sha256": "0" * 64,
                                         "additionalSources": [{"path": "LICENSE", "sha256": "0" * 64}]}]
        self.write_ledger(supplemented)
        (problem,) = self.problems(nuget_ids=["nuget:nifly/0.1.0"])
        self.assertIn("nuget:nifly/0.1.0: hash mismatch", problem)


class CheckCommandTests(TempRepo):
    def setUp(self):
        super().setUp()
        for project, program in release.RELEASE_PROJECTS:
            target = self.repo / project / "packages.release.lock.json"
            target.parent.mkdir(parents=True)
            shutil.copyfile(FIXTURES / f"{program}.packages.release.lock.json", target)
        cargo = mock.patch.object(release, "cargo_dependency_ids", return_value=set())
        self.cargo_ids = cargo.start()
        self.addCleanup(cargo.stop)

    def write_ledger(self, ids):
        path = self.repo / "tools/licensing/reviewed-packages.json"
        components = [component(ident, "LICENSE") for ident in sorted(ids)]
        path.write_text(json.dumps({"schema": 1, "components": components}), encoding="utf-8")

    def lock_path(self, program):
        project = {name: path for path, name in release.RELEASE_PROJECTS}[program]
        return self.repo / project / "packages.release.lock.json"

    def failure(self):
        with self.assertRaises(release.ReleaseError) as raised:
            release.check(self.repo)
        return str(raised.exception)

    def set_resolved_version(self, program, name, version):
        path = self.lock_path(program)
        lock = json.loads(path.read_text(encoding="utf-8"))
        for packages in lock["dependencies"].values():
            if name in packages:
                packages[name]["resolved"] = version
        path.write_text(json.dumps(lock), encoding="utf-8")

    def test_release_lock_ids_equal_the_package_set_of_a_win_x64_deps_json(self):
        published = set()
        for _, program in release.RELEASE_PROJECTS:
            published |= set(release.deps_packages(FIXTURES / f"{program}.deps.json"))
        self.assertEqual(8, len(published))
        self.assertEqual(published, release.nuget_lock_ids(self.repo))

    def test_a_fully_inventoried_lock_passes_and_reports_the_nuget_count(self):
        self.write_ledger(release.nuget_lock_ids(self.repo))
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            release.check(self.repo)
        self.assertIn("and 8 NuGet packages in the release lock files", output.getvalue())

    def test_a_removed_nuget_entry_fails_with_its_id(self):
        self.write_ledger(release.nuget_lock_ids(self.repo) - {"nuget:skiasharp/2.88.9"})
        self.assertEqual("Missing inventory: nuget:skiasharp/2.88.9", self.failure())

    def test_the_decoder_lock_is_checked_too(self):
        self.write_ledger(release.nuget_lock_ids(self.repo))
        self.set_resolved_version("Bink2Decoder", "Microsoft.NET.ILLink.Tasks", "8.0.33")
        self.assertEqual("Missing inventory: nuget:microsoft.net.illink.tasks/8.0.33", self.failure())

    def test_a_version_bump_in_the_lock_fails_with_the_new_id(self):
        self.write_ledger(release.nuget_lock_ids(self.repo))
        self.set_resolved_version("installer", "SkiaSharp", "2.88.10")
        self.assertEqual("Missing inventory: nuget:skiasharp/2.88.10", self.failure())

    def test_failure_lists_every_missing_dependency(self):
        self.write_ledger(release.nuget_lock_ids(self.repo))
        self.cargo_ids.return_value = {"cargo:a/1.0.0", "cargo:b/2.0.0"}
        self.assertEqual("Missing inventory: cargo:a/1.0.0\nMissing inventory: cargo:b/2.0.0", self.failure())

    def test_a_missing_release_lock_fails(self):
        self.write_ledger(set())
        self.lock_path("Bink2Decoder").unlink()
        self.assertIn("Missing release lock file", self.failure())

    def test_an_unsupported_lock_format_fails(self):
        self.write_ledger(set())
        self.lock_path("installer").write_text('{"version": 2, "dependencies": {}}', encoding="utf-8")
        self.assertIn("Unsupported NuGet lock file", self.failure())

    def test_an_unresolved_package_fails(self):
        self.write_ledger(set())
        self.lock_path("installer").write_text(
            '{"version": 1, "dependencies": {"net8.0": {"SkiaSharp": {"type": "Transitive"}}}}', encoding="utf-8")
        self.assertIn("Unresolved package SkiaSharp", self.failure())


class PreparePackageSelectionTests(TempRepo):
    def test_prepare_ships_only_packages_with_win_x64_assets(self):
        for project, program in release.RELEASE_PROJECTS:
            target = self.repo / project / f"bin/Release/net8.0/win-x64/{program}.deps.json"
            target.parent.mkdir(parents=True)
            shutil.copyfile(FIXTURES / f"{program}.deps.json", target)
        self.assertEqual({"nuget:avalonia/11.3.22", "nuget:skiasharp/2.88.9", "nuget:skiasharp.nativeassets.win32/2.88.9"},
                         release.nuget_dependency_ids(self.repo))


class PackageComponentsTests(TempRepo):
    def setUp(self):
        super().setUp()
        (self.repo / "tools/licensing/source-curation.json").write_text(
            '{"sourceFilters": [], "materializedLinks": []}', encoding="utf-8")
        for name, ids in (("cargo_dependency_ids", {"cargo:a/1.0.0"}), ("nuget_dependency_ids", {"nuget:b/2.0.0"})):
            patcher = mock.patch.object(release, name, return_value=ids)
            patcher.start()
            self.addCleanup(patcher.stop)

    def write_ledger(self, *components):
        path = self.repo / "tools/licensing/reviewed-packages.json"
        path.write_text(json.dumps({"schema": 1, "components": list(components)}), encoding="utf-8")

    def test_every_shipped_component_is_staged_as_runtime(self):
        self.write_ledger(component("cargo:a/1.0.0"), component("nuget:B/2.0.0"), component("cargo:unused/1.0.0"),
                          component("native:tool", role="runtime"), component("native:dev-only"))
        staged = release.package_components(self.repo)
        self.assertEqual(["cargo:a/1.0.0", "nuget:B/2.0.0", "native:tool"], [entry["id"] for entry in staged])
        self.assertEqual({"runtime"}, {entry["role"] for entry in staged})

    def test_an_unreviewed_dependency_stops_preparation(self):
        self.write_ledger(component("cargo:a/1.0.0"))
        with self.assertRaisesRegex(release.ReleaseError, "^Add license/source inventory for dependencies: nuget:b/2.0.0$"):
            release.package_components(self.repo)


class CargoDependencyTests(unittest.TestCase):
    TREE = ("openfo4 v0.3.0 (E:\\games v2\\src\\engine)\n"
            "serde v1.0.228\n"
            "serde_derive v1.0.228 (proc-macro)\n"
            "serde v1.0.228 (*)\n"
            "\n"
            "windows-sys v0.59.0\n")

    def test_the_windows_tree_yields_each_package_once(self):
        with mock.patch.object(release.subprocess, "check_output", return_value=self.TREE) as cargo_tree:
            ids = release.cargo_dependency_ids(Path("repo"))
        self.assertEqual({"cargo:openfo4/0.3.0", "cargo:serde/1.0.228", "cargo:serde_derive/1.0.228", "cargo:windows-sys/0.59.0"},
                         ids)
        self.assertIn("x86_64-pc-windows-msvc", cargo_tree.call_args.args[0])


if __name__ == "__main__":
    unittest.main()
