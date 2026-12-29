"""Re-exports names from modules that register into a shared registry by
decorator (`@route`) or in a constant (`JSON = register(...)`)."""

from .registry import lookup
from .views import hello
from .plugins import JSON
from .types import Point
