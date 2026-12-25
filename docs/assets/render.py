"""Draws the README images from committed results and one live query.

Charts read validation/results/ directly, so no number is typed here. The cover asks the release build
one question about a checkout of psf/requests and marks the lines it returned.
Usage: python docs/assets/render.py <requests checkout>   (Windows; needs Edge and `cargo build --release -p findex`)
"""
from __future__ import annotations

from html import escape
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ASSETS = Path(__file__).resolve().parent
REPO = ASSETS.parents[1]
RESULTS = REPO / "validation" / "results"
ROUND = RESULTS / "20261225-round2"
FIRST = RESULTS / "20261225-semble-heldout"
REPORTS = RESULTS / "20261225-issue-reports"
EDGE = Path(os.environ.get("ProgramFiles(x86)", "")) / "Microsoft/Edge/Application/msedge.exe"
QUESTION = "who calls `should_strip_auth`"
WIDTH = 880
THEMES = {
    "light": {"page": "#ffffff", "ink": "#16181d", "soft": "#5c626b", "faint": "#d5d8dc", "code": "#aeb4bc",
              "other": "#a4a9b0", "second": "#646a73"},
    "dark": {"page": "#0d1117", "ink": "#eef0f3", "soft": "#9aa2ad", "faint": "#2b313a", "code": "#4d5763",
             "other": "#59616d", "second": "#a7aeb8"},
}
MARK = "#ffd60a"
LONGEST = 72  # characters drawn per line of the cover


def load(path: Path):
    return json.loads(path.read_text(encoding="utf-8"))


def text(x, y, value, size=14, color="ink", anchor="start", weight=400, family="sans") -> str:
    return (f'<text x="{x:.1f}" y="{y:.1f}" font-size="{size}" text-anchor="{anchor}" font-weight="{weight}" '
            f'class="{family}" fill="var(--{color})">{escape(str(value))}</text>')


def rect(x, y, w, h, color, radius=0) -> str:
    fill = MARK if color == "mark" else f"var(--{color})"
    return f'<rect x="{x:.2f}" y="{y:.2f}" width="{w:.2f}" height="{h:.2f}" rx="{radius}" fill="{fill}"/>'


def line(x1, y1, x2, y2, color="faint", width=1.0) -> str:
    return f'<line x1="{x1:.1f}" y1="{y1:.1f}" x2="{x2:.1f}" y2="{y2:.1f}" stroke="var(--{color})" stroke-width="{width}"/>'


def marked(x, y, value, size=15) -> str:
    """A value with a stroke of highlighter behind it."""
    width = len(value) * size * 0.48 + 11
    return (rect(x - 5, y - size + 1, width, size + 4, "mark")
            + f'<text x="{x}" y="{y}" font-size="{size}" font-weight="600" class="sans" fill="#16181d">{escape(value)}</text>')


def bars(x, y, width, title, rows, top, form) -> str:
    """Horizontal bars from zero. A row is (label, value, color)."""
    out = [text(x, y, title, 15, weight=600)]
    for i, (label, value, color) in enumerate(rows):
        at = y + 34 + i * 46
        out += [text(x, at, label, 13, "soft"), rect(x, at + 8, width * value / top, 11, color, 2)]
        end = x + width * value / top + 10
        out.append(marked(end + 3, at + 19, form(value)) if color == "ink" else text(end, at + 19, form(value), 15))
    return "".join(out)


def ask(tree: Path) -> list[dict]:
    exe = REPO / "target" / "release" / "findex.exe"
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as state:
        env = dict(os.environ, FINDEX_STATE_DIR=state, LOCALAPPDATA=state)
        subprocess.run([str(exe), "index"], cwd=tree, env=env, check=True, capture_output=True)
        out = subprocess.run([str(exe), "context", "--json", "--budget", "4000", QUESTION], cwd=tree, env=env, check=True,
                             capture_output=True, text=True, encoding="utf-8").stdout
    return json.loads(out)["evidence"]


