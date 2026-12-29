import pkg


def test_getattr_with_local_named_like_a_submodule():
    # `core` is a local, not `pkg.core`: `getattr(pkg, ...)` with a
    # computed name may reach any name of the package.
    core = getattr(pkg, "Ki" + "nd")
    assert core is not None
