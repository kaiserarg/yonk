import pkg


def test_literal_name_the_package_does_not_bind():
    # Not a name `pkg` binds: no member to narrow to, the whole closure.
    assert getattr(pkg, "Missing", None) is None
