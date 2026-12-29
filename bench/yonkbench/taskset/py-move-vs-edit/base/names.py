def full_name(first, last):
    return f"{clean(first)} {clean(last)}"


def initials(first, last):
    return clean(first)[:1] + clean(last)[:1]


def clean(s):
    return s.strip()
