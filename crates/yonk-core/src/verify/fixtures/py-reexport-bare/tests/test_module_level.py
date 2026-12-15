import pkg

# Top-level code that uses the namespace as a value, next to a local
# named like a submodule.
core = None
MEMBERS = vars(pkg)


def test_members():
    assert MEMBERS
