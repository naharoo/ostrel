"""Writes the pages of the UI reference: 05 Product in the Harbor theme. Run: python3 _generator/build.py

The pages, styles.css and app.js are written to the folder above this one. styles.css is css/05-product.css with the
Harbor tokens (themes/harbor.css) at its `/* @theme */` marker and base.css inserted at its `/* @base */` marker:
the design tokens stay at the top of the file, the character rules at the bottom.
"""

import shutil
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import components as C  # noqa: E402
from protos import HARBOR  # noqa: E402
from shared import doc  # noqa: E402

ROOT = HERE.parent


def stylesheet(p):
    tokens, character = (HERE / "css" / f"{p.css}.css").read_text(encoding="utf-8").split("/* @base */")
    if "/* @theme */" in tokens:
        theme = (HERE / "themes" / f"{p.theme}.css").read_text(encoding="utf-8").rstrip()
        tokens = tokens.replace("  /* @theme */", "  /* Theme: " + p.theme + " (from _generator/themes/" + p.theme + ".css) */\n" + theme)
    return tokens.rstrip() + "\n\n" + (HERE / "base.css").read_text(encoding="utf-8") + character.lstrip()


def main():
    p, out = HARBOR, ROOT
    shutil.copyfile(HERE / "app.js", out / "app.js")
    (out / "styles.css").write_text(stylesheet(p), encoding="utf-8")
    for file, nav, title, builder in C.PAGES:
        body = p.overview() if builder is None else builder(p)
        (out / file).write_text(p.page(file, nav, title, body), encoding="utf-8")
    (out / "signin.html").write_text(doc("Sign in", C.page_signin(p), p.body_cls + " page-signin"), encoding="utf-8")
    print(f"harbor: {len(C.PAGES) + 1} pages")


if __name__ == "__main__":
    main()
