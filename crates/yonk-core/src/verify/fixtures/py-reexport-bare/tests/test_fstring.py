import pkg


def test_formatted_name(suffix="ind"):
    # An f-string with a field is computed: the whole closure.
    assert getattr(pkg, f"K{suffix}") is not None
