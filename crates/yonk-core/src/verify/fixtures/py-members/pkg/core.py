import functools
import json

from .util import (
    helper_a,
    helper_b,
    helper_c,
    helper_d,
    helper_e,
    helper_f,
    helper_g,
    helper_i,
    helper_j,
)


class Ctx:
    """A hub class: every command makes one."""

    def __init__(self):
        self.obj = None

    def find_root(self):
        return helper_a()

    def lookup(self):
        return helper_b()

    @functools.lru_cache()
    def cached(self):
        # A decorator other than property/staticmethod/...: stays in `Ctx`.
        return helper_f()

    def write(self, text):
        # A name the standard library calls on duck-typed objects.
        return helper_g()

    def do_go(self):
        # Only ever called through a computed name (`pkg/dispatch.py`).
        return helper_i()

    @property
    def label(self):
        return helper_j()

    @label.setter
    def label(self, value):
        self.obj = value


class Sub(Ctx):
    def lookup(self):
        return helper_e()


class Cmd:
    def main(self):
        return Ctx().lookup()


class Enc(json.JSONEncoder):
    # `json` calls `default` by name: an outside base keeps it in `Enc`.
    def default(self, o):
        return helper_c()


class Visitor:
    # A computed `getattr` keeps every method in `Visitor`.
    def visit(self, kind):
        return getattr(self, "visit_" + kind)()

    def visit_a(self):
        return helper_d()
