"""Behaviour of the toolchain pin check: which workflow toolchain installs it accepts and which it rejects."""

import contextlib
import io
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path
from unittest import mock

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

    def steps(self, relative, *steps):
        self.write(relative, "jobs:\n  build:\n    steps:\n" + "".join(f"      {step}\n" for step in steps))

    def workflow(self, name, *steps):
        self.steps(f".github/workflows/{name}", *steps)

    def action(self, directory, name, *steps):
        self.steps(f".github/actions/{directory}/{name}", *steps)

    def problems(self):
        return toolchain_pin.pin_problems(self.root)

    def workflow_problems(self):
        return [problem.replace(".github/workflows/", "") for problem in self.problems()]

    def assert_pin_error(self, message_pattern, cause_type=None):
        with self.assertRaisesRegex(toolchain_pin.PinError, message_pattern) as raised:
            self.problems()
        self.assertIsInstance(raised.exception.__cause__, cause_type or type(None))

    def run_main(self):
        stdout, stderr = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            code = toolchain_pin.main(["--root", str(self.root)])
        return code, stdout.getvalue(), stderr.getvalue()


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

    def test_a_quoted_action_ref_is_checked(self):
        for quote in ("'", '"'):
            with self.subTest(quote=quote):
                self.workflow("ci.yml", f"- uses: {quote}dtolnay/rust-toolchain@stable{quote}")
                self.assertIn("unrecognised toolchain 'stable'", self.problems()[0])

    def test_a_quoted_action_ref_with_the_pinned_version_passes(self):
        self.workflow("ci.yml", f"- uses: 'dtolnay/rust-toolchain@{PINNED}'")
        self.assertEqual([], self.problems())

    def test_rustup_run_must_match(self):
        self.workflow("ci.yml", "- run: rustup run stable cargo test", "- run: rustup run 1.99.1 cargo test")
        problems = self.problems()
        self.assertEqual(2, len(problems))
        self.assertIn("ci.yml:4: unrecognised toolchain 'stable'", problems[0])
        self.assertIn("ci.yml:5: pins Rust 1.99.1", problems[1])

    def test_rustup_toolchain_add_must_match(self):
        self.workflow("ci.yml", "- run: rustup toolchain add nightly")
        self.assertIn("unrecognised toolchain 'nightly'", self.problems()[0])

    def test_rustc_and_cargo_toolchain_overrides_must_match(self):
        self.workflow("ci.yml", "- run: rustc +1.99.1 -V", "- run: cargo +1.98.0 fmt", f"- run: cargo +{PINNED} test")
        problems = self.problems()
        self.assertEqual(2, len(problems))
        self.assertIn("ci.yml:4: pins Rust 1.99.1", problems[0])
        self.assertIn("ci.yml:5: pins Rust 1.98.0", problems[1])

    def test_a_rustup_toolchain_override_must_match(self):
        self.workflow("ci.yml", "- run: rustup +nightly component add rustfmt")
        self.assertIn("ci.yml:4: unrecognised toolchain 'nightly'", self.problems()[0])

    def test_the_rustup_toolchain_variable_is_judged_in_every_assignment_form(self):
        assignments = {
            "RUSTUP_TOOLCHAIN=stable cargo test": "unrecognised toolchain 'stable'",
            "$env:RUSTUP_TOOLCHAIN = 'stable'": "unrecognised toolchain 'stable'",
            '$env:RUSTUP_TOOLCHAIN="1.99.1"; cargo test': "pins Rust 1.99.1",
            f"RUSTUP_TOOLCHAIN='{PINNED}' cargo test": None,
            "RUSTUP_TOOLCHAIN=1.99.1; cargo test": "pins Rust 1.99.1",
            f"RUSTUP_TOOLCHAIN={PINNED}; cargo test": None,
        }
        for assignment, expected in assignments.items():
            with self.subTest(assignment=assignment):
                self.workflow("ci.yml", f"- run: {assignment}")
                problems = self.problems()
                if expected is None:
                    self.assertEqual([], problems)
                else:
                    self.assertEqual(1, len(problems))
                    self.assertIn(expected, problems[0])

    def test_rustup_options_before_the_toolchain_are_skipped(self):
        commands = {
            "rustup toolchain install --profile minimal stable": "unrecognised toolchain 'stable'",
            "rustup toolchain install -c clippy -t wasm32-unknown-unknown 1.99.1": "pins Rust 1.99.1",
            "rustup toolchain install --no-self-update --profile=minimal 1.98.0": "pins Rust 1.98.0",
            "rustup toolchain install --component clippy 1.99.1": "pins Rust 1.99.1",
            "rustup toolchain install --target wasm32-unknown-unknown 1.99.1": "pins Rust 1.99.1",
            "rustup override set --path . 1.99.1": "pins Rust 1.99.1",
            f"rustup toolchain install --profile minimal {PINNED}": None,
        }
        for command, expected in commands.items():
            with self.subTest(command=command):
                self.workflow("ci.yml", f"- run: {command}")
                problems = self.problems()
                if expected is None:
                    self.assertEqual([], problems)
                else:
                    self.assertEqual(1, len(problems))
                    self.assertIn(expected, problems[0])

    def test_nested_composite_actions_are_scanned(self):
        self.workflow("ci.yml", f"- uses: dtolnay/rust-toolchain@{PINNED}")
        self.action("a/b", "action.yml", "- uses: dtolnay/rust-toolchain@1.99.1")
        problems = self.problems()
        self.assertEqual(1, len(problems))
        self.assertIn(".github/actions/a/b/action.yml:4: pins Rust 1.99.1", problems[0])

    def test_a_toolchain_entry_that_is_not_a_table_is_exit_2_without_a_traceback(self):
        self.write("src/engine/rust-toolchain.toml", "toolchain = 1\n")
        code, stdout, stderr = self.run_main()
        self.assertEqual((2, ""), (code, stdout))
        self.assertRegex(stderr, r"rust-toolchain\.toml must contain a \[toolchain\] table")
        self.assertNotIn("Traceback", stderr)

    def test_a_channel_that_is_not_a_string_is_a_named_error(self):
        self.write("src/engine/rust-toolchain.toml", "[toolchain]\nchannel = 1\n")
        self.assert_pin_error(r"rust-toolchain\.toml must pin an exact version such as 1\.2\.3, found 1$")

    def test_a_toolchain_file_that_is_not_toml_is_a_named_error(self):
        self.write("src/engine/rust-toolchain.toml", "[toolchain\n")
        self.assert_pin_error(r"rust-toolchain\.toml is not valid TOML: .+", tomllib.TOMLDecodeError)

    def test_a_workflows_directory_that_cannot_be_listed_is_a_named_error(self):
        self.workflow("ci.yml", f"- uses: dtolnay/rust-toolchain@{PINNED}")
        with mock.patch.object(Path, "iterdir", side_effect=PermissionError("denied")):
            self.assert_pin_error(r"cannot list .*workflows: PermissionError\('denied'\)", PermissionError)

    def test_an_actions_directory_that_cannot_be_searched_is_a_named_error(self):
        self.workflow("ci.yml", f"- uses: dtolnay/rust-toolchain@{PINNED}")
        with mock.patch.object(Path, "rglob", side_effect=PermissionError("denied")):
            self.assert_pin_error(r"cannot list .*actions: PermissionError\('denied'\)", PermissionError)

    def test_an_unjudgeable_override_is_an_error_not_a_pass(self):
        self.workflow("ci.yml", "- run: rustc +$env:TOOLCHAIN -V")
        self.assertIn("unrecognised toolchain '$env:TOOLCHAIN'", self.problems()[0])

    def test_composite_actions_are_scanned(self):
        self.workflow("ci.yml", f"- uses: dtolnay/rust-toolchain@{PINNED}")
        self.action("setup", "action.yml", "- uses: dtolnay/rust-toolchain@1.99.1")
        self.action("other", "action.yaml", "- run: rustup default stable")
        self.assertEqual([".github/actions/other/action.yaml:4: unrecognised toolchain 'stable', expected the exact version 1.101.0",
                          ".github/actions/setup/action.yml:4: pins Rust 1.99.1 but src/engine/rust-toolchain.toml pins 1.101.0"],
                         self.problems())

    def test_the_canary_exemption_does_not_cover_composite_actions(self):
        self.workflow("ci.yml", f"- uses: dtolnay/rust-toolchain@{PINNED}")
        self.action("rust-canary", "action.yml", "- uses: dtolnay/rust-toolchain@stable")
        self.assertEqual(1, len(self.problems()))

    def test_files_in_composite_action_directories_other_than_the_action_are_ignored(self):
        self.workflow("ci.yml", f"- uses: dtolnay/rust-toolchain@{PINNED}")
        self.action("setup", "helper.yml", "- uses: dtolnay/rust-toolchain@stable")
        self.assertEqual([], self.problems())

    def test_a_yaml_workflow_is_scanned(self):
        self.workflow("ci.yaml", "- uses: dtolnay/rust-toolchain@1.99.1")
        self.assertEqual(1, len(self.problems()))

    def test_a_workflow_that_is_not_utf8_is_a_named_error(self):
        (self.root / ".github/workflows").mkdir(parents=True)
        (self.root / ".github/workflows/ci.yml").write_bytes(b"name: \xff\n")
        self.assert_pin_error(r"ci\.yml is not valid UTF-8: .*invalid start byte", UnicodeDecodeError)

    def test_a_toolchain_file_that_is_not_utf8_is_a_named_error(self):
        (self.root / "src/engine/rust-toolchain.toml").write_bytes(b"\xff")
        self.assert_pin_error(r"rust-toolchain\.toml is not valid UTF-8: .*invalid start byte", UnicodeDecodeError)

    def test_main_exits_0_when_everything_agrees(self):
        self.workflow("ci.yml", f"- uses: dtolnay/rust-toolchain@{PINNED}")
        self.assertEqual((0, "", ""), self.run_main())

    def test_main_exits_1_and_prints_every_disagreement(self):
        self.workflow("ci.yml", "- uses: dtolnay/rust-toolchain@1.99.1")
        code, stdout, stderr = self.run_main()
        self.assertEqual((1, ""), (code, stderr))
        self.assertIn("ci.yml:4: pins Rust 1.99.1", stdout)

    def test_main_exits_2_when_the_pin_cannot_be_read(self):
        (self.root / "src/engine/rust-toolchain.toml").unlink()
        code, stdout, stderr = self.run_main()
        self.assertEqual((2, ""), (code, stdout))
        self.assertIn("cannot read", stderr)

    def test_main_exits_2_without_a_traceback_for_a_workflow_that_is_not_utf8(self):
        (self.root / ".github/workflows").mkdir(parents=True)
        (self.root / ".github/workflows/ci.yml").write_bytes(b"\xff")
        code, stdout, stderr = self.run_main()
        self.assertEqual((2, ""), (code, stdout))
        self.assertRegex(stderr, r"ci\.yml is not valid UTF-8")
        self.assertNotIn("Traceback", stderr)

    def test_forms_that_cannot_be_pinned_are_errors(self):
        self.workflow("a.yml", "- uses: actions-rs/toolchain@v1")
        self.workflow("b.yml", "- run: rustup update")
        self.assertEqual(["a.yml:4: toolchain form cannot be pinned to 1.101.0: - uses: actions-rs/toolchain@v1",
                          "b.yml:4: toolchain form cannot be pinned to 1.101.0: - run: rustup update"],
                         self.workflow_problems())

    def test_a_line_that_cannot_be_pinned_is_reported_once(self):
        self.workflow("ci.yml", "- run: rustup update stable && rustup default stable")
        self.assertEqual(["ci.yml:4: toolchain form cannot be pinned to 1.101.0: - run: rustup update stable && rustup default stable"],
                         self.workflow_problems())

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
        self.assert_pin_error(r"rust-toolchain\.toml must pin an exact version such as 1\.2\.3, found 'stable'$")

    def test_a_missing_toolchain_file_is_an_error(self):
        (self.root / "src/engine/rust-toolchain.toml").unlink()
        self.assert_pin_error(r"cannot read .*rust-toolchain\.toml: FileNotFoundError", FileNotFoundError)

    def test_a_missing_workflows_directory_is_an_error(self):
        self.assert_pin_error(r"workflows does not exist$")

    def test_multi_digit_version_parts_are_recognised_as_versions(self):
        self.workflow("ci.yml", "- uses: dtolnay/rust-toolchain@10.20.30")
        self.assertEqual(["ci.yml:4: pins Rust 10.20.30 but src/engine/rust-toolchain.toml pins 1.101.0"], self.workflow_problems())

    def test_every_rustup_command_that_chooses_a_toolchain_is_judged(self):
        commands = ("rustup toolchain install stable", "rustup toolchain add stable", "rustup install stable",
                    "rustup default stable", "rustup override set stable", "rustup run stable cargo test")
        for command in commands:
            with self.subTest(command=command):
                self.workflow("ci.yml", f"- run: {command}")
                self.assertEqual([f"ci.yml:4: unrecognised toolchain 'stable', expected the exact version {PINNED}"],
                                 self.workflow_problems())

    def test_extra_or_missing_whitespace_does_not_hide_a_toolchain(self):
        cases = {
            "- run: cargo  +nightly fmt": "unrecognised toolchain 'nightly'",
            "- run: rustup  toolchain  install  stable": "unrecognised toolchain 'stable'",
            "- run: rustup  override  set  stable": "unrecognised toolchain 'stable'",
            "- run: rustup  default  stable": "unrecognised toolchain 'stable'",
            "- run: rustup  toolchain  update": "cannot be pinned",
            "- run: rustup  update": "cannot be pinned",
            "- uses:dtolnay/rust-toolchain@stable": "unrecognised toolchain 'stable'",
            "- uses:actions-rs/toolchain@v1": "cannot be pinned",
            "  toolchain:1.99.1": "pins Rust 1.99.1",
        }
        for line, expected in cases.items():
            with self.subTest(line=line):
                self.workflow("ci.yml", line)
                problems = self.problems()
                self.assertEqual(1, len(problems))
                self.assertIn(expected, problems[0])

    def test_words_that_only_contain_a_toolchain_keyword_are_not_judged(self):
        lines = (
            "- reuses: dtolnay/rust-toolchain@stable", "- reuses: actions-rs/toolchain@v1", "- uses: actions-rs/toolchains@v1",
            "  custom_toolchain: stable", "  NOT_RUSTUP_TOOLCHAIN=stable", "- run: mycargo +nightly fmt", "- run: cargo+nightly fmt",
            "- run: myrustup default stable", "- run: rustupdefault stable", "- run: rustup installer stable",
            "- run: rustup toolchaininstall stable", "- run: rustup overrideset stable", "- run: myrustup update",
            "- run: rustupupdate", "- run: rustup toolchainupdate", "- run: rustup updates",
        )
        for line in lines:
            with self.subTest(line=line):
                self.workflow("ci.yml", line)
                self.assertEqual([], self.problems())

    def test_a_toolchain_name_is_judged_without_its_quotes_and_semicolons_but_with_its_own_characters(self):
        cases = {
            'rustup default "stable"': "unrecognised toolchain 'stable'",
            "rustup default 'stable'": "unrecognised toolchain 'stable'",
            'rustup default "1.99.1"': "pins Rust 1.99.1",
            "rustup default 1.99.1;": "pins Rust 1.99.1",
            'rustup default "1.99.1X"': "unrecognised toolchain '1.99.1X'",
        }
        for command, expected in cases.items():
            with self.subTest(command=command):
                self.workflow("ci.yml", f"- run: {command}")
                problems = self.problems()
                self.assertEqual(1, len(problems))
                self.assertIn(expected, problems[0])

    def test_every_toolchain_a_line_names_is_judged(self):
        self.workflow("ci.yml", "- run: cargo +nightly fmt && rustup default stable")
        self.assertEqual(["ci.yml:4: unrecognised toolchain 'nightly', expected the exact version 1.101.0",
                          "ci.yml:4: unrecognised toolchain 'stable', expected the exact version 1.101.0"],
                         self.workflow_problems())

    def test_a_directory_inside_the_workflows_directory_is_ignored(self):
        self.workflow("ci.yml", f"- uses: dtolnay/rust-toolchain@{PINNED}")
        (self.root / ".github/workflows/archive").mkdir()
        self.assertEqual([], self.problems())

    def test_a_directory_named_like_a_composite_action_is_ignored(self):
        self.workflow("ci.yml", f"- uses: dtolnay/rust-toolchain@{PINNED}")
        (self.root / ".github/actions/setup/action.yml").mkdir(parents=True)
        self.assertEqual([], self.problems())

    def test_help_describes_the_check(self):
        stdout = io.StringIO()
        with contextlib.redirect_stdout(stdout), self.assertRaises(SystemExit) as raised:
            toolchain_pin.main(["--help"])
        self.assertEqual(0, raised.exception.code)
        self.assertIn("Fails when a workflow or composite action", stdout.getvalue())

    def test_the_repository_is_checked_by_default(self):
        with mock.patch.object(toolchain_pin, "pin_problems", return_value=[]) as pin_problems:
            self.assertEqual(0, toolchain_pin.main([]))
        pin_problems.assert_called_once_with(REPO_ROOT)

    def test_running_the_script_exits_with_the_result_of_the_check(self):
        script = REPO_ROOT / "tools" / "toolchain_pin" / "toolchain_pin.py"
        for reference, expected_exit_code in ((PINNED, 0), ("1.99.1", 1)):
            with self.subTest(reference=reference):
                self.workflow("ci.yml", f"- uses: dtolnay/rust-toolchain@{reference}")
                completed = subprocess.run([sys.executable, "-I", str(script), "--root", str(self.root)],
                                           capture_output=True, text=True, check=False)
                self.assertEqual(expected_exit_code, completed.returncode, completed.stderr)


if __name__ == "__main__":
    unittest.main()
