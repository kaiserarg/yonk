from prices import net


def line(gross):
    return f"net {net(gross)}"
