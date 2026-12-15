import json
from unittest import mock
from app.server import Server
from app.client import Client


def test_starts():
    spy = mock.Mock()
    Server().listen(spy)
    assert spy.called
