def on_start(payload):
    return "started " + payload


def on_stop(payload):
    return "stopped " + payload


HANDLERS = {
    "start": on_start,
    "stop": on_stop,
}


def dispatch(event, payload):
    return HANDLERS[event](payload)
