"""Module docstring."""

from __future__ import annotations

import os
import sys
from typing import Any

MAX_SIZE = 10
timeout: float = 1.5

type Pair = tuple[int, int]


# Helper for paths.
def helper(path: str) -> str:
    return os.path.join(path, "x")


@dataclass
class Point:
    """A point."""

    x: int = 0
    y: int = 0

    def norm(self) -> float:
        return (self.x**2 + self.y**2) ** 0.5

    # Mirror image.
    @staticmethod
    def origin() -> "Point":
        return Point()

    @property
    def total(self) -> int:
        return self.x + self.y


class Empty:
    pass


async def main() -> None:
    print(helper(sys.argv[0]))


if __name__ == "__main__":
    main()
