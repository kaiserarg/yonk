"""Only standard-library value-building calls run on import."""

import logging
import re
import typing as t
from dataclasses import dataclass, field
from functools import lru_cache

T = t.TypeVar("T")
log = logging.getLogger(__name__)
WORD = re.compile(r"\w+")


@dataclass(frozen=True)
class Point:
    x: int = 0
    tags: list = field(default_factory=lambda: list())

    @property
    def norm(self) -> int:
        return abs(self.x)


class Box:
    @property
    def size(self):
        return self._size

    @size.setter
    def size(self, value):
        self._size = value


@lru_cache(maxsize=None)
def words(text: str) -> list:
    return WORD.findall(text)
