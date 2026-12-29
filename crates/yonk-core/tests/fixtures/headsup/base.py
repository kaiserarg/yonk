from dataclasses import dataclass


@dataclass
class Order:
    id: str
    amount: int
    note: str = ""


def charge(order: Order, retries: int = 3) -> bool:
    """Charge the order."""
    return gateway.charge(order.id, order.amount, retries)


def refund(order: Order) -> None:
    gateway.refund(order.id)


def audit(order):
    log(order)
