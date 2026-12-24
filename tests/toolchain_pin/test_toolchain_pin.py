"""Behaviour of the toolchain pin check: which workflow toolchain installs it accepts and which it rejects."""

import sys
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT / "tools" / "toolchain_pin"))
import toolchain_pin  # noqa: E402

PINNED = "1.101.0"


class TempRepo(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.write("src/engine/rust-toolchain.toml", f'[toolchain]\nchannel = "{PINNED}"\ncomponents = ["rustfmt"]\n')

    def write(self, relative, text):
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def workflow(self, name, *steps):
        self.write(f".github/workflows/{name}", "jobs:\n  build:\n    steps:\n" + "".join(f"      {step}\n" for step in steps))

    def problems(self):
        return toolchain_pin.pin_problems(self.root)


class PinCheckTests(TempRepo):
    def test_the_repository_workflows_use_the_pinned_toolchain(self):
        self.assertEqual([], toolchain_pin.pin_problems(REPO_ROOT))

    def test_matching_action_ref_passes(self):
        self.workflow("ci.yml", f"- uses: dtolnay/rust-toolchain@{PINNED}")
        self.assertEqual([], self.problems())

    def test_a_different_action_ref_names_file_line_and_both_versions(self):
        self.workflow("ci.yml", "- uses: actions/checkout@v7", "- uses: dtolnay/rust-toolchain@1.99.1")
        self.assertEqual(["ci.yml:5: pins Rust 1.99.1 but src/engine/rust-toolchain.toml pins 1.101.0"],
                         [problem.replace(".github/workflows/", "") for problem in self.problems()])

    def test_every_disagreeing_file_is_reported(self):
        self.workflow("a.yml", "- uses: dtolnay/rust-toolchain@1.99.1")
        self.workflow("b.yml", "- uses: dtolnay/rust-toolchain@1.98.0")
        self.assertEqual(2, len(self.problems()))

    def test_a_floating_action_ref_is_an_error(self):
        self.workflow("ci.yml", "- uses: dtolnay/rust-toolchain@stable")
        self.assertEqual(1, len(self.problems()))
        self.assertIn("unrecognised toolchain 'stable'", self.problems()[0])

    def test_a_toolchain_input_must_match(self):
        self.workflow("ci.yml", f"- uses: dtolnay/rust-toolchain@{PINNED}", "  with:", "    toolchain: 1.99.1")
        self.assertIn("ci.yml:6: pins Rust 1.99.1", self.problems()[0])

    def test_an_expression_as_toolchain_is_an_error(self):
        self.workflow("ci.yml", "- run: rustup default ${{ matrix.rust }}")
        self.assertIn("unrecognised toolchain '${{'", self.problems()[0])

    def test_rustup_commands_must_match(self):
        self.workflow("ci.yml", f"- run: rustup toolchain install {PINNED}", "- run: rustup default 1.99.1")
        self.assertEqual(1, len(self.problems()))
        self.assertIn("ci.yml:5", self.problems()[0])

    def test_rustup_commands_that_do_not_choose_a_toolchain_are_ignored(self):
        self.workflow("ci.yml", "- run: rustup component add llvm-tools-preview")
        self.assertEqual([], self.problems())

    def test_the_rustup_toolchain_variable_must_match(self):
        self.workflow("ci.yml", "- run: cargo test", "  env:", "    RUSTUP_TOOLCHAIN: stable")
        self.assertIn("unrecognised toolchain 'stable'", self.problems()[0])

    def test_a_cargo_toolchain_override_must_match(self):
        self.workflow("ci.yml", "- run: cargo +nightly fmt")
        self.assertIn("unrecognised toolchain 'nightly'", self.problems()[0])

    def test_forms_that_cannot_be_pinned_are_errors(self):
        self.workflow("a.yml", "- uses: actions-rs/toolchain@v1")
        self.workflow("b.yml", "- run: rustup update")
        self.assertEqual(2, len(self.problems()))
        self.assertTrue(all("cannot be pinned" in problem for problem in self.problems()))

    def test_commented_out_toolchains_are_ignored(self):
        self.workflow("ci.yml", "# - uses: dtolnay/rust-toolchain@stable")
        self.assertEqual([], self.problems())

    def test_the_canary_workflow_may_track_current_stable(self):
        self.workflow("rust-canary.yml", "- uses: dtolnay/rust-toolchain@stable", "  env:", "    RUSTUP_TOOLCHAIN: stable")
        self.assertEqual([], self.problems())

    def test_only_the_canary_workflow_is_exempt(self):
        self.workflow("other.yml", "- uses: dtolnay/rust-toolchain@stable")
        self.assertEqual(1, len(self.problems()))

    def test_a_floating_channel_in_the_toolchain_file_is_an_error(self):
        self.write("src/engine/rust-toolchain.toml", '[toolchain]\nchannel = "stable"\n')
        with self.assertRaisesRegex(toolchain_pin.PinError, "exact version"):
            self.problems()

    def test_a_missing_toolchain_file_is_an_error(self):
        (self.root / "src/engine/rust-toolchain.toml").unlink()
        with self.assertRaisesRegex(toolchain_pin.PinError, "cannot read"):
            self.problems()

    def test_a_missing_workflows_directory_is_an_error(self):
        with self.assertRaisesRegex(toolchain_pin.PinError, "does not exist"):
            self.problems()


if __name__ == "__main__":
    unittest.main()
