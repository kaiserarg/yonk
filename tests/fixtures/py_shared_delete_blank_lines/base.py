class Cache:
    def get(self, key):
        return self.data.get(key)

    def peek(self, key):
        return key in self.data

    def put(self, key, value):
        self.data[key] = value
