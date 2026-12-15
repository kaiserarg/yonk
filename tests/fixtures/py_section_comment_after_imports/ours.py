import os


def helper_a():
    return 1

# ---- fixtures


def load(p):
    return os.path.exists(p)
