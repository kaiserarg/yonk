# Feature-flagged helpers.
def g():
    return 1


if FLAG:
    flag = 0

    def f0(x):
        return x + 1

    def f1(x):
        return x + 2
