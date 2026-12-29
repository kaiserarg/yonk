"""Tests for various magic functions."""

from IPython.core import magic
from IPython.testing import decorators as dec
from IPython.testing import tools as tt
from IPython.utils.io import capture_output


@magic.magics_class
class DummyMagics(magic.Magics):
    pass
