import json

from pkg.enc2 import Enc2


def test_mixin():
    assert json.dumps(object(), cls=Enc2) == '"h"'
