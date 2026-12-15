#!/usr/bin/env python3
"""Validate GitHub issue forms and the issue-template chooser config.

Usage: check_issue_templates.py [DIR]   (default: .github/ISSUE_TEMPLATE)

Parses every *.yml / *.yaml in DIR and checks it against the parts of
GitHub's issue-forms schema that, when broken, make GitHub silently drop the
form from the "New issue" page. config.yml is checked as the template chooser
config. Exits 0 when all files are valid, 1 with one line per problem
otherwise, 2 when PyYAML is missing or DIR does not exist.

Run by crates/yonk/tests/issue_templates.rs, so `cargo test` (CI and
swarm/verify.sh) covers it.
"""

import re
import sys
from pathlib import Path

try:
    import yaml
except ImportError:  # pragma: no cover - environment problem
    print("check_issue_templates: PyYAML is not installed", file=sys.stderr)
    sys.exit(2)

ELEMENT_TYPES = {"markdown", "textarea", "input", "dropdown", "checkboxes"}
TOP_KEYS = {"name", "description", "title", "labels", "assignees", "projects", "type", "body"}
CONFIG_KEYS = {"blank_issues_enabled", "contact_links"}
ID_RE = re.compile(r"^[A-Za-z0-9_-]+$")


class UniqueKeyLoader(yaml.SafeLoader):
    """SafeLoader that rejects duplicate mapping keys (PyYAML keeps the last)."""


def _construct_mapping(loader, node, deep=False):
    seen = set()
    for key_node, _ in node.value:
        key = loader.construct_object(key_node, deep=deep)
        if key in seen:
            raise yaml.constructor.ConstructorError(
                None, None, f"duplicate key {key!r}", key_node.start_mark
            )
        seen.add(key)
    return yaml.SafeLoader.construct_mapping(loader, node, deep=deep)


UniqueKeyLoader.add_constructor(
    yaml.resolver.BaseResolver.DEFAULT_MAPPING_TAG, _construct_mapping
)


def nonempty_str(value):
    return isinstance(value, str) and value.strip() != ""


def str_list(value):
    return isinstance(value, list) and all(nonempty_str(v) for v in value)


def check_config(doc, err):
    if not isinstance(doc, dict):
        err("config must be a mapping")
        return
    for key in doc:
        if key not in CONFIG_KEYS:
            err(f"unknown key {key!r}")
    if "blank_issues_enabled" in doc and not isinstance(doc["blank_issues_enabled"], bool):
        err("blank_issues_enabled must be true or false")
    links = doc.get("contact_links", [])
    if not isinstance(links, list):
        err("contact_links must be a list")
        return
    for i, link in enumerate(links):
        where = f"contact_links[{i}]"
        if not isinstance(link, dict):
            err(f"{where} must be a mapping")
            continue
        for key in ("name", "url", "about"):
            if not nonempty_str(link.get(key)):
                err(f"{where}.{key} is required and must be a non-empty string")
        extra = set(link) - {"name", "url", "about"}
        if extra:
            err(f"{where} has unknown keys {sorted(extra)}")
        url = link.get("url")
        if isinstance(url, str) and not url.startswith(("https://", "http://")):
            err(f"{where}.url must be an http(s) URL")


