def process(items):
    def clean(item):
        return item.strip().lower()

    return [clean(item) for item in items]


def other():
    return 1
