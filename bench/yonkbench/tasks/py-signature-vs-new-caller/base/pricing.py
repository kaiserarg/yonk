def price(amount):
    return round(amount * 1.2, 2)


def invoice(items):
    return sum(price(i) for i in items)
