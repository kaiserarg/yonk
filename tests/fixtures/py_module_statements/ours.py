import sys

from app import create_app

app = create_app()


def legacy_handler(request):
    return "legacy"
app.config["DEBUG"] = "--debug" in sys.argv
app.register_blueprint("api", url_prefix="/api/v2")


def main():
    app.run()


if __name__ == "__main__":
    main()
