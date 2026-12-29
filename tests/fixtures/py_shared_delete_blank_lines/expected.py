class Cache:
    def size(self):
        return len(self.data)

    def put(self, key, value):
        if not key:
            raise ValueError("empty key")
        self.data[key] = value
