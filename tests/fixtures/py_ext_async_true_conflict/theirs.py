import asyncio


async def poll(client):
    await asyncio.sleep(0.5)
    return await client.status()


async def close(client):
    await client.close()
