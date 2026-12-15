import pytest
from app.util import noop


@pytest.fixture
def shape():
    from app.core import Shape

    return Shape()
