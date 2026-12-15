from app import retry


@retry(5)
def fetch(url):
    return url.strip()
