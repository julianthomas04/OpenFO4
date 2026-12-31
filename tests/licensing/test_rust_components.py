"""The Rust toolchain ledger entries describe the pinned toolchain and carry matching licence evidence."""

import json
import re
import sys
import tomllib
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT / "tools" / "licensing"))
from artifact_safety import digest  # noqa: E402

LEDGER = REPO_ROOT / "tools/licensing/rust-components.json"
EVIDENCE_ROOT = "tools/licensing/licenses/native"


def pinned_version():
    toolchain = tomllib.loads((REPO_ROOT / "src/engine/rust-toolchain.toml").read_text(encoding="utf-8"))
    return toolchain["toolchain"]["channel"]


def ledger_components():
    return json.loads(LEDGER.read_text(encoding="utf-8-sig"))["components"]


def is_version(text, version):
    return re.search(rf"(?<!\d)(?<!\d\.){re.escape(version)}(?!\d)(?!\.\d)", text) is not None


class RustComponentsLedgerTests(unittest.TestCase):
    def test_every_component_is_described_at_the_pinned_version(self):
        pin = pinned_version()
        for component in ledger_components():
            distribution = component["origin"]["distribution"]
            for field in (component["version"], distribution["version"], distribution["url"]):
                with self.subTest(component=component["id"], field=field):
                    self.assertTrue(is_version(field, pin), f"{field!r} does not name Rust {pin}")

    def test_licence_files_live_in_the_evidence_directory_of_the_pinned_version(self):
        directory = f"{EVIDENCE_ROOT}/rust-{pinned_version()}"
        for component in ledger_components():
            for entry in component["licenseFiles"]:
                with self.subTest(component=component["id"], path=entry["path"]):
                    self.assertEqual(directory, entry["path"].rsplit("/", 1)[0])

    def test_licence_files_match_their_recorded_hashes(self):
        for component in ledger_components():
            for entry in component["licenseFiles"]:
                with self.subTest(component=component["id"], path=entry["path"]):
                    self.assertEqual(entry["sha256"], digest(REPO_ROOT / entry["path"]))
                    self.assertEqual(entry["sha256"], entry["installedOrigin"]["sha256"])


if __name__ == "__main__":
    unittest.main()
