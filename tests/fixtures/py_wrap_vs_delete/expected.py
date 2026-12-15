from .app import Flask as Flask
from .helpers import url_for as url_for
<<<<<<< ours
=======

if not t.TYPE_CHECKING:

    def __getattr__(name: str) -> t.Any:
        if name == "__version__":
            import importlib.metadata

            return importlib.metadata.version("flask")

        raise AttributeError(name)
>>>>>>> theirs
