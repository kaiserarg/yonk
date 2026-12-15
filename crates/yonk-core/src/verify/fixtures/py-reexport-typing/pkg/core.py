import typing as t

if t.TYPE_CHECKING:
    from .types import Kind


class Core:
    def run(self) -> int:
        return 1

    def kind(self) -> "Kind":
        return helper()


def helper():
    # A local import named like this module's own symbol.
    from .types import helper

    return helper()
