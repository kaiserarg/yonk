class Cache:
    def get(self, key):
        return self.data.get(key)

    def size(self):
        return len(self.data)

    def put(self, key, value):
        self.data[key] = value
