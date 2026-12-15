from app import route, login_required


@login_required
def users(request):
    return list_users(request)
