import pkg

# A literal name at module level is `pkg.Kind` too.
KIND = getattr(pkg, "Kind")


def test_literal_names_narrow_like_attributes():
    # Each is the lookup `pkg.Kind`, so only `Kind` is reached.
    kind = getattr(pkg, "Kind")
    assert hasattr(pkg, 'Kind')
    assert getattr(pkg, "Kind", None) is kind is KIND
