def fmt(amount):
    return f"${amount:.2f}"


def receipt(items):
    return "\n".join(f"{name}: {fmt(price)}" for name, price in items)


def total(items):
    return sum(price for _, price in items)


def is_free(items):
    return total(items) == 0
