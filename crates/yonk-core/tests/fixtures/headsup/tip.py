from dataclasses import dataclass


@dataclass
class Order:
    id: str
    amount: int
    note: str = ""
    currency: str = "USD"


def charge(order: Order, retries: int = 3) -> bool:
    """Charge the order, logging each try."""
    # log first
    log(order)
    return gateway.charge(order.id, order.amount, retries)


def refund(order: Order, reason: str) -> None:
    gateway.refund(order.id, reason)


def _audit(order):
    log(order)
