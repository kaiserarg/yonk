"""Prints the logo's SVG paths from the goose in mark.txt: # is the bird, o its bill and feet."""
from pathlib import Path
import re


def paths(art: str) -> str:
    out = []
    for char, fill in (("#", "currentColor"), ("o", "#ff7a3d")):
        d = "".join(f"M{m.start()} {y}h{len(m[0])}v1h-{len(m[0])}z"
                    for y, row in enumerate(art.splitlines())
                    for m in re.finditer(re.escape(char) + "+", row))
        out.append(f'<path fill="{fill}" d="{d}"/>')
    return "".join(out)


if __name__ == "__main__":
    print(paths(Path(__file__).with_name("mark.txt").read_text()))
