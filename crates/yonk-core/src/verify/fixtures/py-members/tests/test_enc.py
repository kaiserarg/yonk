import json

from pkg.core import Enc


def test_enc():
    assert json.dumps(object(), cls=Enc) == '"c"'
