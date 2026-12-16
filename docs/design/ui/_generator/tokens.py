"""Reads the design tokens of a generated styles.css and resolves a token to an sRGB colour for light or dark.

Understands hex, rgb(r g b / a), transparent, white, black, var(--x), light-dark(a, b),
color-mix(in oklab, A p%, B [q%]) and the stops of a linear-gradient.
"""

import re

NAMED = {"white": (1, 1, 1, 1), "black": (0, 0, 0, 1), "transparent": (0, 0, 0, 0)}


def parse(css):
    block = css[css.index(":root {"):]
    block = block[:block.index("\n}")]
    block = re.sub(r"/\*.*?\*/", "", block, flags=re.S)
    return {m.group(1): m.group(2).strip() for m in re.finditer(r"--([\w-]+):\s*([^;]+);", block)}


def split_args(s):
    out, depth, cur = [], 0, ""
    for ch in s:
        depth += ch == "("
        depth -= ch == ")"
        if ch == "," and depth == 0:
            out.append(cur.strip())
            cur = ""
        else:
            cur += ch
    out.append(cur.strip())
    return out


def call(v, name):
    m = re.fullmatch(name + r"\((.*)\)", v.strip(), flags=re.S)
    return split_args(m.group(1)) if m else None


def pick(tokens, v, mode, depth=0):
    """The value as it applies in a mode, with light-dark() and var() taken away, still as text."""
    v = v.strip()
    if depth > 20:
        raise ValueError("token cycle")
    args = call(v, "light-dark")
    if args:
        return pick(tokens, args[0] if mode == "light" else args[1], mode, depth + 1)
    m = re.fullmatch(r"var\(--([\w-]+)(?:,\s*(.*))?\)", v)
    if m:
        if m.group(1) in tokens:
            return pick(tokens, tokens[m.group(1)], mode, depth + 1)
        return pick(tokens, m.group(2), mode, depth + 1)
    return v


def colour(tokens, v, mode):
    """An (r, g, b, a) in 0..1, or None if the value is not a single colour."""
    v = pick(tokens, v, mode)
    if v in NAMED:
        return NAMED[v]
    m = re.fullmatch(r"#([0-9a-fA-F]{3}|[0-9a-fA-F]{6})", v)
    if m:
        h = m.group(1)
        h = "".join(c * 2 for c in h) if len(h) == 3 else h
        return tuple(int(h[i:i + 2], 16) / 255 for i in (0, 2, 4)) + (1,)
    m = re.fullmatch(r"rgb\(\s*([\d.]+)\s+([\d.]+)\s+([\d.]+)\s*(?:/\s*([\d.]+%?))?\s*\)", v)
    if m:
        a = m.group(4)
        a = 1 if a is None else (float(a[:-1]) / 100 if a.endswith("%") else float(a))
        return (float(m.group(1)) / 255, float(m.group(2)) / 255, float(m.group(3)) / 255, a)
    args = call(v, "color-mix")
    if args and args[0].replace(" ", "") == "inoklab":
        (c1, p1), (c2, p2) = [part(tokens, a, mode) for a in args[1:3]]
        if p1 is None and p2 is None:
            p1 = p2 = 0.5
        elif p1 is None:
            p1 = 1 - p2
        elif p2 is None:
            p2 = 1 - p1
        return mix(c1, c2, p1 / (p1 + p2))
    return None


def part(tokens, arg, mode):
    m = re.fullmatch(r"(.*?)\s+([\d.]+)%", arg.strip())
    if m:
        return colour(tokens, m.group(1), mode), float(m.group(2)) / 100
    return colour(tokens, arg, mode), None


def gradient_stops(tokens, v, mode):
    v = pick(tokens, v, mode)
    args = call(v, "linear-gradient")
    if not args:
        return []
    return [c for c in (colour(tokens, a.split()[0], mode) for a in args) if c]


def _lin(c):
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


def _gam(c):
    c = min(1, max(0, c))
    return 12.92 * c if c <= 0.0031308 else 1.055 * c ** (1 / 2.4) - 0.055


def oklab(rgb):
    r, g, b = (_lin(x) for x in rgb[:3])
    l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b) ** (1 / 3)
    m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b) ** (1 / 3)
    s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b) ** (1 / 3)
    return (0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
            1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
            0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s)


def from_oklab(lab):
    L, a, b = lab
    l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3
    m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3
    s = (L - 0.0894841775 * a - 1.2914855480 * b) ** 3
    r = 4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s
    g = -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s
    bb = -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s
    return tuple(_gam(x) for x in (r, g, bb))


def mix(c1, c2, w1):
    """color-mix in oklab with premultiplied alpha, w1 the weight of c1."""
    a = c1[3] * w1 + c2[3] * (1 - w1)
    if a == 0:
        return (0, 0, 0, 0)
    l1, l2 = oklab(c1), oklab(c2)
    lab = tuple((x * c1[3] * w1 + y * c2[3] * (1 - w1)) / a for x, y in zip(l1, l2))
    return from_oklab(lab) + (a,)


def over(fg, bg):
    """fg composited over an opaque bg."""
    a = fg[3]
    return tuple(f * a + b * (1 - a) for f, b in zip(fg[:3], bg[:3])) + (1,)


def luminance(c):
    r, g, b = (_lin(x) for x in c[:3])
    return 0.2126 * r + 0.7152 * g + 0.0722 * b


def contrast(a, b):
    la, lb = sorted([luminance(a), luminance(b)], reverse=True)
    return (la + 0.05) / (lb + 0.05)


def delta_e(a, b):
    return sum((x - y) ** 2 for x, y in zip(oklab(a), oklab(b))) ** 0.5


def hexstr(c):
    return "#" + "".join(f"{round(x * 255):02x}" for x in c[:3])
