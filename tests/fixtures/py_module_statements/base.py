import sys

from app import create_app

app = create_app()


def legacy_handler(request):
    return "legacy"
app.config["DEBUG"] = False
app.register_blueprint("api", url_prefix="/api")


def main():
    app.run()


if __name__ == "__main__":
    main()
