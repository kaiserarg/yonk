#!/usr/bin/env python3
"""Tests for the project site: python3 site/test_site.py

Offline, standard library only. They build the site into a temporary
directory and check:

- the build works offline and fails loudly on bad benchmark data;
- the page is conforming HTML (a strict structural validator below: nesting,
  void and end tags, duplicate ids and attributes, broken id references);
- the accessibility rules Lighthouse's accessibility audit scores (alt text,
  names for links and buttons, lang, title, heading order, table headers,
  ARIA tab relations, colour contrast of every text/background pair,
  zoom not disabled);
- the look follows the brand (the goose, its palette, its two typefaces,
  one colour each for agent A, agent B and a conflict);
- nothing is loaded from a third party at runtime;
- the benchmark tables and bars show exactly the numbers in the data files
  (or nothing by kind, when the data has no by_kind);
- the demo board is what `yonk demo` prints, and the hero's git and yonk results are what git merge-file and yonk merge
  really print for the hero's three files.
"""

from __future__ import annotations

import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from html.parser import HTMLParser
from pathlib import Path

SITE = Path(__file__).resolve().parent
ROOT = SITE.parent
sys.path.insert(0, str(SITE))

import build_site  # noqa: E402

VOID = {"area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"}
# Elements that may not appear inside <p> (they would close it implicitly).
BLOCK = {
    "address", "article", "aside", "blockquote", "div", "dl", "fieldset", "figcaption", "figure",
    "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hr", "main", "nav", "ol",
    "pre", "section", "table", "ul",
}
# Elements whose end tag HTML lets you omit; this site always writes them,
# so the validator treats them like any other element.
KNOWN = VOID | BLOCK | {
    "html", "head", "body", "title", "style", "script", "a", "abbr", "b", "button", "caption",
    "code", "em", "i", "kbd", "li", "noscript", "p", "small", "span", "strong", "sub", "sup",
    "tbody", "td", "tfoot", "th", "thead", "tr", "img", "svg", "path", "time", "label",
    "article", "dl", "dt", "dd", "blockquote", "select", "option", "textarea", "details", "summary", "defs", "symbol", "use", "clippath", "g", "rect", "circle", "text",
}
ARIA_ROLES = {"tab", "tablist", "tabpanel", "region", "navigation", "img", "note", "status"}


class Element:
    def __init__(self, tag, attrs, parent):
        self.tag, self.attrs, self.parent = tag, attrs, parent
        self.children: list = []

    def text(self) -> str:
        out = []
        for c in self.children:
            out.append(c if isinstance(c, str) else c.text())
        return "".join(out)

    def iter(self):
        yield self
        for c in self.children:
            if isinstance(c, Element):
                yield from c.iter()


class Validator(HTMLParser):
    """A strict structural HTML validator for this page."""

    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.errors: list[str] = []
        self.root = Element("#document", {}, None)
        self.cur = self.root
        self.doctype = None
        self.seen_tag = False

    def err(self, msg):
        self.errors.append(f"line {self.getpos()[0]}: {msg}")

    def handle_decl(self, decl):
        if self.seen_tag:
            self.err("doctype after the first element")
        self.doctype = decl

    def handle_starttag(self, tag, attrs):
        self.seen_tag = True
        names = [k for k, _ in attrs]
        if len(names) != len(set(names)):
            self.err(f"<{tag}> has a duplicate attribute")
        if tag not in KNOWN:
            self.err(f"unknown element <{tag}>")
        if tag in BLOCK and any(e.tag == "p" for e in self.ancestors()):
            self.err(f"<{tag}> inside <p>")
        if tag in ("a", "button") and any(e.tag in ("a", "button") for e in self.ancestors()):
            self.err(f"interactive <{tag}> nested in another interactive element")
        role = dict(attrs).get("role")
        if role is not None and role not in ARIA_ROLES:
            self.err(f"unexpected role {role!r}")
        el = Element(tag, dict(attrs), self.cur)
        self.cur.children.append(el)
        if tag not in VOID:
            self.cur = el

    def handle_startendtag(self, tag, attrs):
        # Inside <svg>, `<path/>` is an element with no content.
        if tag not in VOID and not any(e.tag == "svg" for e in self.ancestors()):
            self.err(f"self-closing non-void element <{tag}/>")
        self.handle_starttag(tag, attrs)
        if tag not in VOID:
            self.cur = self.cur.parent

    def handle_endtag(self, tag):
        if tag in VOID:
            self.err(f"end tag for void element </{tag}>")
            return
        if self.cur.tag != tag:
            self.err(f"</{tag}> closes <{self.cur.tag}>")
            return
        self.cur = self.cur.parent

    def handle_data(self, data):
        self.cur.children.append(data)

    def ancestors(self):
        e = self.cur
        while e is not None:
            yield e
            e = e.parent

    def close(self):
        super().close()
        if self.cur is not self.root:
            self.err(f"<{self.cur.tag}> never closed")


def parse(text: str) -> Validator:
    v = Validator()
    v.feed(text)
    v.close()
    return v


# ------------------------------------------------------------ contrast


def _lum(hex_color: str) -> float:
    h = hex_color.lstrip("#")
    if len(h) == 3:
        h = "".join(c * 2 for c in h)
    chans = [int(h[i : i + 2], 16) / 255 for i in (0, 2, 4)]
    lin = [c / 12.92 if c <= 0.03928 else ((c + 0.055) / 1.055) ** 2.4 for c in chans]
    return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]


def contrast(a: str, b: str) -> float:
    la, lb = sorted((_lum(a), _lum(b)), reverse=True)
    return (la + 0.05) / (lb + 0.05)


def css_themes(css: str) -> list[dict[str, str]]:
    blocks = re.findall(r":root[^{]*\{([^}]*)\}", css)
    themes, base = [], {}
    for i, block in enumerate(blocks):
        vals = dict(re.findall(r"--([\w-]+)\s*:\s*(#[0-9a-fA-F]{3,6})\s*;", block))
        base = vals if i == 0 else {**base, **vals}
        themes.append(base)
    return themes


