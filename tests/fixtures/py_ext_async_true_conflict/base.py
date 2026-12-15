import asyncio


async def poll(client):
    await asyncio.sleep(1)
    return await client.status()


async def close(client):
    await client.close()
