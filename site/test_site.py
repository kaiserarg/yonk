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
- the look follows the whiteboard's "Precision" design (dark only, its
  colour tokens and type, the phosphor logo, green and red only in the
  product views);
- nothing is loaded from a third party at runtime;
- the benchmark table shows exactly the numbers in the data file, and the
  by-kind table their sums (or nothing, when the data has no by_kind);
- the hero's git and yonk results are what git merge-file and yonk merge
  really print for the hero's three files.
"""

from __future__ import annotations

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
}
ARIA_ROLES = {"tab", "tablist", "tabpanel", "region", "navigation", "img", "note"}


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
        if tag not in VOID:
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
    blocks = re.findall(r":root\s*\{([^}]*)\}", css)
    themes, base = [], {}
    for i, block in enumerate(blocks):
        vals = dict(re.findall(r"--([\w-]+)\s*:\s*(#[0-9a-fA-F]{3,6})\s*;", block))
        base = vals if i == 0 else {**base, **vals}
        themes.append(base)
    return themes


# Every foreground/background pair the stylesheet uses for text.
TEXT_PAIRS = [
    ("ink", "bg"), ("body", "bg"), ("muted", "bg"), ("accent", "bg"),
    ("ink", "surface"), ("body", "surface"), ("muted", "surface"), ("accent", "surface"),
    ("ink", "surface-2"), ("muted", "surface-2"), ("accent", "surface-2"),
    ("ink", "code-bg"), ("body", "code-bg"), ("muted", "code-bg"),
    ("btn-ink", "btn"), ("badge-ink", "badge-bg"),
    ("add-ink", "add-bg"),
    ("bad-ink", "bad-bg"), ("bad-ink", "surface"),
]

# The whiteboard's "Precision" frame (page "Web product page and website
# designs", "Yonk website: Precision, desktop 1440"): its colour tokens.
PRECISION_TOKENS = {
    "bg": "#08090a", "surface": "#0c0d0f", "surface-2": "#0e0f12", "ink": "#ededeb",
    "body": "#a3a8b0", "muted": "#8b9099", "rule": "#1a1c1f", "rule-strong": "#2a2d31",
    "btn": "#ededeb", "btn-ink": "#08090a", "accent": "#6fcf87",
    "badge-bg": "#14301c", "badge-ink": "#8fe0a2", "add-ink": "#a6e3b3", "bad-ink": "#e5848a",
}
# Green and red belong to the product views and the logo only.
PRODUCT_COLOURS = ("--accent", "--add-", "--bad-", "--badge-")
PRODUCT_SELECTORS = (".merge", ".pip", ".result", ".line", ".win", ".eyebrow")


# --------------------------------------------------------------- tests


class SiteTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = Path(tempfile.mkdtemp(prefix="yonk-site-"))
        cls.out = build_site.build(cls.tmp / "dist")
        cls.html = (cls.out / "index.html").read_text(encoding="utf-8")
        cls.doc = parse(cls.html)
        cls.els = list(cls.doc.root.iter())
        cls.ids = {e.attrs["id"] for e in cls.els if "id" in e.attrs}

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
        for name in ("index.html", "style.css", "tabs.js", "favicon.svg", "demo.gif", "llms.txt",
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
        self.assertIn('href="llms.txt"', self.html)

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
            self.assertTrue(img.attrs.get("alt", "").strip(), img.attrs)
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

    def test_tabs_follow_the_aria_pattern(self):
        tabs = [e for e in self.els if e.attrs.get("role") == "tab"]
        panels = [e for e in self.els if e.attrs.get("role") == "tabpanel"]
        self.assertEqual(len(tabs), 5)
        self.assertEqual(len(tabs), len(panels))
        self.assertEqual([t.attrs.get("aria-selected") for t in tabs].count("true"), 1)
        for tab in tabs:
            self.assertEqual(tab.parent.attrs.get("role"), "tablist")
            panel = next(p for p in panels if p.attrs["id"] == tab.attrs["aria-controls"])
            self.assertEqual(panel.attrs["aria-labelledby"], tab.attrs["id"])
            self.assertEqual(tab.attrs.get("type"), "button")
        js = (self.out / "tabs.js").read_text()
        for key in ("ArrowRight", "ArrowLeft", "Home", "End", "aria-selected"):
            self.assertIn(key, js)

    def test_no_positive_tabindex(self):
        for e in self.els:
            if "tabindex" in e.attrs:
                self.assertLessEqual(int(e.attrs["tabindex"]), 0)

    def test_colour_contrast_meets_wcag_aa(self):
        css = (self.out / "style.css").read_text()
        themes = css_themes(css)
        self.assertEqual(len(themes), 1, "one :root block: the Precision design is dark only")
        for i, theme in enumerate(themes):
            for fg, bg in TEXT_PAIRS:
                ratio = contrast(theme[fg], theme[bg])
                self.assertGreaterEqual(ratio, 4.5, f"scheme {i}: --{fg} on --{bg} is {ratio:.2f}")
        self.assertIn(":focus-visible", css)

    # Precision design -----------------------------------------------------

    def test_precision_is_dark_only(self):
        css = (self.out / "style.css").read_text()
        metas = {m.attrs.get("name"): m.attrs.get("content") for m in self.find("meta")}
        self.assertEqual(metas.get("color-scheme"), "dark")
        self.assertRegex(css, r":root\s*\{[^}]*color-scheme:\s*dark;")
        self.assertNotIn("prefers-color-scheme", css)

    def test_precision_tokens_and_type(self):
        css = (self.out / "style.css").read_text()
        theme = css_themes(css)[0]
        for name, value in PRECISION_TOKENS.items():
            self.assertEqual(theme.get(name, "").lower(), value, f"--{name}")
        sans = re.search(r"--sans:\s*([^;]+);", css).group(1)
        mono = re.search(r"--mono:\s*([^;]+);", css).group(1)
        self.assertTrue(sans.startswith('"SF Pro Display", "Inter Display", "Inter"'), sans)
        self.assertTrue(mono.startswith('"Berkeley Mono", "JetBrains Mono"'), mono)
        h1 = re.search(r"(?m)^h1 \{([^}]*)\}", css).group(1)
        self.assertIn("letter-spacing: -0.045em", h1)
        self.assertRegex(css, r"h1, h2, h3 \{ font-weight: 600; \}")

    def test_precision_phosphor_logo_in_header_and_footer(self):
        header = self.find("header")[0]
        footer = self.find("footer")[0]
        for root in (header, footer):
            logos = [e for e in root.iter() if "ylogo" in e.attrs.get("class", "").split()]
            self.assertEqual(len(logos), 1)
            self.assertEqual(logos[0].text().strip(), "yonk")

    def test_precision_green_and_red_only_in_product_views(self):
        css = (self.out / "style.css").read_text()
        css = re.sub(r"/\*.*?\*/", "", css, flags=re.S)
        for selectors, body in re.findall(r"([^{}]+)\{([^{}]*)\}", css):
            selectors = selectors.strip()
            if selectors.startswith(":root") or selectors.startswith("@"):
                continue
            if not any(f"var({c}" in body for c in PRODUCT_COLOURS):
                continue
            for sel in selectors.split(","):
                self.assertTrue(sel.strip().startswith(PRODUCT_SELECTORS),
                                f"product colour outside the product views: {sel.strip()}")

    # No third parties ----------------------------------------------------

    def test_nothing_loads_from_a_third_party(self):
        for e in self.els:
            for attr in ("src", "srcset", "data", "poster"):
                if attr in e.attrs:
                    self.assertNotRegex(e.attrs[attr], r"^(https?:)?//", e.attrs)
            if e.tag == "link":
                self.assertNotRegex(e.attrs.get("href", ""), r"^(https?:)?//", e.attrs)
                self.assertTrue((self.out / e.attrs["href"]).is_file(), e.attrs)
            if e.tag in ("script", "img"):
                self.assertTrue((self.out / e.attrs["src"]).is_file(), e.attrs)
            self.assertNotEqual(e.tag, "iframe")
        self.assertFalse([s for s in self.find("script") if s.text().strip()], "no inline scripts")
        css = (self.out / "style.css").read_text()
        self.assertNotIn("url(", css)
        self.assertNotIn("@import", css)
        js = (self.out / "tabs.js").read_text()
        for word in ("fetch", "XMLHttpRequest", "http", "sendBeacon", "WebSocket", "import("):
            self.assertNotIn(word, js)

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
        self.assertIn('href="playground/"', html)
        for name in build_site.PLAYGROUND_FILES:
            self.assertEqual((out / "playground" / name).read_bytes(), (src / name).read_bytes(), name)
        # Everything the page and its modules load is in the published directory.
        page = (out / "playground/index.html").read_text(encoding="utf-8")
        refs = re.findall(r'(?:src|<link[^>]*href)="([^"]+)"', page)
        for js in ("playground.js", "examples.js", "share.js"):
            text = (out / "playground" / js).read_text(encoding="utf-8")
            refs += re.findall(r'(?:from|import)\s*\(?\s*"(\./[^"]+)"', text)
        self.assertGreaterEqual(len(refs), 4, refs)
        for ref in refs:
            self.assertTrue((out / "playground" / ref).is_file(), ref)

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
        body = self.html.split("<tbody>", 1)[1].split("</tbody>", 1)[0]
        trs = re.findall(r"<tr>(.*?)</tr>", body)
        self.assertEqual(len(trs), len(rows))
        for tr, row in zip(trs, rows):
            self.assertIn(row["name"], tr)
            cells = re.findall(r'<td class="num[^"]*">([^<]*)</td>', tr)
            want = [row["merges"], row["git_conflicts"], row["yonk_conflicts"], row["conflicts_removed"],
                    row["conflicts_added"]]
            self.assertEqual(cells[:5], [f"{n:,}" for n in want])
            self.assertEqual(cells[5], f'{row["git_conflicted_merges"]:,} / {row["yonk_conflicted_merges"]:,}')
        foot = self.html.split("<tfoot>", 1)[1]
        self.assertIn(f'<td class="num">{totals["git_conflicts"]:,}</td>', foot)
        self.assertIn(f"{totals['merges']:,} real merges", self.html)

    def test_checked_in_data_matches_docs_benchmark(self):
        # site/data/benchmark.json is a transcription: every repo row must
        # appear, with the same numbers, in docs/BENCHMARK.md.
        data = json.loads((SITE / "data" / "benchmark.json").read_text())
        doc = (ROOT / "docs" / "BENCHMARK.md").read_text()
        for repo in data["repos"]:
            s = repo["summary"]
            row = (f"| {repo['name']} (`{repo['commit']}`) | {s['merges']} | {s['git_conflicts']} | "
                   f"{s['conflicts_removed']} | {s['conflicts_added']} | "
                   f"{s['git_conflicted_merges']} / {s['yonk_conflicted_merges']} | {repo['seconds']} s |")
            self.assertIn(row, doc)

    def test_bad_benchmark_totals_fail_the_build(self):
        _, data = build_site.load_bench(SITE / "data" / "benchmark.json")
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
        self.assertIn("Over 10 real merges in 1 open-source repository", page)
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
        self.assertIn("left 0 files conflicted that Git had merged. It also flagged 2 files", page)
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
        return page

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
        self.assertIn("17 of the 29 files Git left conflicted were not code.", page)
        # Placed after the per-repo table, whose total it repeats.
        self.assertLess(page.index('id="bench-caption"'), page.index('id="kind-caption"'))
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
        self.assertNotIn("By kind of file", page)
        self.assertEqual(page.count("<table>"), 1)
        # site/data/benchmark.json, the fallback data, has no by_kind either.
        _, fallback = build_site.load_bench(SITE / "data" / "benchmark.json")
        self.assertEqual(build_site.by_kind_fields(fallback), {"BENCH_BY_KIND": ""})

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
        candidates = [os.environ.get("YONK_BIN"), ROOT / "target" / "debug" / "yonk",
                      ROOT / "target" / "release" / "yonk", shutil.which("yonk")]
        binary = next((Path(c) for c in candidates if c and Path(c).is_file()), None)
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
