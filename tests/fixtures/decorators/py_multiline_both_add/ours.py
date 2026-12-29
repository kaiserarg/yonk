from app import route, login_required


@route(
    "/users",
    methods=["GET", "POST"],  # (both verbs
)
def users(request):
    return list_users(request)
