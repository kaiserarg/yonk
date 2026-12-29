class Config:
    """Settings."""

    __slots__ = ("name", "debug")
    name: str
    debug: bool = False
    # Retry budget.
    retries = 3
    a, b = 1, 2

    class Meta:
        ordering = ["name"]

        def label(self) -> str:
            return "meta"

    def load(self) -> None:
        pass

    @dataclass
    class Entry:
        key: str

    if DEBUG:
        verbose = True

    LIMIT = 10


x = Config()
