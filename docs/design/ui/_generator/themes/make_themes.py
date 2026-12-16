"""Writes harbor.css: the colour tokens of the Harbor theme of 05 Product.

Each value is a (light, dark) pair.
Edit a pair here and run this file, then _generator/build.py.
"""

from pathlib import Path

HERE = Path(__file__).resolve().parent

ORDER = [
    ("Surfaces and text", ["bg", "surface", "surface-2", "rail-bg", "text", "text-muted", "text-disabled",
                           "border", "border-strong", "control-border", "row-line", "row-hover", "row-cursor", "table-head-bg"]),
    ("Accent", ["accent", "accent-hover", "accent-soft", "on-accent", "link", "link-hover", "focus", "selection"]),
    ("Depth and chrome", ["toast-bg", "toast-text", "code-bg", "bar-track", "on-solid"]),
    ("States", ["ok-text", "ok-bg", "ok-line", "ok-solid", "warn-text", "warn-bg", "warn-line", "warn-solid",
                "bad-text", "bad-bg", "bad-line", "bad-solid", "bad-solid-hover", "on-bad",
                "info-text", "info-bg", "info-line", "info-solid"]),
    ("Policy layers", ["ly-builtin", "ly-cluster", "ly-service", "ly-op", "ly-group"]),
]

COMMON = """  --btn-bg: var(--surface); --btn-bg-hover: var(--surface-2); --input-bg: var(--surface);
  --code-text: var(--text); --scroll-thumb: var(--border-strong); --spark: var(--accent);
  --nav-alert-text: var(--bad-text); --nav-alert-bg: var(--bad-bg); --nav-alert-line: var(--bad-line);
"""

THEMES = {
    "harbor": {
        "title": "Harbor: cool slate neutrals, deep indigo accent; info is sky blue so it never reads as the accent.",
        "tint": "15 23 42", "glow": "61 79 208", "glow_dark": "0 0 0 / 0.5", "avatar": ("#4f60e6", "#2f3db0"),
        "bg": ("#f3f5f9", "#0a0f1c"), "surface": ("#ffffff", "#10172a"), "surface-2": ("#e9edf4", "#182136"), "rail-bg": ("#f8fafc", "#0c1222"),
        "text": ("#0f172a", "#e4e9f3"), "text-muted": ("#4b5669", "#9ba6ba"), "text-disabled": ("#6f7a8c", "#76829a"),
        "border": ("#dde3ec", "#222c43"), "border-strong": ("#c4cddb", "#334059"), "control-border": ("#7b889e", "#64728e"),
        "row-line": ("#edf0f5", "#1a2237"), "row-hover": ("#f7f9fc", "#141c30"), "row-cursor": ("#eef0fd", "#1b2146"), "table-head-bg": ("#fafbfd", "#121a2e"),
        "accent": ("#3d4fd0", "#8e9cff"), "accent-hover": ("#2f3fae", "#aab5ff"), "accent-soft": ("#eef0fe", "#1c2250"), "on-accent": ("#ffffff", "#0a0f33"),
        "link": ("#3546c4", "#9eabff"), "link-hover": ("#26339a", "#c0c8ff"), "focus": ("#3d4fd0", "#a3afff"), "selection": ("#d6dcfb", "#2c3778"),
        "toast-bg": ("#0f172a", "#e4e9f3"), "toast-text": ("#ffffff", "#0a0f1c"), "code-bg": ("#f8fafc", "#0c1222"), "bar-track": ("#e3e8ef", "#232c42"), "on-solid": ("#ffffff", "#0a0f1c"),
        "ok-text": ("#146c3a", "#5fd690"), "ok-bg": ("#eaf7ef", "#0f2619"), "ok-line": ("#bfe5cd", "#1d4a31"), "ok-solid": ("#177a45", "#3cc27c"),
        "warn-text": ("#8a4a00", "#f5b94e"), "warn-bg": ("#fff6e3", "#2a200d"), "warn-line": ("#f3d79b", "#5c4416"), "warn-solid": ("#a15c00", "#e8a438"),
        "bad-text": ("#b4182c", "#ff8a94"), "bad-bg": ("#fff0f1", "#2f1219"), "bad-line": ("#f7c5cb", "#66232e"), "bad-solid": ("#cf2338", "#f0566a"),
        "bad-solid-hover": ("#aa1a2d", "#ff7083"), "on-bad": ("#ffffff", "#22060b"),
        "info-text": ("#0b5f8a", "#5fd0e3"), "info-bg": ("#e8f5fc", "#0b252c"), "info-line": ("#bde0f2", "#1a4a55"), "info-solid": ("#0b6f9e", "#33bfd4"),
        "ly-builtin": ("#6b7486", "#9ba6ba"), "ly-cluster": ("#0e7490", "#4cc3e0"), "ly-service": ("#b45309", "#f0a24a"), "ly-op": ("#3d4fd0", "#8e9cff"), "ly-group": ("#be185d", "#f472b6"),
    },
}


def write(name, t):
    lines = [f"/* {t['title']} */"]
    for title, keys in ORDER:
        lines.append(f"  /* {title} */")
        for k in keys:
            light, dark = t[k]
            lines.append(f"  --{k}: light-dark({light}, {dark});")
    tint, glow = t["tint"], t["glow"]
    lines.append("  /* Depth: shadows tinted with the neutrals, the accent's glow */")
    lines.append(f"  --btn-shadow: 0 1px 2px light-dark(rgb({tint} / 0.06), rgb(0 0 0 / 0.4)), inset 0 -1px 0 light-dark(rgb({tint} / 0.04), transparent);")
    lines.append(f"  --shadow: 0 1px 2px light-dark(rgb({tint} / 0.05), rgb(0 0 0 / 0.35)), 0 4px 14px light-dark(rgb({tint} / 0.05), rgb(0 0 0 / 0.25));")
    lines.append(f"  --shadow-pop: 0 2px 6px light-dark(rgb({tint} / 0.07), rgb(0 0 0 / 0.4)), 0 24px 60px light-dark(rgb({tint} / 0.18), rgb(0 0 0 / 0.6));")
    lines.append(f"  --backdrop: light-dark(rgb({tint} / 0.3), rgb(0 0 0 / 0.62));")
    lines.append(f"  --accent-glow: rgb({glow} / 0.3); --brand-glow: light-dark(rgb({glow} / 0.3), rgb({t['glow_dark']}));")
    a, b = t["avatar"]
    lines.append(f"  --avatar-bg: linear-gradient(135deg, {a}, {b}); --avatar-text: #ffffff;")
    (HERE / f"{name}.css").write_text("\n".join(lines) + "\n" + COMMON, encoding="utf-8")


if __name__ == "__main__":
    for n, t in THEMES.items():
        write(n, t)
        print("wrote", n)
