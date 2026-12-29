#!/usr/bin/env python3
"""Write a CycloneDX 1.5 SBOM of the `yonk` binary from Cargo.lock.

    python3 .github/scripts/sbom.py --out yonk.cdx.json [--package yonk]

Lists the crates that build into the binary on any platform (normal and build
dependencies, no dev-dependencies) with version, licence and registry
checksum, and how they depend on each other. Standard library only; `cargo
metadata --locked` supplies the graph, so the SBOM can't drift from the
lockfile. The same commit always gives the same bytes.
"""
from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def checksums(lock: str) -> dict[tuple[str, str], str]:
    """(name, version) -> sha256 for every registry crate in a Cargo.lock."""
    out = {}
    for block in lock.split("[[package]]")[1:]:
        f = dict(re.findall(r'^(name|version|checksum) = "([^"]+)"', block, re.M))
        if "checksum" in f:
            out[f["name"], f["version"]] = f["checksum"]
    return out


def shipped(meta: dict, root: str) -> dict[str, list[str]]:
    """Package id -> the ids it needs, for all that `root` reaches without dev-dependencies."""
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    graph: dict[str, list[str]] = {}
    todo = [root]
    while todo:
        pid = todo.pop()
        if pid in graph:
            continue
        graph[pid] = sorted({d["pkg"] for d in nodes[pid]["deps"]
                             if any(k["kind"] != "dev" for k in d["dep_kinds"])})
        todo += graph[pid]
    return graph


def sbom(meta: dict, lock: str, package: str) -> dict:
    members = set(meta["workspace_members"])
    pkgs = {p["id"]: p for p in meta["packages"]}
    roots = [i for i in members if pkgs[i]["name"] == package]
    if len(roots) != 1:
        raise SystemExit(f"sbom: no workspace package named {package}")
    sums = checksums(lock)
    graph = shipped(meta, roots[0])

    def purl(pid: str) -> str:
        return f"pkg:cargo/{pkgs[pid]['name']}@{pkgs[pid]['version']}"

    def component(pid: str) -> dict:
        p = pkgs[pid]
        c = {"type": "application" if pid == roots[0] else "library", "bom-ref": purl(pid),
             "name": p["name"], "version": p["version"], "purl": purl(pid)}
        if p.get("license"):
            # Old manifests write "MIT/Apache-2.0"; SPDX spells it OR.
            c["licenses"] = [{"expression": re.sub(r"\s*/\s*", " OR ", p["license"])}]
        digest = sums.get((p["name"], p["version"]))
        if digest:
            c["hashes"] = [{"alg": "SHA-256", "content": digest}]
        elif pid not in members:
            raise SystemExit(f"sbom: {purl(pid)} has no checksum in Cargo.lock")
        return c

    return {
        "$schema": "http://cyclonedx.org/schema/bom-1.5.schema.json",
        "bomFormat": "CycloneDX", "specVersion": "1.5", "version": 1,
        "metadata": {"component": component(roots[0])},
        "components": sorted((component(i) for i in graph if i != roots[0]), key=lambda c: c["bom-ref"]),
        "dependencies": sorted(({"ref": purl(i), "dependsOn": sorted(map(purl, deps))}
                                for i, deps in graph.items()), key=lambda d: d["ref"]),
    }


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--package", default="yonk")
    a = ap.parse_args()
    r = subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked"],
                       cwd=ROOT, stdout=subprocess.PIPE, text=True)
    if r.returncode != 0:
        return r.returncode
    bom = sbom(json.loads(r.stdout), (ROOT / "Cargo.lock").read_text(encoding="utf-8"), a.package)
    a.out.write_text(json.dumps(bom, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    print(f"sbom: {len(bom['components'])} crates in {a.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
