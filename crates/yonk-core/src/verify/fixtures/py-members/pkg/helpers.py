def run(obj):
    # Duck-typed: no import of `Ctx`, only the method name.
    return obj.lookup()


def call(obj, name="lookup"):
    return getattr(obj, name)()
