from .io import read_text


def load_config(path):
    raw = read_text(path)
    lines = raw.splitlines()
    return [l.strip() for l in lines if l]


def main():
    return 0
