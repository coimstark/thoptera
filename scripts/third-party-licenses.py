#!/usr/bin/env python3
"""Collect the licences of everything compiled into the app, for the packages.

    scripts/third-party-licenses.py --target aarch64-apple-darwin OUT_FILE

Reads what Cargo resolved for that target. A crate without a licence, or with one that is
not on the list, fails the run, so that a new dependency is looked at once by a person.
"""

import argparse
import json
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APP = "thoptera-desktop"
ALLOWED = {
    "0BSD", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-1-Clause", "BSD-2-Clause", "BSD-3-Clause", "BSL-1.0",
    "CC0-1.0", "CDLA-Permissive-2.0", "ISC", "MIT", "MIT-0", "MPL-2.0", "NCSA", "OpenSSL", "Unicode-3.0", "Unlicense", "Zlib",
    "OFL-1.1", "Ubuntu-font-1.0", "bzip2-1.0.6", "Unicode-DFS-2016",
}
FILES = re.compile(r"^(licen[cs]e|copying|copyright|notice|unlicense)", re.I)


def permitted(expression):
    """Whether the SPDX expression can be met with allowed licences only."""
    text = expression.replace("/", " OR ")
    tokens = re.findall(r"\(|\)|[\w.+-]+(?: WITH [\w.-]+)?", text)
    python = " ".join(
        t.lower() if t in ("OR", "AND") else t if t in "()" else str(t in ALLOWED) for t in tokens
    )
    return bool(tokens) and eval(python, {"__builtins__": {}})  # only (), or, and, True, False


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("out", type=Path)
    ap.add_argument("--target", required=True)
    args = ap.parse_args()

    tree = subprocess.run(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", args.target],
        cwd=ROOT, check=True, stdout=subprocess.PIPE).stdout  # bytes: JSON is UTF-8, whatever the console uses
    meta = json.loads(tree)
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}

    # Only what ends up in the program: no build scripts, no test dependencies.
    seen, todo = set(), [next(i for i, p in packages.items() if p["name"] == APP)]
    while todo:
        current = todo.pop()
        if current in seen:
            continue
        seen.add(current)
        todo += [d["pkg"] for d in nodes[current]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]

    texts, refused, bare, used = {}, [], [], Counter()
    for package in sorted((packages[i] for i in seen), key=lambda p: (p["name"], p["version"])):
        folder = Path(package["manifest_path"]).parent
        if package["source"] is None and "vendor" not in folder.parts:
            continue
        label = f"{package['name']} {package['version']}"
        licence = package["license"] or (f"see {package['license_file']}" if package["license_file"] else None)
        if not (package["license"] and permitted(package["license"])):
            refused.append(f"{label}: {licence}")
        used[licence] += 1
        found = sorted(f for f in folder.iterdir() if f.is_file() and FILES.match(f.name))
        if not found:
            bare.append(label)
        texts.setdefault("\n\n".join(f.read_text(encoding="utf-8", errors="replace").strip() for f in found), []).append(
            f"{label} ({licence}) {package['repository'] or ''}".rstrip())

    with args.out.open("w", encoding="utf-8") as out:
        out.write("Third-party software in Thoptera\n")
        for text, labels in sorted(texts.items(), key=lambda item: item[1][0]):
            out.write("\n" + "=" * 78 + "\n" + "\n".join(labels) + "\n\n")
            out.write((text or "The package contains no licence file. Its declared licence is given above.") + "\n")
    print(f"{sum(used.values())} packages, {len(texts)} different texts, {len(bare)} without a licence file")
    if refused:
        print("Needs a decision:\n  " + "\n  ".join(refused), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
