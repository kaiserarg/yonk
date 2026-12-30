"""Markdown to HTML for the docs pages: the part of GitHub's Markdown that
yonk/docs uses, with the standard library only. test_site.py validates what it
writes, so a construct it does not know shows up as a failing test.
"""

from __future__ import annotations

import html
import re
from typing import Callable

ITEM = re.compile(r"^( *)([-*]|\d+\.) +(.*)$")
FENCE = re.compile(r"^( *)(`{3,}|~{3,})\s*(\S*)")


def slug(text: str) -> str:
    """The id GitHub gives a heading."""
    text = re.sub(r"[`*]|<[^>]+>", "", re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", text)).strip().lower()
    return re.sub(r"[^\w\- ]", "", text).replace(" ", "-")


def cells(row: str) -> list[str]:
    row = row.strip().removeprefix("|")
    if row.endswith("|") and not row.endswith("\\|"):
        row = row[:-1]
    return [c.strip().replace("\\|", "|") for c in re.split(r"(?<!\\)\|", row)]


class Page:
    """One rendered file: `html`, `title` (its h1) and `toc` [(level, id, text)]."""

    def __init__(self, text: str, link: Callable[[str], str], source: str = ""):
        self.source = source
        self.link, self.title, self.toc, self.seen = link, "", [], {}
        self.tables = 0
        text = re.sub(r"<!--.*?-->\n?", "", text, flags=re.S)
        # Issue ids mean nothing to a reader of the site.
        text = re.sub(r",? ?\(?\bbeads? yonk-[\w.]+(?:(?:,| and|, and) yonk-[\w.]+)*\)?", "", text)
        self.html = self.blocks(text.split("\n"))

    # Inline ------------------------------------------------------------

    def inline(self, text: str) -> str:
        """Code spans are set aside first: nothing inside them is markup."""
        kept: list[str] = []

        def keep(fragment: str) -> str:
            kept.append(fragment)
            return f"\x00{len(kept) - 1}\x00"

        text = re.sub(r"(`+)(.+?)(?<!`)\1(?!`)",
                      lambda m: keep(f"<code>{html.escape(re.sub(chr(10), ' ', m[2]).strip())}</code>"), text, flags=re.S)
        text = re.sub(r"\\([\\`*_{}\[\]()#+\-.!|<>~])", lambda m: keep(html.escape(m[1])), text)
        text = re.sub(r"<br ?/?>", lambda m: keep("<br>"), text)
        text = re.sub(r"<(https?://[^>\s]+)>",
                      lambda m: keep(f'<a href="{html.escape(m[1])}">{html.escape(m[1])}</a>'), text)
        text = html.escape(text, quote=False)
        text = re.sub(r"\[((?:[^\[\]]|\[[^\]]*\])+)\]\(([^()\s]+(?:\([^)]*\))?)\)",
                      lambda m: f'<a href="{keep(html.escape(self.link(html.unescape(m[2]))))}">{m[1]}</a>', text)
        text = re.sub(r"\*\*(.+?)\*\*", r"<strong>\1</strong>", text, flags=re.S)
        text = re.sub(r"(?<![\w*])\*([^*\s](?:[^*]*[^*\s])?)\*(?![\w*])", r"<em>\1</em>", text)
        while "\x00" in text:
            text = re.sub("\x00(\\d+)\x00", lambda m: kept[int(m[1])], text)
        return text

    # Blocks ------------------------------------------------------------

    def heading(self, level: int, text: str) -> str:
        base = slug(text)
        n = self.seen.get(base, 0)
        self.seen[base] = n + 1
        ident = f"{base}-{n}" if n else base
        body = self.inline(text)
        if level == 1 and not self.title:
            self.title = html.unescape(re.sub(r"<[^>]+>", "", body))
        self.toc.append((level, ident, body))
        return f'<h{level} id="{ident}">{body}</h{level}>'

    def code(self, lang: str, lines: list[str]) -> str:
        if lang == "mermaid":
            return f'<p class="small"><a href="{html.escape(self.source)}">See this step as a diagram on GitHub</a></p>' if self.source else ""
        if lang == "text" and lines[0].startswith("Usage: "):
            return self.usage(lines)
        out = []
        for line in lines:
            text = html.escape(line, quote=False)
            if lang in ("bash", "sh", "toml", "yaml", "yml", "console", "gitattributes"):
                if re.match(r"\s*#", line):
                    text = f'<span class="note">{text}</span>'
                else:
                    text = re.sub(r"(\s{2,}# .*)$", r'<span class="note">\1</span>', text)
            if lang == "console":
                text = re.sub(r"^(\$|&gt;)( |$)", r'<span class="note">\1</span>\2', text)
            elif lang == "diff" and line[:1] in "+-" and line:
                text = f'<span class="{"plus" if line[0] == "+" else "minus"}">{text}</span>'
            out.append(text)
        body = "\n".join(out)
        return f'<pre tabindex="0" role="region" aria-label="Code"><code>{body}</code></pre>'

    # Options every command takes; docs/cli/ explains them once.
    COMMON = ("--output-mode", "--budget", "--cursor", "--dry-run", "-h, --help", "-V, --version")

    def usage(self, lines: list[str]) -> str:
        """`--help` output as a list of names and what they do."""
        out = [f'<pre tabindex="0" role="region" aria-label="Usage"><code>{html.escape(lines[0][7:], quote=False)}</code></pre>']
        entries: list[tuple[str, list[str]]] = []

        def flush() -> None:
            rows = "".join(f"<div><dt><code>{html.escape(name, quote=False)}</code></dt>"
                           f"<dd>{'<br>'.join(self.inline(html_line) for html_line in text)}</dd></div>"
                           for name, text in entries if not name.startswith(self.COMMON) and name != "help")
            if rows:
                out.append(f'<p class="opts-title">{title}</p><dl class="opts">{rows}</dl>')
            entries.clear()

        title = ""
        for line in lines[1:]:
            if re.match(r"\S.*:$", line):
                flush()
                title = line[:-1]
                continue
            pad = len(line) - len(line.lstrip())
            text = line.strip()
            if not text:
                continue
            if pad < 8 and title:
                name, _, rest = re.sub(r"\s{2,}", "\x00", text, count=1).partition("\x00")
                entries.append((name, [rest] if rest else []))
            elif entries:
                entries[-1][1].append(text)
        flush()
        return "\n".join(out)

    def table(self, rows: list[str]) -> str:
        head = cells(rows[0])
        align = ["num" if c.endswith(":") and not c.startswith(":") else "" for c in cells(rows[1])]
        align += [""] * (len(head) - len(align))

        def attr(i: int) -> str:
            return f' class="{align[i]}"' if align[i] else ""

        self.tables += 1
        # An empty corner is no header.
        out = "".join(f'<th scope="col"{attr(i)}>{self.inline(c)}</th>' if c else "<td></td>" for i, c in enumerate(head))
        body = []
        for row in rows[2:]:
            row_cells = (cells(row) + [""] * len(head))[: len(head)]
            body.append("<tr>" + "".join(f"<td{attr(i)}>{self.inline(c)}</td>" for i, c in enumerate(row_cells)) + "</tr>")
        wide = " wider" if len(head) > 6 else " wide" if len(head) > 3 else ""
        return (f'<div class="table-scroll{wide}" role="region" aria-label="Table {self.tables}" tabindex="0"><table>'
                f"<thead><tr>{out}</tr></thead><tbody>{''.join(body)}</tbody></table></div>")

    def list(self, lines: list[str], i: int) -> tuple[str, int]:
        first = ITEM.match(lines[i])
        assert first
        indent, ordered = len(first[1]), first[2][0].isdigit()
        items: list[list[str]] = []
        loose = False
        while i < len(lines):
            m = ITEM.match(lines[i])
            if m and len(m[1]) == indent and m[2][0].isdigit() == ordered:
                width = len(lines[i]) - len(m[3])
                items.append([m[3]])
                i += 1
                continue
            if not lines[i].strip():
                nxt = next((k for k in range(i, len(lines)) if lines[k].strip()), len(lines))
                if nxt == len(lines):
                    break
                m = ITEM.match(lines[nxt])
                if m and len(m[1]) == indent and m[2][0].isdigit() == ordered:
                    loose, i = True, nxt
                    continue
                if len(lines[nxt]) - len(lines[nxt].lstrip()) < indent + 2:
                    break
                items[-1].append("")
                loose, i = True, i + 1
                continue
            pad = len(lines[i]) - len(lines[i].lstrip())
            if pad <= indent and (m or FENCE.match(lines[i]) or lines[i].startswith(("#", "|"))):
                break
            items[-1].append(lines[i][min(pad, width):])
            i += 1
        out = []
        for item in items:
            body = self.blocks(item)
            if not loose:
                body = re.sub(r"^<p>(.*?)</p>", r"\1", body, count=1, flags=re.S)
            out.append(f"<li>{body}</li>")
        tag, start = ("ol", int(first[2][:-1])) if ordered else ("ul", 1)
        begin = f' start="{start}"' if start != 1 else ""
        return f"<{tag}{begin}>{''.join(out)}</{tag}>", i

    def blocks(self, lines: list[str]) -> str:
        out: list[str] = []
        i = 0
        while i < len(lines):
            line = lines[i]
            if not line.strip():
                i += 1
                continue
            if m := FENCE.match(line):
                pad, mark, lang, body = len(m[1]), m[2], m[3], []
                i += 1
                while i < len(lines) and not lines[i].strip().startswith(mark):
                    body.append(lines[i][min(pad, len(lines[i]) - len(lines[i].lstrip())):])
                    i += 1
                i += 1
                out.append(self.code(lang, body))
            elif m := re.match(r"(#{1,6}) +(.*?)\s*#*$", line):
                out.append(self.heading(len(m[1]), m[2]))
                i += 1
            elif line.lstrip().startswith("|") and i + 1 < len(lines) and re.match(r"^\s*\|[\s:|-]+$", lines[i + 1]):
                end = i
                while end < len(lines) and lines[end].lstrip().startswith("|"):
                    end += 1
                out.append(self.table(lines[i:end]))
                i = end
            elif ITEM.match(line):
                text, i = self.list(lines, i)
                out.append(text)
            elif line.startswith(">"):
                body = []
                while i < len(lines) and lines[i].startswith(">"):
                    body.append(re.sub(r"^> ?", "", lines[i]))
                    i += 1
                out.append(f"<blockquote>{self.blocks(body)}</blockquote>")
            else:
                body = [line.strip()]
                i += 1
                while i < len(lines) and lines[i].strip() and not (
                        FENCE.match(lines[i]) or ITEM.match(lines[i]) or re.match(r"#{1,6} |>|\s*\|", lines[i])):
                    body.append(lines[i].strip())
                    i += 1
                out.append(f"<p>{self.inline(chr(10).join(body))}</p>")
        return "\n".join(b for b in out if b)
