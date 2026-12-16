"""Tests for various magic functions."""

from IPython.core import magic
from IPython.testing import decorators as dec, tools as tt, globalipapp
from IPython.utils.io import capture_output


@magic.magics_class
class DummyMagics(magic.Magics):
    pass
