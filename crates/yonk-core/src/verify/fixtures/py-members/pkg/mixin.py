from .util import helper_h


class DefaultMixin:
    # Base-less, but `Enc2` puts it next to `json.JSONEncoder`, which
    # calls `default` by name.
    def default(self, o):
        return helper_h()