# Every foreground/background pair the stylesheet uses for text.
TEXT_PAIRS = [
    ("ink", "paper"), ("ink", "grey"), ("soft", "paper"), ("soft", "grey"), ("soft", "ok"),
    ("ink", "a"), ("ink", "b"), ("a-ink", "grey"), ("b-ink", "grey"), ("night", "bill"), ("bill", "night"),
    ("bad-ink", "bad"), ("white", "night"), ("paper", "ink"), ("night-soft", "night"),
]
def yonk_binary() -> Path | None:
    candidates = [os.environ.get("YONK_BIN"), ROOT / "target" / "debug" / "yonk",
                  ROOT / "target" / "release" / "yonk", shutil.which("yonk")]
    return next((Path(c) for c in candidates if c and Path(c).is_file()), None)


BRAND = [
    {"night": "#0f1112", "paper": "#0f1112", "grey": "#17191b", "ink": "#f4f5f5",
     "bill": "#ff7a3d", "a": "#1b2c52", "b": "#35265c"},
    {"night": "#0f1112", "paper": "#ffffff", "grey": "#f4f5f5", "ink": "#0f1112",
     "bill": "#ff7a3d", "a": "#dfe9ff", "b": "#ece4fc"},
]


# --------------------------------------------------------------- tests


class SiteTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = Path(tempfile.mkdtemp(prefix="yonk-site-"))
        cls.out = build_site.build(cls.tmp / "dist", playground=cls.with_bundle())
        cls.html = (cls.out / "index.html").read_text(encoding="utf-8")
        cls.doc = parse(cls.html)
        cls.pages = {p.relative_to(cls.out).parent.as_posix().removeprefix("."): parse(p.read_text(encoding="utf-8"))
                     for p in sorted(cls.out.rglob("index.html"))}
        cls.bench = (cls.out / "benchmark/index.html").read_text(encoding="utf-8")
        cls.els = list(cls.doc.root.iter())
        cls.ids = {e.attrs["id"] for e in cls.els if "id" in e.attrs}

    @classmethod
    def with_bundle(cls) -> Path:
        """The playground with a stand-in WebAssembly bundle, so that its page is checked too."""
        src = cls.tmp / "playground"
        shutil.copytree(build_site.PLAYGROUND, src, ignore=shutil.ignore_patterns("pkg", "test"))
        (src / "pkg").mkdir()
        for f in ("yonk_wasm.js", "yonk_wasm_bg.wasm"):
            (src / "pkg" / f).write_text("stand-in")
        return src

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def find(self, tag):
        return [e for e in self.els if e.tag == tag]

    # build.sh ------------------------------------------------------------

    def test_build_sh_builds_offline(self):
        out = self.tmp / "via-sh"
        env = {k: v for k, v in os.environ.items() if not k.lower().endswith("_proxy")}
        env.update(http_proxy="http://127.0.0.1:9", https_proxy="http://127.0.0.1:9")
        r = subprocess.run(["sh", str(SITE / "build.sh"), "--out", str(out)],
                           capture_output=True, text=True, env=env, cwd="/")
        self.assertEqual(r.returncode, 0, r.stderr)
        for name in ("index.html", "style.css", "site.js", "favicon.svg", "theme.js", "flock.svg", "social-preview.png", "llms.txt",
                     "fonts/instrument-sans.woff2", "fonts/LICENSE.txt",
                     "llms-full.txt", ".nojekyll"):
            self.assertTrue((out / name).is_file(), name)

    def test_build_refuses_to_replace_an_unrelated_directory(self):
        other = self.tmp / "other"
        other.mkdir()
        (other / "keep.txt").write_text("x")
        with self.assertRaises(build_site.BuildError):
            build_site.build(other)
        self.assertTrue((other / "keep.txt").exists())

    def test_llms_txt_is_the_repo_file(self):
        self.assertEqual((self.out / "llms.txt").read_bytes(), (ROOT / "llms.txt").read_bytes())
        self.assertIn('href="./llms.txt"', self.html)

    # HTML validity -------------------------------------------------------

    def test_html_is_conforming(self):
        self.assertEqual(self.doc.errors, [])
        self.assertEqual((self.doc.doctype or "").lower(), "doctype html")
        self.assertNotIn("{{", self.html)

    def test_head(self):
        html_el = self.find("html")[0]
        self.assertEqual(html_el.attrs.get("lang"), "en")
        self.assertTrue(self.find("title")[0].text().strip())
        metas = self.find("meta")
        self.assertTrue(any(m.attrs.get("charset") == "utf-8" for m in metas))
        vp = [m for m in metas if m.attrs.get("name") == "viewport"]
        self.assertEqual(len(vp), 1)
        self.assertNotIn("user-scalable=no", vp[0].attrs["content"])
        self.assertNotIn("maximum-scale", vp[0].attrs["content"])

    def test_ids_unique_and_references_resolve(self):
        ids = [e.attrs["id"] for e in self.els if "id" in e.attrs]
        self.assertEqual(len(ids), len(set(ids)), "duplicate id")
        for e in self.els:
            for attr in ("aria-controls", "aria-labelledby", "aria-describedby", "for"):
                for ref in (e.attrs.get(attr) or "").split():
                    self.assertIn(ref, self.ids, f"{e.tag} {attr}={ref}")
            href = e.attrs.get("href") or ""
            if e.tag == "a" and href.startswith("#"):
                self.assertIn(href[1:], self.ids, href)

    # Accessibility (what Lighthouse's accessibility category audits) -----

    def test_images_have_alt_and_size(self):
        for img in self.find("img"):
            # alt="" marks decoration, which only the geese are.
            self.assertTrue(img.attrs.get("alt", "").strip() or img.attrs["src"] == "./flock.svg", img.attrs)
            self.assertIn("alt", img.attrs)
            self.assertTrue(img.attrs.get("width") and img.attrs.get("height"), img.attrs)

    def test_links_and_buttons_have_names(self):
        for e in self.find("a") + self.find("button"):
            name = e.attrs.get("aria-label") or e.text().strip()
            self.assertTrue(name, e.attrs)

    def test_one_h1_and_no_skipped_heading_level(self):
        heads = [int(e.tag[1]) for e in self.els if re.fullmatch(r"h[1-6]", e.tag)]
        self.assertEqual(heads.count(1), 1)
        self.assertEqual(heads[0], 1)
        for prev, cur in zip(heads, heads[1:]):
            self.assertLessEqual(cur, prev + 1, heads)

    def test_landmarks_and_skip_link(self):
        self.assertEqual(len(self.find("main")), 1)
        self.assertTrue(self.find("nav")[0].attrs.get("aria-label"))
        first_link = self.find("a")[0]
        self.assertEqual(first_link.attrs.get("href"), "#main")

    def test_tables_have_caption_and_scoped_headers(self):
        tables = self.find("table")
        self.assertTrue(tables)
        for t in tables:
            self.assertTrue(any(c.tag == "caption" for c in t.iter()))
            for th in (e for e in t.iter() if e.tag == "th"):
                self.assertIn(th.attrs.get("scope"), ("col", "row"))
        # A scrollable region must be focusable and named for keyboard users.
        for e in self.els:
            if e.attrs.get("role") == "region":
                self.assertEqual(e.attrs.get("tabindex"), "0")
                self.assertTrue(e.attrs.get("aria-labelledby") or e.attrs.get("aria-label"))

    def test_copy_buttons_copy_the_command_beside_them(self):
        buttons = [b for b in self.find("button") if "data-copy" in b.attrs]
        self.assertGreaterEqual(len(buttons), 4)
        for b in buttons:
            code = next(c for c in b.parent.children if isinstance(c, Element) and c.tag == "code")
            self.assertEqual(b.attrs["data-copy"], code.text())
            self.assertEqual(b.attrs.get("type"), "button")
            self.assertIn("hidden", b.attrs)  # site.js shows it

    def test_no_positive_tabindex(self):
        for e in self.els:
            if "tabindex" in e.attrs:
                self.assertLessEqual(int(e.attrs["tabindex"]), 0)

    def test_colour_contrast_meets_wcag_aa(self):
        css = (self.out / "style.css").read_text()
        themes = css_themes(css)
        self.assertEqual(len(themes), 2, "dark, then light")
        for i, theme in enumerate(themes):
            for fg, bg in TEXT_PAIRS:
                ratio = contrast(theme[fg], theme[bg])
                self.assertGreaterEqual(ratio, 4.5, f"scheme {i}: --{fg} on --{bg} is {ratio:.2f}")
        self.assertIn(":focus-visible", css)

    # Brand ---------------------------------------------------------------

    def test_brand_palette_and_type(self):
        self.assertNotIn(":root", (SITE / "playground/playground.css").read_text(), "it uses the site's")
        for name in ("src/style.css",):
            css = (SITE / name).read_text()
            themes = css_themes(css)
            self.assertEqual(len(themes), len(BRAND), name)
            for theme, brand in zip(themes, BRAND):
                for colour, value in brand.items():
                    self.assertEqual(theme[colour], value, f"{name}: --{colour}")
            # Dark without any choice or JavaScript; light only when picked.
            self.assertRegex(css, r":root\s*\{\s*color-scheme:\s*dark;", name)
            self.assertIn(':root[data-theme="light"]', css, name)
            self.assertNotIn("prefers-color-scheme", css, name)
            self.assertIn('"Instrument Sans"', css, name)
            self.assertIn('"Commit Mono"', css, name)

    def test_header_is_short_and_the_footer_has_every_page(self):
        nav, foot = self.find("nav")[0], self.find("footer")[0]
        top = [e.text().strip() for e in nav.children if not isinstance(e, str)]
        self.assertEqual([t for t in top if not t.startswith("Product")], ["Benchmark", "Docs"])
        links = {e.attrs["href"] for e in foot.iter() if e.tag == "a"}
        for page in ("checks", "queue", "tools", "benchmark", "docs"):
            self.assertIn(f"./{page}/", links)
            self.assertIn(f"./{page}/", {e.attrs["href"] for e in nav.iter() if e.tag == "a"})

    def test_goose_mark_and_flock(self):
        for tag in ("header", "footer"):
            root = self.find(tag)[0]
            self.assertIn("yonk", root.text())
            self.assertIn("#mark", [e.attrs.get("href") for e in root.iter() if e.tag == "use"])
        self.assertIn("mark", self.ids)
        # The logo on the page, the favicon and the banner are the goose in art/mark.txt.
        spec = importlib.util.spec_from_file_location("mark", SITE / "art" / "mark.py")
        mark = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mark)
        goose = re.findall(r' d="([^"]+)"', mark.paths((SITE / "art" / "mark.txt").read_text()))
        for f in (SITE / "src/layout.html", SITE / "src/favicon.svg", SITE.parent / "docs/social/social-preview.svg"):
            for d in goose:
                self.assertIn(d, f.read_text(), f.name)
        self.assertEqual([i.attrs["src"] for i in self.find("img")], ["./flock.svg"])

    def test_git_yonk_switch(self):
        shown = [b.attrs["data-show"] for b in self.find("button") if "data-show" in b.attrs]
        results = [f.attrs["data-result"] for f in self.find("figure") if "data-result" in f.attrs]
        self.assertEqual(shown, results)
        # Both results are in the page, unhidden, for readers without JavaScript.
        for f in self.find("figure"):
            self.assertNotIn("hidden", f.attrs)

    def test_install_commands(self):
        # `npx yonk-cli setup` registers a merge driver that is not on the PATH.
        self.assertNotIn("npx yonk-cli setup", self.html)
        self.assertIn("npm install -g yonk-cli", self.html)

    # No third parties ----------------------------------------------------

    def test_nothing_loads_from_a_third_party(self):
        for e in self.els:
            for attr in ("src", "srcset", "data", "poster"):
                if attr in e.attrs:
                    self.assertNotRegex(e.attrs[attr], r"^(https?:)?//", e.attrs)
            if e.tag == "link" and e.attrs.get("rel") != "canonical":
                self.assertNotRegex(e.attrs.get("href", ""), r"^(https?:)?//", e.attrs)
                self.assertTrue((self.out / e.attrs["href"]).is_file(), e.attrs)
            if e.tag in ("script", "img"):
                self.assertTrue((self.out / e.attrs["src"]).is_file(), e.attrs)
            self.assertNotEqual(e.tag, "iframe")
        self.assertFalse([s for s in self.find("script") if s.text().strip()], "no inline scripts")
        css = (self.out / "style.css").read_text()
        fonts = re.findall(r'url\("([^"]+)"\)', css)
        self.assertEqual(len(fonts), css.count("url("))
        for font in fonts:
            self.assertTrue((self.out / font).is_file(), font)
        self.assertNotIn("url(", (SITE / "playground/playground.css").read_text())
        self.assertNotIn("@import", css)
        js = (self.out / "site.js").read_text()
        for word in ("fetch", "XMLHttpRequest", "http", "sendBeacon", "WebSocket", "import("):
            self.assertNotIn(word, js)

    # Every page ----------------------------------------------------------

    def test_every_page_is_conforming_and_accessible(self):
        for name in ("", "checks", "queue", "tools", "benchmark", "docs", "docs/cli", "docs/quickstart", "docs/cli/check"):
            self.assertIn(name, self.pages)
        titles, descriptions = [], []
        for name, doc in self.pages.items():
            with self.subTest(page=name or "home"):
                els = list(doc.root.iter())
                self.assertEqual(doc.errors, [])
                ids = [e.attrs["id"] for e in els if "id" in e.attrs]
                self.assertEqual(len(ids), len(set(ids)), "duplicate id")
                heads = [int(e.tag[1]) for e in els if re.fullmatch(r"h[1-6]", e.tag)]
                self.assertEqual(heads.count(1), 1)
                self.assertEqual(sum(e.tag == "main" for e in els), 1)
                for e in els:
                    if e.tag in ("a", "button"):
                        self.assertTrue(e.attrs.get("aria-label") or e.text().strip(), e.attrs)
                    if e.attrs.get("role") == "region":
                        self.assertEqual(e.attrs.get("tabindex"), "0")
                        self.assertTrue(e.attrs.get("aria-labelledby") or e.attrs.get("aria-label"))
                    if e.tag == "script":
                        self.assertFalse(e.text().strip(), "no inline scripts")
                    for attr in ("src", "srcset", "poster"):
                        self.assertNotRegex(e.attrs.get(attr, ""), r"^(https?:)?//")
                text = doc.root.text()
                self.assertNotIn("npx yonk-cli setup", text)
                self.assertIsNone(re.search(r"cargo install yonk(?! --version)", text))
                self.assertIsNone(re.search(r"\byonk-[a-z0-9]*[0-9][a-z0-9]*\b(?<!yonk-1)", text), "an issue id")
                titles.append(next(e for e in els if e.tag == "title").text())
                descriptions.append(next(e.attrs["content"] for e in els if e.attrs.get("name") == "description"))
        self.assertEqual(len(titles), len(set(titles)), "each page has its own title")
        self.assertTrue(all(d.strip() for d in descriptions))

    def test_links_between_pages_resolve(self):
        ids = {name: {e.attrs["id"] for e in doc.root.iter() if "id" in e.attrs} for name, doc in self.pages.items()}
        for name, doc in self.pages.items():
            for e in doc.root.iter():
                for attr in ("href", "src"):
                    url = e.attrs.get(attr)
                    if url is None or e.tag == "use" or re.match(r"[a-z]+:", url):
                        continue
                    path, _, anchor = url.partition("#")
                    target = (self.out / name / path).resolve()
                    where = f"{name or 'home'}: {url}"
                    self.assertTrue(target.exists() and target.is_relative_to(self.out.resolve()), where)
                    page = target.relative_to(self.out.resolve()).as_posix().removeprefix(".")
                    if target.is_dir():
                        self.assertIn(page, self.pages, where)
                    if anchor and page in ids:
                        self.assertIn(anchor, ids[page], where)

    def test_links_to_the_repo_point_at_files_that_exist(self):
        for name, doc in self.pages.items():
            for e in doc.root.iter():
                m = re.match(re.escape(build_site.REPO_URL) + r"/(?:blob|tree)/main/([^#]*)", e.attrs.get("href", ""))
                if m:
                    self.assertTrue((ROOT / m[1]).exists(), f"{name}: {e.attrs['href']}")

    def test_every_command_has_a_page(self):
        cli = (ROOT / "docs" / "CLI.md").read_text(encoding="utf-8")
        names = {n.split()[0] for n in re.findall(r"^## `yonk ([^`]+)`$", cli, re.M)}
        self.assertEqual({p.removeprefix("docs/cli/") for p in self.pages if p.startswith("docs/cli/")}, names)
        # Nothing of `--help` is lost on the way: every option is on the page.
        for name in ("check", "claim", "queue", "verify"):
            section = build_site.cli_commands()[name]
            text = self.pages[f"docs/cli/{name}"].root.text()
            for option in set(re.findall(r"^ +(?:-\w, )?(--[\w-]+)", section, re.M)):
                if option not in ("--output-mode", "--budget", "--cursor", "--dry-run", "--help"):
                    self.assertIn(option, text, name)
        index = self.pages["docs/cli"].root.text()
        for option in ("--output-mode", "--budget", "--cursor", "--dry-run"):
            self.assertIn(option, index)

    def test_sitemap_lists_every_page(self):
        found = re.findall(r"<loc>([^<]+)</loc>", (self.out / "sitemap.xml").read_text())
        self.assertEqual(sorted(found), sorted(build_site.SITE_URL + (f"{p}/" if p else "") for p in self.pages))

    def test_terminal_output_is_what_yonk_prints(self):
        binary = yonk_binary()
        if binary is None:
            self.skipTest("no yonk binary: run cargo build -p yonk or set YONK_BIN")
        spec = importlib.util.spec_from_file_location("sessions", SITE / "data" / "sessions.py")
        sessions = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(sessions)
        saved = build_site.sessions()
        now = sessions.record(binary)

        def timeless(value) -> str:
            # A slow machine may print "1m ago" or "119m".
            text = re.sub(r"\d+m (ago|\))|in \d+m", "TIME", json.dumps(value, indent=1))
            # The queue names its version in what it lands, so these commits
            # change with each release. The others have to stay the same.
            for number, commit in re.findall(r"landed #(\d+) as ([0-9a-f]{10})", text):
                text = re.sub(commit + "[0-9a-f]*", f"LANDING-{number}", text)
            return text

        self.assertEqual(timeless(now), timeless(saved), "run python3 site/data/sessions.py")
        # The Checks page says plain git merged each pair (sessions.py fails if
        # it did not) and that yonk stops on all but the last.
        self.assertEqual([saved["breaks"][k]["exit"] for k, *_ in build_site.BREAK_TEXT], [2, 2, 2, 2, 2, 0])

    def test_queue_page_shows_a_break_that_tests_alone_miss(self):
        # sessions.py fails if a pull request does not pass on its own.
        q = build_site.sessions()["queue"]
        run, report = q["run"][1]["out"], q["wait"][0]["out"]
        for line in ("landed #11", "ejected #12", "landed #13"):
            self.assertIn(line, run)
        self.assertIn("expected 1200 cents, got 12.0 cents", report)
        self.assertEqual(q["policy"][1]["exit"], 1)
        text = self.pages["queue"].root.text()
        self.assertIn("67002 billed minutes in 10 days", text)

    def test_no_page_says_that_yonk_audit_records_merges(self):
        # `yonk audit` reads a log that nothing writes to yet.
        for name in ("", "checks", "queue", "tools", "benchmark"):
            self.assertNotIn("audit", self.pages[name].root.text().lower(), name)

    def test_pages_lead_with_wins_and_link_the_record(self):
        for name in ("", "checks", "queue", "tools", "benchmark"):
            text = re.sub(r"\s+", " ", self.pages[name].root.text()).lower()
            for phrase in ("honest", "misses included", "where yonk loses", "what it misses", "yonk is slower"):
                self.assertNotIn(phrase, text, name)
            # A run can have none found wrong; no page may promise it in general.
            for phrase in ("never wrong", "zero wrong merges", "no wrong merges", "never merges wrong"):
                self.assertNotIn(phrase, text, name)
        for html in (self.html, self.bench):
            self.assertIn("/blob/main/docs/BENCHMARK.md", html)
        self.assertIn("bench/main-breaks/fourth/README.md", (self.out / "checks/index.html").read_text())

    def test_agent_code_counts_are_the_run(self):
        d = json.loads((SITE / "data" / "agent-prs.json").read_text())
        run = json.loads((ROOT / "bench/runs/20270102T085429Z-agent-conflicts-19-repos/replay.json").read_text())
        code = [f for f in run["files"] if re.search(r"\.([cm]?[jt]sx?|py|go)$", f["path"])]
        self.assertEqual(d["code_files"], len(code))
        for t in d["tools"]:
            tool = t["name"].split()[0].lower()
            self.assertEqual(t["code"], sum(tool not in f["left"] for f in code), tool)
        # "Nearly half" in the headings.
        yonk = next(t for t in d["tools"] if t["name"] == "Yonk")
        self.assertTrue(0.45 <= yonk["removed"] / d["files"] < 0.5)
        readme = (ROOT / "README.md").read_text()
        for t in d["tools"]:
            row = next(line for line in readme.splitlines() if line.replace("**", "").startswith(f"| {t['name']} |"))
            row = row.replace("**", "")
            for want in (str(t["removed"]), str(t["code"]), f"{t['wrong']} of {t['checked']}"):
                self.assertIn(want, row)

    def test_human_merge_data_matches_docs_benchmark(self):
        d = json.loads((SITE / "data" / "human-merges.json").read_text())
        doc = (ROOT / "docs" / "BENCHMARK.md").read_text().replace("**", "")
        code = next(line for line in doc.splitlines() if line.startswith(f"| Code ({d['code_files']}) |"))
        for t in d["tools"]:
            share = f"{100 * t['removed'] / d['files']:.1f}%"
            self.assertIn(f"| {t['name']} | {t['removed']} | {share} | {t['added']} |", doc)
        self.assertEqual(code.split("|")[2:5], [f" {n} " for n in (40, 39, 70)])
        self.assertEqual({t["name"].split()[0]: t["code"] for t in d["tools"]}, {"Yonk": 40, "weave": 39, "Mergiraf": 70})

    # Playground ----------------------------------------------------------

    def fake_playground(self, name):
        """The real page with a stand-in WebAssembly bundle."""
        src = self.tmp / name
        shutil.copytree(build_site.PLAYGROUND, src, ignore=shutil.ignore_patterns("pkg", "test"))
        (src / "pkg").mkdir()
        for f in ("yonk_wasm.js", "yonk_wasm_bg.wasm"):
            (src / "pkg" / f).write_text("stand-in")
        return src

    def test_playground_is_published_and_linked(self):
        src = self.fake_playground("pg")
        out = build_site.build(self.tmp / "with-pg", playground=src, require_playground=True)
        html = (out / "index.html").read_text(encoding="utf-8")
        self.assertIn('href="./playground/"', html)
        for name in build_site.PLAYGROUND_FILES:
            self.assertEqual((out / "playground" / name).read_bytes(), (src / name).read_bytes(), name)
        # Everything the page and its modules load is in the published directory.
        page = (out / "playground/index.html").read_text(encoding="utf-8")
        page = re.sub(r'<link rel="canonical"[^>]*>', "", page)
        refs = re.findall(r'(?:src|<link[^>]*href)="([^"]+)"', page)
        for js in ("playground.js", "examples.js", "share.js"):
            text = (out / "playground" / js).read_text(encoding="utf-8")
            refs += re.findall(r'(?:from|import)\s*\(?\s*"(\./[^"]+)"', text)
        self.assertGreaterEqual(len(refs), 4, refs)
        for ref in refs:
            self.assertTrue((out / "playground" / ref).is_file(), ref)

    def test_playground_has_the_site_header_and_footer(self):
        def frame(name, tag):
            page = (self.out / name / "index.html").read_text(encoding="utf-8")
            part = page[page.index(f"<{tag}"):page.index(f"</{tag}>")]
            return re.sub(r' aria-current="page"', "", part)

        for tag in ("header", "footer"):
            self.assertEqual(frame("playground", tag), frame("checks", tag))

    def test_no_playground_link_without_the_bundle(self):
        src = self.fake_playground("pg-unbuilt")
        shutil.rmtree(src / "pkg")
        out = build_site.build(self.tmp / "no-pg", playground=src)
        self.assertNotIn("playground/", (out / "index.html").read_text(encoding="utf-8"))
        self.assertFalse((out / "playground").exists())
        with self.assertRaises(build_site.BuildError):
            build_site.build(self.tmp / "must-pg", playground=src, require_playground=True)

    # Benchmark -----------------------------------------------------------

    def test_benchmark_table_matches_the_data(self):
        path, data = build_site.load_bench()
        rows, totals = build_site.bench_rows(data)
        table = self.bench.split('id="bench-caption"', 1)[1]
        body = table.split("<tbody>", 1)[1].split("</tbody>", 1)[0]
        trs = re.findall(r"<tr>(.*?)</tr>", body)
        self.assertEqual(len(trs), len(rows))
        for tr, row in zip(trs, rows):
            self.assertIn(row["name"], tr)
            cells = re.findall(r'<td class="num[^"]*">([^<]*)</td>', tr)
            want = [row["merges"], row["git_conflicts"], row["yonk_conflicts"], row["conflicts_removed"],
                    row["conflicts_added"]]
            self.assertEqual(cells[:5], [f"{n:,}" for n in want])
            self.assertEqual(cells[5], f'{row["git_conflicted_merges"]:,} / {row["yonk_conflicted_merges"]:,}')
        foot = table.split("<tfoot>", 1)[1]
        self.assertIn(f'<td class="num">{totals["git_conflicts"]:,}</td>', foot)
        self.assertIn(f"{totals['merges']:,} real merges", self.bench)

    def test_the_run_shown_is_the_docs_headline_run(self):
        doc = (ROOT / "docs" / "BENCHMARK.md").read_text()
        self.assertIn(f"<!-- bench-table: {build_site.BENCH.relative_to(ROOT).as_posix()} -->", doc)
        _, totals = build_site.bench_rows(build_site.load_bench()[1])
        self.assertIn(f"<strong>{totals['conflicts_removed']}</strong> of {totals['git_conflicts']}", self.html)

    def test_bars_match_the_data(self):
        kinds, _, _ = build_site.by_kind_totals(build_site.load_bench()[1])
        for kind in ("code", "config", "changelog"):
            c = kinds[kind]
            self.assertIn(f"<span>{c['removed']} of {c['git_conflicts']}</span>", self.html)
        widths = [float(w) for w in re.findall(r"width:([\d.]+)%", self.html)]
        self.assertTrue(widths and all(0 < w <= 100 for w in widths), widths)

    def test_agent_pr_data_matches_docs_benchmark(self):
        d = json.loads((SITE / "data" / "agent-prs.json").read_text())
        # The rows must be in the section the page links to, and that the newest replay.
        path, anchor = d["source"].split("#")
        parts = re.split(r"(?m)^(?=## )", (ROOT / path).read_text())
        replays = [s for s in parts if "conflicted files again" in s.split("\n")[0]]
        heading = replays[0].split("\n")[0][3:].lower()
        self.assertEqual(anchor, re.sub(r"[^a-z0-9 -]", "", heading).replace(" ", "-"))
        doc = replays[0]
        self.assertIn(f"{d['files']} files are in {d['repos']} of them", " ".join(doc.split()))
        for t in d["tools"]:
            row = f"| {t['name']} | {t['removed']} | {t['share']} | {t['checked']} | {t['wrong']} | {t['unsure']} |"
            self.assertIn(row, doc)
            wrong = f"{t['wrong']} wrong" if t["wrong"] else "none found wrong"
            wrong += f", {t['unsure']} unclear" if t["unsure"] else ""
            self.assertIn(f"<span>{t['removed']} merged, {wrong}</span>", self.html)
            if t["name"] == "Yonk":
                self.assertEqual(t["checked"], t["removed"])
            else:
                self.assertIn(f"{t['checked']} of {t['removed']} for {t['name'].split()[0]}", self.html)

    def test_unclear_merges_are_colored_and_named_and_git_is_last(self):
        d = json.loads((SITE / "data" / "agent-prs.json").read_text())
        runs = ROOT / "bench/runs"
        checks = [c for r in ("20261225T164533Z-agent-prs-19-repos", "20261230T043347Z-agent-conflicts-19-repos",
                            "20270102T085429Z-agent-conflicts-19-repos")
                  for c in json.loads((runs / r / "checks.json").read_text())]
        unsure = {(c["repo"].split("+")[0], c["merge"][:12], c["path"].rsplit("/", 1)[-1])
                  for c in checks if c["tool"] == "yonk" and c["verdict"] == "unsure"}
        self.assertEqual({(u["repo"], u["merge"], u["file"]) for u in d["unclear"]}, unsure)
        for html in (self.html, self.bench):
            chart = html.split("own pull requests</p>", 1)[1].split("Method and verdicts", 1)[0]
            bars, note = chart.split('<p class="small">', 1)
            self.assertEqual(bars.count('<i class="unclear"'), sum(t["unsure"] > 0 for t in d["tools"]))
            self.assertEqual(re.findall(r"<strong>(\w+)", bars)[-1], "Git")
            self.assertIn(f"0 merged, all {d['files']} left in conflict", bars)
            for u in d["unclear"]:
                self.assertIn(u["why"], note)
            self.assertIn("orange is wrong and teal is unclear", note)
        self.assertIn("0 merged, all 598 left in conflict", self.bench)

    def test_demo_board_is_what_yonk_demo_prints(self):
        saved = (SITE / "data" / "demo.txt").read_text()
        board = self.html.split('<table class="board">', 1)[1].split("</table>", 1)[0]
        self.assertEqual(board.count('<th scope="row">'), 8)
        self.assertEqual((board.count('class="badge bad"'), board.count('class="badge missed"'),
                          board.count('class="badge ok"')), (3, 1, 1))
        # The page quotes the finding word for word.
        flag = next(line for line in saved.splitlines() if "yonk flags" in line)
        finding = self.html.split('<div class="finding">', 1)[1].split("</div>", 1)[0]
        words = re.sub(r"\s+", " ", re.sub(r"<[^>]+>", "", finding)).strip()
        self.assertEqual(flag.strip().replace("yonk flags ", "").replace("`", ""), words)
        binary = yonk_binary()
        if binary is None:
            self.skipTest("no yonk binary: run cargo build -p yonk or set YONK_BIN")
        r = subprocess.run([str(binary), "demo"], capture_output=True, text=True,
                           env={**os.environ, "YONK_AGENT": "0"})
        rows = [m.groups() for m in map(build_site.DEMO_ROW.match, r.stdout.splitlines()) if m]
        self.assertEqual(rows, [m.groups() for m in map(build_site.DEMO_ROW.match, saved.splitlines()) if m])

    def test_bad_benchmark_totals_fail_the_build(self):
        _, data = build_site.load_bench()
        data = json.loads(json.dumps(data))
        data["totals"]["git_conflicts"] += 1
        with self.assertRaises(build_site.BuildError):
            build_site.bench_rows(data)
        data = json.loads(json.dumps(data))
        del data["repos"][0]["summary"]["merges"]
        with self.assertRaises(build_site.BuildError):
            build_site.bench_rows(data)

    def test_yonk_bench_results_schema_builds(self):
        # The shape `bench/results.json` had when the repo last carried one.
        results = {
            "version": 1, "generated_at": "2026-12-12T04:16:14+00:00", "yonk_version": "yonk 0.0.1",
            "repos": [
                {"name": "a/b", "url": "https://github.com/a/b", "language": "go", "commit": "0" * 40,
                 "status": "ok", "summary": {"merges": 10, "git_conflicts": 4, "yonk_conflicts": 3,
                                             "conflicts_removed": 1, "git_conflicted_merges": 2,
                                             "yonk_conflicted_merges": 2, "skipped": 0}},
                {"name": "c/d", "status": "error", "summary": {}},
            ],
            "totals": {"merges": 10, "git_conflicts": 4, "yonk_conflicts": 3, "conflicts_removed": 1},
        }
        path = self.tmp / "results.json"
        path.write_text(json.dumps(results))
        out = build_site.build(self.tmp / "dist-results", path)
        page = (out / "index.html").read_text()
        self.assertIn("We replayed 10 real merges from 1 open-source repository", page)
        self.assertNotIn("c/d", page)
        self.assertEqual(parse(page).errors, [])

    def test_caught_breaks_are_not_counted_as_added(self):
        # `yonk bench` counts a conflict on a file git merged into a broken
        # result as a caught break, not an added conflict (bead yonk-ifd.1).
        summary = {"merges": 10, "git_conflicts": 4, "yonk_conflicts": 5, "conflicts_removed": 1,
                   "conflicts_added": 0, "caught_breaks": 2, "git_conflicted_merges": 2,
                   "yonk_conflicted_merges": 3, "skipped": 0}
        data = {"repos": [{"name": "a/b", "url": "https://github.com/a/b", "status": "ok",
                           "summary": summary}],
                "totals": {"git_conflicts": 4, "yonk_conflicts": 5, "conflicts_removed": 1}}
        rows, totals = build_site.bench_rows(data)
        self.assertEqual((rows[0]["conflicts_added"], totals["caught_breaks"]), (0, 2))
        page = self.build_page(data, "caught")
        self.assertIn("left 0 files in conflict that Git had merged correctly. It also stopped 2 that", page)
        bad = json.loads(json.dumps(data))
        bad["repos"][0]["summary"]["caught_breaks"] = 1
        with self.assertRaises(build_site.BuildError):
            build_site.bench_rows(bad)

    def by_kind_fixture(self, with_kinds: bool = True) -> dict:
        def repo(name, merges, kinds):
            git = sum(k[0] for k in kinds.values())
            removed = sum(k[1] for k in kinds.values())
            added = sum(k[2] for k in kinds.values())
            summary = {"merges": merges, "git_conflicts": git, "yonk_conflicts": git - removed + added,
                       "conflicts_removed": removed, "conflicts_added": added,
                       "git_conflicted_merges": 2, "yonk_conflicted_merges": 1}
            if with_kinds:
                summary["by_kind"] = {k: {"git_conflicts": g, "removed": r, "added": a}
                                      for k, (g, r, a) in kinds.items()}
            return {"name": name, "url": f"https://github.com/{name}", "language": "go",
                    "commit": "0" * 40, "status": "ok", "summary": summary}

        zero = (0, 0, 0)
        return {
            "version": 1, "generated_at": "2026-12-13T00:00:00+00:00", "yonk_version": "yonk 0.0.1",
            "repos": [
                repo("a/b", 10, {"code": (5, 2, 1), "lockfile": (3, 3, 0), "changelog": (4, 3, 0),
                                 "config": (2, 0, 0), "docs": (1, 0, 0), "other": zero}),
                repo("c/d", 20, {"code": (7, 1, 0), "lockfile": (1, 1, 0), "changelog": zero,
                                 "config": (6, 2, 0), "docs": zero, "other": zero}),
                {"name": "e/f", "status": "error", "summary": {"by_kind": {"code": {"git_conflicts": 99}}}},
            ],
        }

    def build_page(self, data: dict, name: str) -> str:
        path = self.tmp / f"{name}.json"
        path.write_text(json.dumps(data))
        page = (build_site.build(self.tmp / f"dist-{name}", path) / "index.html").read_text()
        self.assertEqual(parse(page).errors, [])
        self.assertNotIn("{{", page)
        return (self.tmp / f"dist-{name}" / "benchmark/index.html").read_text()

    def test_by_kind_section(self):
        page = self.build_page(self.by_kind_fixture(), "by-kind")
        section = page.split('id="kind-caption"', 1)[1].split("</table>", 1)[0]
        self.assertIn("summed over all 2 repositories", section)
        rows = dict(re.findall(r'<tr><th scope="row">([^<]+)</th>(.*?)</tr>', section))
        cells = {k: re.findall(r'<td class="num[^"]*">([^<]*)</td>', v) for k, v in rows.items()}
        # Sums of the two ok repos; the errored repo e/f is left out.
        self.assertEqual(cells["code"], ["12", "3", "25.0%", "1"])
        self.assertEqual(cells["lockfile"], ["4", "4", "100.0%", "0"])
        self.assertEqual(cells["changelog"], ["4", "3", "75.0%", "0"])
        self.assertEqual(cells["config"], ["8", "2", "25.0%", "0"])
        self.assertEqual(cells["docs"], ["1", "0", "0.0%", "0"])
        self.assertNotIn("other", cells)  # no conflicts of that kind at all
        self.assertEqual(cells["All kinds"], ["29", "12", "41.4%", "1"])
        self.assertIn("<span>3 of 12</span>", page)
        self.assertIn('<td class="num">29</td>', page.split("<tfoot>", 1)[1])

        # Sums are also computed straight from the data.
        kinds, with_kinds, ran = build_site.by_kind_totals(self.by_kind_fixture())
        self.assertEqual((with_kinds, ran), (2, 2))
        self.assertEqual(kinds["code"], {"git_conflicts": 12, "removed": 3, "added": 1})
        self.assertEqual(list(kinds), list(build_site.KINDS))

    def test_by_kind_partial_and_bad_data(self):
        data = self.by_kind_fixture()
        del data["repos"][1]["summary"]["by_kind"]
        page = self.build_page(data, "by-kind-partial")
        self.assertIn("the 1 of 2 repositories that report it", page)
        # A kind breakdown that does not add up to the repo's totals fails the build.
        for field, value in (("git_conflicts", 6), ("removed", 9), ("added", 5)):
            data = self.by_kind_fixture()
            data["repos"][0]["summary"]["by_kind"]["code"][field] = value
            with self.assertRaises(build_site.BuildError, msg=field):
                build_site.by_kind_totals(data)
        data = self.by_kind_fixture()
        data["repos"][0]["summary"]["by_kind"]["code"]["git_conflicts"] = "5"
        with self.assertRaises(build_site.BuildError):
            build_site.by_kind_totals(data)

    def test_by_kind_absent_is_skipped(self):
        data = self.by_kind_fixture(with_kinds=False)
        data["repos"].pop()  # the errored repo, which carries a by_kind
        self.assertIsNone(build_site.by_kind_totals(data))
        page = self.build_page(data, "no-kinds")
        self.assertNotIn("kind-caption", page)
        self.assertNotIn("<strong>Changelogs</strong>", page)

    # Hero ----------------------------------------------------------------

    def hero_files(self, d: Path):
        for name in ("base.ts", "ours.ts", "theirs.ts"):
            shutil.copyfile(SITE / "hero" / name, d / name)

    def test_hero_git_result_is_real(self):
        d = Path(tempfile.mkdtemp(dir=self.tmp))
        self.hero_files(d)
        r = subprocess.run(["git", "merge-file", "-p", "-L", "ours", "-L", "base", "-L", "theirs",
                            "ours.ts", "base.ts", "theirs.ts"], cwd=d, capture_output=True, text=True)
        self.assertEqual(r.returncode, 1, "git must report one conflict")
        self.assertEqual(r.stdout, (SITE / "hero" / "git.ts").read_text())

    def test_hero_yonk_result_is_real(self):
        binary = yonk_binary()
        if binary is None:
            self.skipTest("no yonk binary: run cargo build -p yonk or set YONK_BIN")
        d = Path(tempfile.mkdtemp(dir=self.tmp))
        self.hero_files(d)
        r = subprocess.run([str(binary), "merge", "--output", "out.ts", "base.ts", "ours.ts", "theirs.ts",
                            "src/auth.ts"], cwd=d, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual((d / "out.ts").read_text(), (SITE / "hero" / "yonk.ts").read_text())

    def test_hero_marks_conflict_and_both_additions(self):
        self.assertEqual(self.html.count('class="line marker"'), 3)
        self.assertIn('class="line add-ours">export function logout', self.html)
        self.assertIn('class="line add-theirs">export function refresh', self.html)


if __name__ == "__main__":
    unittest.main()
