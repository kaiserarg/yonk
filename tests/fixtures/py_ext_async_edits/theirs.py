import asyncio


async def fetch(url):
    await asyncio.sleep(0.1)
    return url


async def fetch_all(urls):
    return await asyncio.gather(*(fetch(url) for url in urls))