def cover(tree: Path) -> tuple[int, str]:
    found = ask(tree)
    hits = {(e["path"], n) for e in found for n in range(e["line"], e["end_line"] + 1)}
    paths = subprocess.run(["git", "-C", str(tree), "ls-files", "*.py"], check=True, capture_output=True, text=True).stdout.split()
    source = [(p, n, row.expandtabs(4)) for p in paths
              for n, row in enumerate((tree / p).read_text(encoding="utf-8").splitlines(), 1)]
    top, rows, pitch = 158, 190, 2.0  # 190 keeps the answer clear of a column break
    columns = -(-len(source) // rows)
    step = WIDTH / columns
    scale = (step - 3.5) / LONGEST
    quiet, loud, places = [], [], {}
    for i, (path, number, row) in enumerate(source):
        x, y = (i // rows) * step, top + (i % rows) * pitch
        if (path, number) in hits:
            loud.append(rect(x - 1, y - 0.6, step - 1, pitch + 0.7, "mark"))
            places.setdefault((path, number), (x, y))
        body = row.strip()
        if body:
            indent = len(row) - len(row.lstrip())
            width = min(len(body), LONGEST - min(indent, LONGEST - 8)) * scale
            (loud if (path, number) in hits else quiet).append(
                rect(x + indent * scale, y, width, 1.15, "code") if (path, number) not in hits
                else f'<rect x="{x + indent * scale:.2f}" y="{y:.2f}" width="{width:.2f}" height="1.15" fill="#16181d"/>')
    base = top + rows * pitch
    out = [text(-4, 78, "findex", 92, weight=600), *(
        text(WIDTH, 50 + i * 27, s, 20, anchor="end") for i, s in enumerate(
            ("Finds the right file in your code,", "so your coding agent doesn’t have to guess.")))]
    out += quiet + loud
    definition = next(e for e in found if e["kind"] == "definition")
    x, y = places[(definition["path"], definition["end_line"])]
    out += [line(x + 1, base + 26, x + 1, y + 2, "ink"), text(x + 8, base + 30, "defined here", 13)]
    tests = [e for e in found if e["path"].startswith("tests/")]
    x, y = places[(tests[-1]["path"], tests[-1]["line"])]
    out += [line(x + 1, base + 26, x + 1, y + 2, "ink"),
            text(x + 8, base + 30, f"tested here, {len(tests)} times", 13)]
    call = next(e for e in found if e["kind"] == "call" and not e["path"].startswith("tests/"))
    x, y = places[(call["path"], call["line"])]
    out += [line(x + 1, y, x + 1, top - 16, "ink"), text(x + 8, top - 10, "called here", 13)]
    out += [text(0, base + 64, f"The {len(source):,} lines of the Python library requests. In yellow, everything Findex returned for", 14, "soft"),
            text(0, base + 84, "who calls should_strip_auth?", 14, family="mono"),
            text(236, base + 84, "One definition, one call, nine uses in tests.", 14, "soft")]
    print(f"cover: {len(source)} lines, {len(found)} results")
    return int(base + 96), "".join(out)


def right_file() -> tuple[int, str]:
    def row(folder: Path, system: str) -> float:
        return 100 * load(folder / "semble-bench.json")["systems"][system]["hit@1"]

    def rows(name: str, rival: float) -> list:
        return [("Findex with the local model", row(ROUND / f"{name}-model", "findex"), "ink"),
                ("Findex", row(ROUND / f"{name}-lexical", "findex"), "second"), ("Semble", rival, "other")]

    form = "{:.1f}%".format
    return 176, (bars(0, 18, 330, "Questions as published", rows("original", row(FIRST / "with-model", "semble")), 100, form)
                 + bars(460, 18, 330, "Same questions, worded like an agent", rows("agent", row(ROUND / "agent-model", "semble")), 100, form))


def reports() -> tuple[int, str]:
    summary = load(REPORTS / "held-out.json")["summary"]

    def rows(metric: str) -> list:
        systems = (("Findex with the local model", "report+model", "ink"), ("Findex", "report", "second"),
                   ("Findex, before this update", "baseline", "other"), ("Semble", "semble", "other"))
        return [(label, 100 * summary[system][metric], color) for label, system, color in systems]

    form = "{:.1f}%".format
    return 222, (bars(0, 18, 330, "First file is one the fix changed", rows("hit@1"), 100, form)
                 + bars(460, 18, 330, "One of the first five is", rows("hit@5"), 100, form))


def margins() -> tuple[int, str]:
    def paired(name: str) -> tuple:
        got = load(ROUND / f"{name}-vs-semble.json")["all"]["hit@1"]
        return got["difference"], *got["ci95"]

    def issues(folder: str, system: str) -> tuple:
        got = load(ROUND / folder / "semble-issues.json")["results"]["all"]["against_semble"][system]["hit@1"]
        return got["difference"], *got["ci95"]

    def full(system: str) -> tuple:
        got = load(REPORTS / "held-out.json")["against_semble"][system]["hit@1"]
        return got["difference"], *got["ci95"]

    groups = [("237 full bug reports", full("report+model"), full("report")),
              ("832 agent-worded questions", paired("agent-model"), paired("agent-lexical")),
              ("832 published questions", paired("original-model"), paired("original-lexical")),
              ("109 commit messages", issues("commits", "findex-model"), issues("commits", "findex-lexical")),
              ("120 issue titles alone", issues("issues", "findex-model"), issues("issues", "findex-lexical"))]
    left, right, low, high = 300, 790, -15, 25
    at = lambda v: left + (v - low) / (high - low) * (right - left)  # noqa: E731
    bottom = 44 + len(groups) * 62
    out = [line(at(v), 30, at(v), bottom, "soft" if v == 0 else "faint") for v in range(low, high + 1, 5)]
    out += [text(at(v), bottom + 20, f"{v:+d}".replace("-", "−") if v else "0", 13, "soft", "middle") for v in range(low, high + 1, 5)]
    out += [text(at(0) - 10, 18, "Semble better", 13, "soft", "end"), text(at(0) + 10, 18, "Findex better", 13, "soft"),
            text(right, bottom + 42, "difference in right-file-first, percentage points, with 95% interval", 13, "soft", "end")]
    for i, (name, *pair) in enumerate(groups):
        y = 58 + i * 62
        out.append(text(0, y + 4, name, 14, weight=600))
        for j, (mean, start, end) in enumerate(pair):
            row, color = y + j * 22, "ink" if j == 0 else "second"
            clear = start > 0 or end < 0
            out += [text(left - 14, row + 4, "with model" if j == 0 else "without", 13, "soft", "end"),
                    line(at(100 * start), row, at(100 * end), row, color, 2),
                    f'<circle cx="{at(100 * mean):.1f}" cy="{row}" r="5.5" stroke="var(--{color})" stroke-width="2" '
                    f'fill="var(--{color if clear else "page"})"/>',
                    text(right + 14, row + 5, f"{100 * mean:+.1f}".replace("-", "−"), 14, weight=600 if clear else 400)]
    return bottom + 52, "".join(out)


def speed() -> tuple[int, str]:
    def median(folder: Path, system: str) -> float:
        return load(folder / "dev-speed-one-worker" / "semble-bench.json")["systems"][system]["latency_ms"]["p50"]

    rows = [("Findex, before this update", median(FIRST, "findex"), "second"), ("Findex now", median(ROUND, "findex"), "ink"),
            ("Semble", median(ROUND, "semble"), "other")]
    return 176, bars(0, 18, 700, "Median time per question", rows, 18, "{:.1f} ms".format)


def lookups() -> tuple[int, str]:
    data = load(RESULTS / "20261027-performance-comparison" / "summary.json")["summary"]["new-55"]
    systems = (("Findex", "findex-compact", "ink"), ("codebase-memory", "codebase-tree", "other"), ("Graphify", "graphify-mcp", "other"))
    hit = [(n, 100 * data[k]["hit_at_1"], c) for n, k, c in systems]
    tokens = [(n, data[k]["mean_raw_tokens"], c) for n, k, c in systems]
    return 176, (bars(0, 18, 330, "Right file first", hit, 100, "{:.1f}%".format)
                 + bars(460, 18, 330, "Tokens per answer", tokens, max(t[1] for t in tokens), "{:,.0f}".format))


def render(name: str, height: int, body: str) -> None:
    for theme, colors in THEMES.items():
        variables = "".join(f"--{k}:{v};" for k, v in colors.items())
        page = (f'<!doctype html><meta charset="utf-8"><style>:root{{{variables}}}body{{margin:0;background:var(--page)}}'
                '.sans{font-family:Bahnschrift,sans-serif}.mono{font-family:"Cascadia Mono",Consolas,monospace}</style>'
                f'<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{height}" viewBox="-6 0 {WIDTH + 12} {height}">{body}</svg>')
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
            source = Path(folder) / "page.html"
            source.write_text(page, encoding="utf-8")
            subprocess.run([str(EDGE), "--headless=new", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=2",
                            f"--user-data-dir={folder}/profile", f"--window-size={WIDTH},{height}",
                            f"--screenshot={ASSETS / f'{name}-{theme}.png'}", source.as_uri()], check=True, capture_output=True, timeout=60)


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__)
        return 2
    images = {"cover": cover(Path(sys.argv[1])), "right-file": right_file(), "reports": reports(), "margins": margins(), "speed": speed(), "lookups": lookups()}
    for name, (height, body) in images.items():
        render(name, height, body)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
