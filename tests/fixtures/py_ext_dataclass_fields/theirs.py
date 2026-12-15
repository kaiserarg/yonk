from dataclasses import dataclass


@dataclass
class User:
    name: str
    active: bool = True
    age: int = 0


def make_user(name):
    return User(name)
