#!/usr/bin/env python3
"""Write THIRD_PARTY_LICENSES.txt: the licences of the crates linked into a program.

    python3 .github/scripts/third_party_licences.py --out FILE [--package yonk] [--features F]

Lists every crate that `cargo tree -e normal` links into the package on any
release target (no dev or build dependencies, no proc macros), with its version,
licence and the licence files of its own package; equal texts are written once.
A crate whose package has no licence text fails the script, unless
licence-texts/sources.json says where the text comes from. Standard library
only; the only network use is cargo's own. The same commit gives the same bytes.
"""
from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SOURCES = Path(__file__).resolve().parent / "licence-texts" / "sources.json"
# Every target release.yml builds for, the two musl ones for the npm addon.
TARGETS = [
    "x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl",
    "x86_64-apple-darwin", "aarch64-apple-darwin",
    "x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc",
]
# A licence; a crate needs one at the top of its package.
LICENCE = re.compile(r"(licen[cs]e|copying|unlicense)([-._].*)?$", re.I)
# Goes along with a licence (Apache-2.0 asks for NOTICE).
NOTICE = re.compile(r"(notice|copyright)([-._].*)?$", re.I)
CODE = {".rs", ".py", ".c", ".h", ".js", ".json", ".toml", ".sh"}
SKIP = {"target", "tests", "test", "benches", "examples", "node_modules"}


def cargo(*args: str) -> str:
    r = subprocess.run(["cargo", *args], cwd=ROOT, stdout=subprocess.PIPE, encoding="utf-8")
    if r.returncode != 0:
        raise SystemExit(f"licences: cargo {args[0]} failed")
    return r.stdout


def linked(package: str, features: str) -> set[tuple[str, str]]:
    """(name, version) of the packages linked into `package` on any target."""
    out = set()
    for target in TARGETS:
        args = ["tree", "--locked", "-p", package, "-e", "normal,no-proc-macro",
                "--target", target, "--prefix", "none", "--format", "{p}"]
        if features:
            args += ["--features", features]
        for line in cargo(*args).splitlines():
            if line:
                name, version = line.split()[:2]
                out.add((name, version.removeprefix("v")))
    return out


def licence_files(crate: Path, declared: str | None) -> tuple[list[Path], bool]:
    """The licence and notice files of a package, and whether it has a licence of its own."""
    found = []
    for path in crate.rglob("*"):
        rel = path.relative_to(crate)
        if (path.is_file() and path.suffix.lower() not in CODE and not SKIP & set(rel.parts[:-1])
                and (LICENCE.match(path.name) or NOTICE.match(path.name))):
            found.append(path)
    own = any(p.parent == crate and LICENCE.match(p.name) for p in found)
    if declared and (crate / declared).is_file():
        own = True
        if not any(p.samefile(crate / declared) for p in found):
            found.append(crate / declared)
    return sorted(found, key=lambda p: p.relative_to(crate).as_posix()), own


def read(path: Path) -> str:
    text = path.read_text(encoding="utf-8-sig", errors="replace")
    return "\n".join(line.rstrip() for line in text.splitlines()).strip("\n")


def document(package: str, crates: list[dict], sources_file: Path) -> str:
    """The file for `crates`, which are `cargo metadata` packages."""
    sources = json.loads(sources_file.read_text(encoding="utf-8"))
    listed, texts, missing = [], {}, []
    for p in sorted(crates, key=lambda p: (p["name"], p["version"])):
        crate = Path(p["manifest_path"]).parent
        label = f"{p['name']} {p['version']}"
        files, own = licence_files(crate, p.get("license_file"))
        found = [(f.relative_to(crate).as_posix(), read(f)) for f in files]
        if not own:
            entry = sources.get(p["name"])
            if entry is None:
                missing.append(f"{label}: no licence text in its package; say where it comes from "
                               f"in {sources_file.name}")
                continue
            if entry["license"] != p.get("license"):
                missing.append(f"{label}: licence is {p.get('license')!r}, {sources_file.name} "
                               f"says {entry['license']!r}; check its text again")
                continue
            found.append((f"from {entry['from']}", read(sources_file.parent / entry["file"])))
        listed.append(f"  {label}  ({p.get('license') or 'see its licence file'})")
        for name, text in found:
            texts.setdefault(text, []).append(f"{label} ({name})")
    if missing:
        raise SystemExit("licences: " + "\nlicences: ".join(missing))
    rule = "=" * 78
    out = [f"THIRD-PARTY LICENCES of {package}", "",
           f"{package} is under the Apache License 2.0 (the file LICENSE). It links the",
           "crates below, each under its own licence, whose texts follow.", "", *listed]
    for text, users in texts.items():
        out += ["", rule, *(f"Used by: {u}" for u in users), rule, "", text]
    return "\n".join(out) + "\n"


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--package", default="yonk")
    ap.add_argument("--features", default="")
    ap.add_argument("--sources", type=Path, default=SOURCES)
    a = ap.parse_args()
    meta = json.loads(cargo("metadata", "--format-version", "1", "--locked"))
    wanted = linked(a.package, a.features)
    members = set(meta["workspace_members"])
    crates = [p for p in meta["packages"]
              if p["id"] not in members and (p["name"], p["version"]) in wanted]
    text = document(a.package, crates, a.sources)
    a.out.parent.mkdir(parents=True, exist_ok=True)
    a.out.write_bytes(text.encode("utf-8"))
    print(f"licences: {len(crates)} crates in {a.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
