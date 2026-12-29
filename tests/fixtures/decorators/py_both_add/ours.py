import functools

from app import app, login_required, retry


@app.route("/users")
@functools.cache
def list_users(db):
    rows = db.query("select * from users")
    names = [r.name for r in rows]
    names.sort()
    return names


def ping():
    return "pong"
