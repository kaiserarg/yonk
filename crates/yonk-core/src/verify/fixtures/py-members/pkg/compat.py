def _has_attr(obj, attr, value=None):
    # Looks up a computed name, but every call below passes a literal: it
    # reaches only `label` (bead yonk-0l74).
    return getattr(obj, attr, None) is not value


def is_labelled(obj):
    return _has_attr(obj, "label") and _has_attr(obj, attr="label", value=None)
