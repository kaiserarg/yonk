import os


def helper_b():
    return 2

# ---- fixtures


def load(p):
    return os.path.exists(p)
