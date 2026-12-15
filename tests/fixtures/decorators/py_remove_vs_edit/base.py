from app import retry


@retry(3)
def fetch(url):
    return url.strip()
