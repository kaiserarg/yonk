import json
from app.server import Server
from app.client import Client


def test_starts(mocker):
    spy = mocker.stub()
    Server().listen(spy)
    assert spy.called
