import re


def words(s):
    return re.findall(r"\w+", s)
