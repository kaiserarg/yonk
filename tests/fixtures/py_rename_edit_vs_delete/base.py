from .io import read_text


def parse_config(path):
    raw = read_text(path)
    lines = raw.splitlines()
    return [l for l in lines if l]


def main():
    return 0
