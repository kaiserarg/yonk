import json
import queue
from unittest import mock
from app.server import Server


def test_starts():
    spy = mock.Mock()
    Server().listen(spy)
    assert spy.called


def test_emits_ready():
    spy = mock.Mock()
    Server(queue.Queue()).on("ready", spy)
    assert spy.call_count == 1
