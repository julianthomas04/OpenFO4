"""Fails when a workflow installs a Rust toolchain other than the one pinned in src/engine/rust-toolchain.toml.

Usage: python tools/toolchain_pin/toolchain_pin.py [--root DIR]
Exit status: 0 every workflow agrees with the pin, 1 disagreements or unrecognised toolchain forms, 2 the pin could not be read.
"""

import argparse
import re
import sys
import tomllib
from pathlib import Path

TOOLCHAIN_FILE = Path("src/engine/rust-toolchain.toml")
WORKFLOWS_DIRECTORY = Path(".github/workflows")
WORKFLOWS_TRACKING_CURRENT_STABLE_ON_PURPOSE = frozenset({"rust-canary.yml"})

VERSION = re.compile(r"\d+\.\d+\.\d+")
TOOLCHAIN_FORMS = (
    re.compile(r"\buses:\s*dtolnay/rust-toolchain@(?P<toolchain>\S+)"),
    re.compile(r"\btoolchain:\s*(?P<toolchain>\S+)"),
    re.compile(r"\bRUSTUP_TOOLCHAIN:\s*(?P<toolchain>\S+)"),
    re.compile(r"\brustup\s+(?:toolchain\s+install|install|default|override\s+set)\s+(?P<toolchain>\S+)"),
    re.compile(r"\bcargo\s+\+(?P<toolchain>\S+)"),
)
UNPINNABLE_FORMS = (
    re.compile(r"\buses:\s*actions-rs/toolchain\b"),
    re.compile(r"\brustup\s+(?:toolchain\s+)?update\b"),
)


class PinError(Exception):
    pass


def pinned_channel(root: Path) -> str:
    path = root / TOOLCHAIN_FILE
    try:
        channel = tomllib.loads(path.read_text(encoding="utf-8"))["toolchain"]["channel"]
    except (OSError, tomllib.TOMLDecodeError, KeyError) as error:
        raise PinError(f"cannot read the toolchain channel from {path}: {error!r}") from error
    if not isinstance(channel, str) or not VERSION.fullmatch(channel):
        raise PinError(f"{path} must pin an exact version such as 1.2.3, found {channel!r}")
    return channel


def workflow_problems(root: Path, workflow: Path, channel: str) -> list[str]:
    name = workflow.relative_to(root).as_posix()
    problems = []
    for number, line in enumerate(workflow.read_text(encoding="utf-8").splitlines(), start=1):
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


def pin_problems(root: Path) -> list[str]:
    channel = pinned_channel(root)
    directory = root / WORKFLOWS_DIRECTORY
    if not directory.is_dir():
        raise PinError(f"{directory} does not exist")
    problems = []
    for workflow in sorted(path for path in directory.iterdir() if path.is_file()):
        if workflow.name not in WORKFLOWS_TRACKING_CURRENT_STABLE_ON_PURPOSE:
            problems.extend(workflow_problems(root, workflow, channel))
    return problems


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
