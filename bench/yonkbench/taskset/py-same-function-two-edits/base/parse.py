def parse_line(line):
    key, _, value = line.partition("=")
    return key.strip(), value.strip()


def parse(text):
    return dict(parse_line(line) for line in text.splitlines() if line.strip())
