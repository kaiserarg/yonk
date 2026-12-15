from .core import Core
from .types import Kind


def __getattr__(name):
    import importlib

    return getattr(importlib.import_module(".lazy", __name__), name)
