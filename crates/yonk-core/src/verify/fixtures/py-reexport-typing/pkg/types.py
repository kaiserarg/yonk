"""Kinds, with click-style typing preamble: no import-time effects."""

import enum
import sys
import typing as t

if t.TYPE_CHECKING:
    import typing_extensions as te

T = t.TypeVar("T")

if t.TYPE_CHECKING:
    U = te.TypeVar("U", default=int)
elif sys.version_info >= (3, 13):
    U = t.TypeVar("U", default=int)
else:
    U = t.TypeVar("U")

try:
    import json as _json
except ImportError:
    _json = None


class Kind(enum.Enum):
    A = 1
    B = 2


def helper():
    return "a"
