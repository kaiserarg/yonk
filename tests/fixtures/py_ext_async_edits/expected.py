import asyncio


async def fetch(url, timeout=5):
    await asyncio.sleep(0.1)
    return url


async def fetch_all(urls):
    return await asyncio.gather(*(fetch(url) for url in urls))
