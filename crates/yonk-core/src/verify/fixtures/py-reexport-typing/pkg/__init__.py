"""Re-exports its names, like click, with a `__getattr__` for a deprecated
name."""

from .core import Core
from .types import Kind


def __getattr__(name):
    if name == "OldKind":
        return Kind
    raise AttributeError(name)
