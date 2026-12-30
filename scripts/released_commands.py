#!/usr/bin/env python3
"""Writes docs/released-commands.json: the commands and long flags of a released
yonk, read from `--help` of the binary and every subcommand.

    python3 scripts/released_commands.py PATH-TO-THE-RELEASE'S-yonk

crates/yonk/tests/released_commands.rs holds the shell commands in the docs to
that file. Run this after each release (docs/RELEASING.md).
"""

import json
import os
import re
import subprocess
import sys

# clap: "  -x, --long <VALUE>  text" or "      --long  text". Descriptions are
# indented further, so a flag named in one is not read as an option.
OPTION = re.compile(r"^(?:  -\w, |      )--([A-Za-z0-9-]+)(.*)$")


def help_of(binary, path):
    env = {k: v for k, v in os.environ.items() if k != "CLICOLOR_FORCE"}
    env["YONK_AGENT"] = "0"
    return subprocess.run(
        [binary, *path, "--help"],
        check=True,
        capture_output=True,
        text=True,
        env=env,
    ).stdout


def section(text, title):
    """The lines under `title:`, up to the next unindented line."""
    lines = iter(text.splitlines())
    for line in lines:
        if line.strip() == title:
            break
    found = []
    for line in lines:
        if line and not line.startswith(" "):
            break
        found.append(line)
    return found


def walk(binary, path, commands):
    text = help_of(binary, path)
    flags, values = [], []
    for line in section(text, "Options:"):
        option = OPTION.match(line)
        if option:
            name, rest = "--" + option[1], option[2]
            flags.append(name)
            if rest.startswith((" <", " [<", "=<", "[=<")):
                values.append(name)
    commands[" ".join(path)] = {
        "flags": sorted(flags),
        # The flags whose next word is their value.
        "values": sorted(values),
        # Whether it takes words that are not subcommands.
        "arguments": bool(section(text, "Arguments:")),
    }
    for line in section(text, "Commands:"):
        # Wrapped descriptions are indented further than the names.
        name = re.match(r"^  ([a-z][a-z0-9-]*)(\s|$)", line)
        if name and name[1] != "help":
            walk(binary, [*path, name[1]], commands)


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    binary = os.path.abspath(sys.argv[1])
    version = subprocess.run(
        [binary, "--version"], check=True, capture_output=True, text=True
    ).stdout.split()[-1]
    commands = {}
    walk(binary, [], commands)
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    out = os.path.join(root, "docs", "released-commands.json")
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        json.dump({"version": version, "commands": commands}, f, indent=1, sort_keys=True)
        f.write("\n")
    print(f"wrote {out}: yonk {version}, {len(commands)} commands")


if __name__ == "__main__":
    main()
