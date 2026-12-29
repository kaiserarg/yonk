def process(items):
    def clean(item):
        return item.strip()

    return [clean(item) for item in items]


def other():
    return 1
