def __getattr__(name):
    if name == "Kind":
        from .types import Kind

        return Kind
    raise AttributeError(name)
