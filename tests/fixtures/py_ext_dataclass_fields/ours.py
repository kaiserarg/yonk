from dataclasses import dataclass


@dataclass
class User:
    name: str
    active: bool = True
    email: str = ""


def make_user(name):
    return User(name)
