import sys


def shout(text):
    return text.upper()


def greet(name):
    return f"hello {name}"


if __name__ == "__main__":
    print(greet(sys.argv[1]).upper())
