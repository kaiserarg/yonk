#!/usr/bin/env python3
"""Put licence files into built wheels, as <name>.dist-info/licenses/<file>.

    python3 .github/scripts/wheel_licences.py --out-dir DIR --file F [--file F] WHEEL...

Writes each wheel under the same name into DIR, with its RECORD brought up to
date. Standard library only.
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import sys
import zipfile
from pathlib import Path


def add(wheel: Path, out: Path, files: list[Path]) -> None:
    with zipfile.ZipFile(wheel) as src:
        records = [n for n in src.namelist() if n.count("/") == 1 and n.endswith(".dist-info/RECORD")]
        if len(records) != 1:
            raise SystemExit(f"wheel_licences: {wheel.name} has no single .dist-info/RECORD")
        record = records[0]
        new = {f"{record[:-len('RECORD')]}licenses/{f.name}": f.read_bytes() for f in files}
        rows = [r for r in src.read(record).decode("utf-8").splitlines()
                if r and r.rsplit(",", 2)[0] not in new and r.rsplit(",", 2)[0] != record]
        with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as dst:
            for info in src.infolist():
                if info.filename != record and info.filename not in new:
                    dst.writestr(info, src.read(info))
            for name, data in new.items():
                digest = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).rstrip(b"=")
                rows.append(f"{name},sha256={digest.decode()},{len(data)}")
                info = zipfile.ZipInfo(name)
                info.external_attr = 0o100644 << 16
                dst.writestr(info, data, zipfile.ZIP_DEFLATED)
            rows.append(f"{record},,")
            dst.writestr(src.getinfo(record), "\n".join(rows) + "\n")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out-dir", type=Path, required=True)
    ap.add_argument("--file", type=Path, action="append", required=True)
    ap.add_argument("wheels", type=Path, nargs="+")
    a = ap.parse_args()
    a.out_dir.mkdir(parents=True, exist_ok=True)
    for wheel in a.wheels:
        out = a.out_dir / wheel.name
        if out.resolve() == wheel.resolve():
            raise SystemExit("wheel_licences: --out-dir is the wheel's own directory")
        add(wheel, out, a.file)
        print(out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
