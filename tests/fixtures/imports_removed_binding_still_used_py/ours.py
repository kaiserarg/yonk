from app.server import Server


def test_starts(mocker):
    spy = mocker.stub()
    Server().listen(spy)
    spy.assert_called()
