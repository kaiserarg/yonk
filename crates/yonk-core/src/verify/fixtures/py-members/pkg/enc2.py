import json

from .mixin import DefaultMixin


class Enc2(DefaultMixin, json.JSONEncoder):
    pass
