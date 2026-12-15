class Client:
    def __init__(self, session):
        self.session = session

    async def get(self, path):
        return await self.session.get(path)

    async def post(self, path, body):
        return await self.session.post(path, body)

    async def delete(self, path):
        return await self.session.delete(path)
