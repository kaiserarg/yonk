"""Constants used by Home Assistant components."""

from __future__ import annotations

from typing import Final

APPLICATION_NAME: Final = "HomeAssistant"
MAJOR_VERSION: Final = 2026
MINOR_VERSION: Final = 12
PATCH_VERSION: Final = "0.dev0"
__short_version__: Final = f"{MAJOR_VERSION}.{MINOR_VERSION}"
__version__: Final = f"{__short_version__}.{PATCH_VERSION}"
REQUIRED_PYTHON_VER: Final[tuple[int, int, int]] = (3, 14, 2)

# Format for platform files
PLATFORM_FORMAT: Final = "{platform}.{domain}"

"""Deprecated: please use a local constant."""
_DEPRECATED_ATTR_IDENTIFIERS: Final = "identifiers"
