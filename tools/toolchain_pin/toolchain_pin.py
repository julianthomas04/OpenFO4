"""Fails when a workflow or composite action installs a Rust toolchain other than the one pinned in src/engine/rust-toolchain.toml.

Usage: python tools/toolchain_pin/toolchain_pin.py [--root DIR]
Exit status: 0 every workflow and composite action agrees with the pin, 1 disagreements or unrecognised toolchain forms, 2 the pin or a scanned file could not be read.
"""

import argparse
import re
import sys
import tomllib
from pathlib import Path

TOOLCHAIN_FILE = Path("src/engine/rust-toolchain.toml")
WORKFLOWS_DIRECTORY = Path(".github/workflows")
ACTIONS_DIRECTORY = Path(".github/actions")
COMPOSITE_ACTION_FILE_NAMES = ("action.yml", "action.yaml")
WORKFLOWS_TRACKING_CURRENT_STABLE_ON_PURPOSE = frozenset({"rust-canary.yml"})

VERSION = re.compile(r"\d+\.\d+\.\d+")
TOOLCHAIN_TOKEN = r"[\"']?(?P<toolchain>[^\s\"';]+)"
TOOLCHAIN_FORMS = (
    re.compile(rf"\buses:\s*[\"']?dtolnay/rust-toolchain@{TOOLCHAIN_TOKEN}"),
    re.compile(rf"\btoolchain:\s*{TOOLCHAIN_TOKEN}"),
    re.compile(rf"\bRUSTUP_TOOLCHAIN\b\s*[:=]\s*{TOOLCHAIN_TOKEN}"),
    re.compile(rf"\b(?:cargo|rustc|rustup)\s+\+{TOOLCHAIN_TOKEN}"),
)
RUSTUP_COMMAND_WITH_TOOLCHAIN = re.compile(
    r"\brustup\s+(?:toolchain\s+(?:install|add)|install|default|override\s+set|run)\b(?P<arguments>.*)"
)
RUSTUP_OPTIONS_TAKING_A_VALUE = frozenset({"--profile", "--component", "-c", "--target", "-t", "--path"})
UNPINNABLE_FORMS = (
    re.compile(r"\buses:\s*actions-rs/toolchain\b"),
    re.compile(r"\brustup\s+(?:toolchain\s+)?update\b"),
)


class PinError(Exception):
    pass


def read_text(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8")
    except UnicodeDecodeError as error:
        raise PinError(f"{path} is not valid UTF-8: {error}") from error
    except OSError as error:
        raise PinError(f"cannot read {path}: {error!r}") from error


def pinned_channel(root: Path) -> str:
    path = root / TOOLCHAIN_FILE
    try:
        table = tomllib.loads(read_text(path)).get("toolchain")
    except tomllib.TOMLDecodeError as error:
        raise PinError(f"{path} is not valid TOML: {error}") from error
    if not isinstance(table, dict):
        raise PinError(f"{path} must contain a [toolchain] table")
    channel = table.get("channel")
    if not isinstance(channel, str) or not VERSION.fullmatch(channel):
        raise PinError(f"{path} must pin an exact version such as 1.2.3, found {channel!r}")
    return channel


def first_toolchain_argument(arguments: str) -> str | None:
    tokens = iter(arguments.split())
    for token in tokens:
        if token in RUSTUP_OPTIONS_TAKING_A_VALUE:
            next(tokens, None)
        elif not token.startswith("-"):
            return token.strip("\"';")
    return None


def toolchains_named(code: str) -> list[str]:
    named = [match["toolchain"] for form in TOOLCHAIN_FORMS if (match := form.search(code))]
    command = RUSTUP_COMMAND_WITH_TOOLCHAIN.search(code)
    argument = first_toolchain_argument(command["arguments"]) if command else None
    return named + [argument] if argument else named


def file_problems(root: Path, file: Path, channel: str) -> list[str]:
    name = file.relative_to(root).as_posix()
    problems = []
    for number, line in enumerate(read_text(file).splitlines(), start=1):
        code = line.split("#", 1)[0]
        if any(form.search(code) for form in UNPINNABLE_FORMS):
            problems.append(f"{name}:{number}: toolchain form cannot be pinned to {channel}: {code.strip()}")
            continue
        for found in toolchains_named(code):
            if not VERSION.fullmatch(found):
                problems.append(f"{name}:{number}: unrecognised toolchain {found!r}, expected the exact version {channel}")
            elif found != channel:
                problems.append(f"{name}:{number}: pins Rust {found} but {TOOLCHAIN_FILE.as_posix()} pins {channel}")
    return problems


def workflow_files(root: Path) -> list[Path]:
    workflows = root / WORKFLOWS_DIRECTORY
    if not workflows.is_dir():
        raise PinError(f"{workflows} does not exist")
    try:
        return [path for path in workflows.iterdir()
                if path.is_file() and path.name not in WORKFLOWS_TRACKING_CURRENT_STABLE_ON_PURPOSE]
    except OSError as error:
        raise PinError(f"cannot list {workflows}: {error!r}") from error


def composite_action_files(root: Path) -> list[Path]:
    actions = root / ACTIONS_DIRECTORY
    try:
        return [path for name in COMPOSITE_ACTION_FILE_NAMES for path in actions.rglob(name) if path.is_file()]
    except OSError as error:
        raise PinError(f"cannot list {actions}: {error!r}") from error


def pin_problems(root: Path) -> list[str]:
    channel = pinned_channel(root)
    files = sorted(workflow_files(root) + composite_action_files(root))
    return [problem for file in files for problem in file_problems(root, file, channel)]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[2])
    arguments = parser.parse_args(argv)
    try:
        problems = pin_problems(arguments.root)
    except PinError as error:
        print(error, file=sys.stderr)
        return 2
    for problem in problems:
        print(problem)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
