def run(items):
    for item in items:
        handle(item, strict=True)
    finish()
