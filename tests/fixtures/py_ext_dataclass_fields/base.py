from dataclasses import dataclass


@dataclass
class User:
    name: str
    active: bool = True


def make_user(name):
    return User(name)
