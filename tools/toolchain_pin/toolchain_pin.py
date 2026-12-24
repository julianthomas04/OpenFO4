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
TOOLCHAIN_FORMS = (
    re.compile(r"\buses:\s*[\"']?dtolnay/rust-toolchain@(?P<toolchain>[^\s\"']+)"),
    re.compile(r"\btoolchain:\s*(?P<toolchain>\S+)"),
    re.compile(r"\bRUSTUP_TOOLCHAIN:\s*(?P<toolchain>\S+)"),
    re.compile(r"\brustup\s+(?:toolchain\s+(?:install|add)|install|default|override\s+set|run)\s+(?P<toolchain>\S+)"),
    re.compile(r"\b(?:cargo|rustc)\s+\+(?P<toolchain>\S+)"),
)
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
        channel = tomllib.loads(read_text(path))["toolchain"]["channel"]
    except (tomllib.TOMLDecodeError, KeyError) as error:
        raise PinError(f"cannot read the toolchain channel from {path}: {error!r}") from error
    if not isinstance(channel, str) or not VERSION.fullmatch(channel):
        raise PinError(f"{path} must pin an exact version such as 1.2.3, found {channel!r}")
    return channel


def file_problems(root: Path, file: Path, channel: str) -> list[str]:
    name = file.relative_to(root).as_posix()
    problems = []
    for number, line in enumerate(read_text(file).splitlines(), start=1):
        code = line.split("#", 1)[0]
        if any(form.search(code) for form in UNPINNABLE_FORMS):
            problems.append(f"{name}:{number}: toolchain form cannot be pinned to {channel}: {code.strip()}")
            continue
        for form in TOOLCHAIN_FORMS:
            match = form.search(code)
            if not match:
                continue
            found = match["toolchain"].strip("\"'")
            if not VERSION.fullmatch(found):
                problems.append(f"{name}:{number}: unrecognised toolchain {found!r}, expected the exact version {channel}")
            elif found != channel:
                problems.append(f"{name}:{number}: pins Rust {found} but {TOOLCHAIN_FILE.as_posix()} pins {channel}")
    return problems


def scanned_files(root: Path) -> list[Path]:
    workflows = root / WORKFLOWS_DIRECTORY
    if not workflows.is_dir():
        raise PinError(f"{workflows} does not exist")
    files = [path for path in workflows.iterdir()
             if path.is_file() and path.name not in WORKFLOWS_TRACKING_CURRENT_STABLE_ON_PURPOSE]
    for action_file_name in COMPOSITE_ACTION_FILE_NAMES:
        files.extend(path for path in (root / ACTIONS_DIRECTORY).glob(f"*/{action_file_name}") if path.is_file())
    return sorted(files)


def pin_problems(root: Path) -> list[str]:
    channel = pinned_channel(root)
    return [problem for file in scanned_files(root) for problem in file_problems(root, file, channel)]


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
