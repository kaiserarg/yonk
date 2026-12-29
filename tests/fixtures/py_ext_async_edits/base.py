import asyncio


async def fetch(url):
    await asyncio.sleep(0.1)
    return url


async def fetch_all(urls):
    results = []
    for url in urls:
        results.append(await fetch(url))
    return results
