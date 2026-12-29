import sys


def greet(name):
    return f"hello, {name}!"


def main(argv):
    print(greet(argv[1]))


if __name__ == "__main__":
    sys.exit(main(sys.argv))
