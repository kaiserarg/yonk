import asyncio


async def fetch(url, timeout=5):
    await asyncio.sleep(0.1)
    return url


async def fetch_all(urls):
    results = []
    for url in urls:
        results.append(await fetch(url))
    return results
