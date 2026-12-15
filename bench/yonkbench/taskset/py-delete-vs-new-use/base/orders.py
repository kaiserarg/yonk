def order_total(lines):
    return sum(qty * price for qty, price in lines)


def legacy_total(lines):
    """Deprecated: use order_total."""
    return order_total(lines)
