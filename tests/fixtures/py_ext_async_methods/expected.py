class Client:
    def __init__(self, session):
        self.session = session

    async def get(self, path, params=None):
        return await self.session.get(path, params=params)

    async def post(self, path, body):
        return await self.session.post(path, body)

    async def delete(self, path):
        return await self.session.delete(path)