def check_element(i, el, err, ids, labels):
    where = f"body[{i}]"
    if not isinstance(el, dict):
        err(f"{where} must be a mapping")
        return
    kind = el.get("type")
    if kind not in ELEMENT_TYPES:
        err(f"{where}.type must be one of {sorted(ELEMENT_TYPES)}, got {kind!r}")
        return
    where = f"{where} ({kind})"
    extra = set(el) - {"type", "id", "attributes", "validations"}
    if extra:
        err(f"{where} has unknown keys {sorted(extra)}")
    if "id" in el:
        el_id = el["id"]
        if not isinstance(el_id, str) or not ID_RE.match(el_id):
            err(f"{where}.id must contain only letters, digits, '-' and '_'")
        elif el_id in ids:
            err(f"{where}.id {el_id!r} is used twice")
        else:
            ids.add(el_id)
    attrs = el.get("attributes")
    if not isinstance(attrs, dict):
        err(f"{where}.attributes is required and must be a mapping")
        return
    validations = el.get("validations")
    if kind == "markdown":
        if "id" in el:
            err(f"{where} must not have an id")
        if validations is not None:
            err(f"{where} must not have validations")
        if not nonempty_str(attrs.get("value")):
            err(f"{where}.attributes.value is required")
        return
    label = attrs.get("label")
    if not nonempty_str(label):
        err(f"{where}.attributes.label is required")
    elif label in labels:
        err(f"{where}.attributes.label {label!r} is used twice")
    else:
        labels.add(label)
    if validations is not None:
        if not isinstance(validations, dict) or set(validations) - {"required"}:
            err(f"{where}.validations may only contain 'required'")
        elif not isinstance(validations.get("required", False), bool):
            err(f"{where}.validations.required must be true or false")
    if kind == "dropdown":
        options = attrs.get("options")
        if not str_list(options) or not options:
            err(f"{where}.attributes.options must be a non-empty list of strings")
        elif len(set(options)) != len(options):
            err(f"{where}.attributes.options has duplicates")
        elif any(o.strip().lower() == "none" for o in options):
            err(f"{where}.attributes.options must not contain 'None' (reserved)")
    elif kind == "checkboxes":
        options = attrs.get("options")
        if not isinstance(options, list) or not options:
            err(f"{where}.attributes.options must be a non-empty list")
        else:
            for j, opt in enumerate(options):
                if not isinstance(opt, dict) or not nonempty_str(opt.get("label")):
                    err(f"{where}.attributes.options[{j}].label is required")
    elif "options" in attrs:
        err(f"{where}.attributes.options is only valid for dropdown and checkboxes")
    if kind != "textarea" and "render" in attrs:
        err(f"{where}.attributes.render is only valid for textarea")


def check_form(doc, err):
    if not isinstance(doc, dict):
        err("issue form must be a mapping")
        return
    for key in doc:
        if key not in TOP_KEYS:
            err(f"unknown top-level key {key!r}")
    for key in ("name", "description"):
        if not nonempty_str(doc.get(key)):
            err(f"{key} is required and must be a non-empty string")
    if "title" in doc and not isinstance(doc["title"], str):
        err("title must be a string")
    for key in ("labels", "assignees", "projects"):
        if key in doc and not (str_list(doc[key]) or nonempty_str(doc[key])):
            err(f"{key} must be a list of strings or a comma-separated string")
    body = doc.get("body")
    if not isinstance(body, list) or not body:
        err("body is required and must be a non-empty list")
        return
    ids, labels = set(), set()
    for i, el in enumerate(body):
        check_element(i, el, err, ids, labels)
    if all(isinstance(el, dict) and el.get("type") == "markdown" for el in body):
        err("body needs at least one non-markdown field")


def check_file(path):
    problems = []

    def err(msg):
        problems.append(f"{path}: {msg}")

    try:
        doc = yaml.load(path.read_text(encoding="utf-8"), Loader=UniqueKeyLoader)
    except (OSError, UnicodeDecodeError, yaml.YAMLError) as exc:
        err(f"cannot parse: {exc}".replace("\n", " "))
        return problems
    if path.stem == "config":
        check_config(doc, err)
    else:
        check_form(doc, err)
    return problems


def main(argv):
    directory = Path(argv[1] if len(argv) > 1 else ".github/ISSUE_TEMPLATE")
    if not directory.is_dir():
        print(f"check_issue_templates: {directory} is not a directory", file=sys.stderr)
        return 2
    files = sorted(p for p in directory.iterdir() if p.suffix in (".yml", ".yaml"))
    problems = [p for f in files for p in check_file(f)]
    for line in problems:
        print(line)
    if not problems:
        print(f"check_issue_templates: {len(files)} file(s) OK")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
