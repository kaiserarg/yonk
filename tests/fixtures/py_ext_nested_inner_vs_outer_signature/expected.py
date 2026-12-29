def process(items, keep_empty=False):
    def clean(item):
        return item.strip().lower()

    return [clean(item) for item in items if keep_empty or item]


def other():
    return 1
