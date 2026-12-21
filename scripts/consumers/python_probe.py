"""Run by the interpreter of a consumer's environment, with `-I`: runs the consumer's `describe`, which imports what
the consumer imports, and writes what that interpreter holds afterwards as JSON: where the distribution of ostrel was
installed from, what lies in site-packages and its `.pth` files, `sys.path`, and the file every imported module
resolves to. What the installer planned is not what the interpreter imported, so the check reads this.

python_probe.py <consumer's app.py> <report file> <scratch file for describe>
"""

import importlib.metadata
import json
import os
import runpy
import sys
import sysconfig


def main(app, report, scratch):
    sys.argv = [app, "describe", scratch]
    runpy.run_path(app, run_name="__main__")
    purelib = sysconfig.get_paths()["purelib"]
    entries = sorted(os.listdir(purelib))
    distribution = importlib.metadata.distribution("ostrel")
    direct_url = distribution.read_text("direct_url.json")
    pth = {}
    for entry in entries:
        if entry.endswith(".pth"):
            with open(os.path.join(purelib, entry), encoding="utf-8") as lines:
                pth[entry] = lines.read().splitlines()
    modules = {
        name: module.__file__
        for name, module in sorted(sys.modules.items())
        if name != "__main__" and getattr(module, "__file__", None)
    }
    with open(report, "w", encoding="utf-8") as written:
        json.dump(
            {
                "prefix": sys.prefix,
                "base_prefix": sys.base_prefix,
                "sys_path": sys.path,
                "modules": modules,
                "dist": {
                    "version": distribution.version,
                    "direct_url": json.loads(direct_url) if direct_url else None,
                },
                "site_packages": entries,
                "pth": pth,
            },
            written,
        )


if __name__ == "__main__":
    main(*sys.argv[1:4])
