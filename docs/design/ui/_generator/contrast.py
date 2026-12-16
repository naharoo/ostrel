"""WCAG contrast of every text and UI colour pair of the reference's styles.css, light and dark, and how far the state colours sit from the accent.

Run: python3 _generator/contrast.py
Exits 1 when a pair is below its target.
"""

import sys
from pathlib import Path

import tokens as T

ROOT = Path(__file__).resolve().parent.parent
TEXT, UI = 4.5, 3.0

# (foreground, background, target). A background written "mix:<token>:<pct>" is color-mix(in oklab, token pct%, surface), as the layer badges are.
PAIRS = [(fg, bg, TEXT) for fg in ("text", "text-muted") for bg in ("bg", "surface", "surface-2", "rail-bg", "table-head-bg", "row-hover")]
PAIRS += [("text", bg, TEXT) for bg in ("row-cursor", "accent-soft", "selection", "code-bg")]
PAIRS += [("link", bg, TEXT) for bg in ("bg", "surface", "surface-2", "row-hover", "table-head-bg")]
PAIRS += [("accent", "surface", TEXT), ("accent", "accent-soft", TEXT), ("accent", "bg", TEXT), ("accent", "rail-bg", TEXT),
          ("on-accent", "accent", TEXT), ("on-accent", "accent-hover", TEXT),
          ("on-bad", "bad-solid", TEXT), ("on-bad", "bad-solid-hover", TEXT),
          ("toast-text", "toast-bg", TEXT), ("nav-alert-text", "nav-alert-bg", TEXT), ("nav-alert-text", "rail-bg", TEXT)]
for s in ("ok", "warn", "bad", "info"):
    PAIRS += [(f"{s}-text", f"{s}-bg", TEXT), (f"{s}-text", "surface", TEXT), (f"{s}-text", "bg", TEXT),
              ("on-solid", f"{s}-solid", TEXT), (f"{s}-solid", "surface", UI), (f"{s}-solid", "bar-track", UI)]
PAIRS += [("text", f"mix:{ly}:14", TEXT) for ly in ("ly-builtin", "ly-cluster", "ly-service", "ly-op", "ly-group")]
PAIRS += [("focus", bg, UI) for bg in ("bg", "surface", "surface-2", "rail-bg", "accent-soft")]
PAIRS += [("control-border", "surface", UI), ("control-border", "bg", UI), ("spark", "surface", UI), ("accent", "bar-track", UI),
          ("text-disabled", "surface-2", UI)]


def resolve(t, name, mode):
    if name.startswith("mix:"):
        _, tok, pct = name.split(":")
        surface = T.colour(t, "var(--surface)", mode)
        return T.mix(T.colour(t, f"var(--{tok})", mode), surface, int(pct) / 100)
    if name not in t and not (name == "control-border"):
        return None
    c = T.colour(t, f"var(--{name})", mode)
    if c and c[3] < 1:
        c = T.over(c, T.colour(t, "var(--surface)", mode))
    return c


def check(folder):
    t = T.parse((ROOT / folder / "styles.css").read_text(encoding="utf-8"))
    if "control-border" not in t:
        t["control-border"] = "var(--border-strong)"
    if "nav-alert-text" not in t:
        t.update({"nav-alert-text": "var(--accent)", "nav-alert-bg": "var(--surface-2)"})
    failures, checked = [], 0
    for mode in ("light", "dark"):
        for fg, bg, need in PAIRS:
            a, b = resolve(t, fg, mode), resolve(t, bg, mode)
            if not a or not b:
                continue
            checked += 1
            r = T.contrast(a, b)
            if r < need:
                failures.append(f"  {mode:5} {fg:>15} on {bg:<18} {T.hexstr(a)} / {T.hexstr(b)}  {r:.2f} < {need}")
        if "avatar-bg" in t:
            ink = T.colour(t, "var(--avatar-text)", mode)
            for stop in T.gradient_stops(t, t["avatar-bg"], mode):
                checked += 1
                if T.contrast(ink, stop) < TEXT:
                    failures.append(f"  {mode:5} avatar-text on gradient stop {T.hexstr(stop)}  {T.contrast(ink, stop):.2f} < {TEXT}")
    distinct = []
    for mode in ("light", "dark"):
        cols = {n: T.colour(t, f"var(--{n})", mode) for n in ("accent", "ok-solid", "warn-solid", "bad-solid", "info-solid")}
        names = list(cols)
        d = min(((T.delta_e(cols[x], cols[y]), x, y) for i, x in enumerate(names) for y in names[i + 1:]))
        distinct.append(f"{mode}: closest pair {d[1]}/{d[2]} ΔEok {d[0]:.3f}")
        if d[0] < 0.12:
            failures.append(f"  {mode:5} {d[1]} and {d[2]} too alike (ΔEok {d[0]:.3f} < 0.12)")
    print(f"{folder}: {checked} pairs; {'; '.join(distinct)}")
    for f in failures:
        print(f)
    return not failures


if __name__ == "__main__":
    ok = check(".")
    print("all pairs pass" if ok else "some pairs fail")
    sys.exit(0 if ok else 1)
