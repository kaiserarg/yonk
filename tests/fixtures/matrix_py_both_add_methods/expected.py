class Counter:
    def __init__(self):
        self.n = 0

    def increment(self):
        self.n += 1

    def decrement(self):
        self.n -= 1

    def reset(self):
        self.n = 0

    def get(self):
        return self.n
