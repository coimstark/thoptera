#!/usr/bin/env python3
"""Measures a Cargo build and keeps its cache small. Used by the workflows.

    cargo build --message-format=json-render-diagnostics | cargo-units.py record NAME FILE
    cargo-units.py prune FILE

`record` adds the times and the reused units to the summary of the job, and writes the directories of
the units this build used to FILE. `prune` deletes all other units, the application's own ones and the
downloads that Cargo.lock does not name. Cargo keeps the units of older versions otherwise, and so
does Swatinem/rust-cache: it does not look below `build/PACKAGE/`, where they are since Cargo 1.100.
"""

import json
import os
import re
import shutil
import sys
import time
from pathlib import Path

UNIT = re.compile(r"^(.*[/\\]build)[/\\]([^/\\]+)[/\\]([0-9a-f]{16})(?=[/\\]|$)")


def append(variable: str, text: str) -> None:
    if path := os.environ.get(variable):
        with open(path, "a", encoding="utf-8") as file:
            file.write(text + "\n")
    else:
        print(text)


def record(name: str, output: str) -> None:
    start = dependencies = time.monotonic()
    units: set[str] = set()
    roots: set[str] = set()
    reused = compiled = 0
    success = False
    unknown = 0
    sys.stdin.reconfigure(encoding="utf-8", errors="replace")
    for line in sys.stdin:
        if not line.startswith("{"):
            print(line, end="")
            continue
        message = json.loads(line)
        if message["reason"] == "build-finished":
            success = message["success"]
        if message["reason"] not in ("compiler-artifact", "build-script-executed"):
            continue
        paths = message.get("filenames") or [message.get("out_dir", "")]
        found = [match for match in map(UNIT.match, paths) if match]
        roots.update(match[1] for match in found)
        if message["package_id"].startswith("path+file://"):
            continue
        dependencies = time.monotonic()
        units.update(match[0] for match in found)
        if message["reason"] == "compiler-artifact":
            unknown += not found
            reused += message["fresh"]
            compiled += not message["fresh"]
    end = time.monotonic()
    append(
        "GITHUB_STEP_SUMMARY",
        f"| {name} | |\n|---|---|\n"
        f"| Dependencies: reused units | {reused} of {reused + compiled} |\n"
        f"| Until the last dependency | {dependencies - start:.0f} s |\n"
        f"| Application and linking after that | {end - dependencies:.0f} s |\n",
    )
    append("GITHUB_OUTPUT", f"compiled={compiled}")
    if unknown:
        # Without all of them `prune` would delete units that are needed.
        print(f"::warning::{unknown} units are not where Cargo 1.100 puts them, so nothing will be cached")
    elif success:
        Path(output).write_text(json.dumps({"roots": sorted(roots), "units": sorted(units)}), encoding="utf-8")


def prune(source: str) -> None:
    used = json.loads(Path(source).read_text(encoding="utf-8"))
    units = {Path(unit) for unit in used["units"]}
    removed = 0
    for root in map(Path, used["roots"]):
        for unit in root.glob("*/*"):
            if unit not in units:
                shutil.rmtree(unit)
                removed += 1

    lock = Path("Cargo.lock").read_text(encoding="utf-8")
    crates = {f"{name}-{version}.crate" for name, version in re.findall(r'name = "(.+)"\nversion = "(.+)"', lock)}
    revisions = re.findall(r"#([0-9a-f]{40})", lock)
    home = Path(os.environ.get("CARGO_HOME") or Path.home() / ".cargo")
    for crate in home.glob("registry/cache/*/*.crate"):
        if crate.name not in crates:
            crate.unlink()
    for checkout in home.glob("git/checkouts/*/*"):
        if not any(revision.startswith(checkout.name) for revision in revisions):
            if os.name == "nt":  # Git's objects are read-only there.
                for path in checkout.rglob("*"):
                    path.chmod(0o700)
            shutil.rmtree(checkout)
    print(f"{len(units)} units kept, {removed} removed")


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "record":
        record(*sys.argv[2:])
    elif len(sys.argv) == 3 and sys.argv[1] == "prune":
        prune(sys.argv[2])
    else:
        sys.exit(__doc__)
