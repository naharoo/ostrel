"""Runs the consumer's `app.py` under the interpreter of its environment, with `-I`, in every command the consumer is
run with, and when that process ends writes down what the interpreter holds as JSON: where the distribution of ostrel
was installed from, what lies in site-packages and its `.pth` files, `sys.path`, the file every imported module
resolves to, and the prefix and standard library the interpreter had before the consumer ran. What the installer
planned is not what the interpreter imported, so the check reads this, for each command.

python_probe.py <consumer's app.py> <command> [<argument>...]

OSTREL_PROBE_DIR names the directory of the reports: one `<pid>.json` for each process. The report is written when the
interpreter ends, whichever way the program ends it; a process that is killed leaves none.
"""

import atexit
import importlib.metadata
import json
import os
import runpy
import sys
import sysconfig


def standard_library():
    paths = sysconfig.get_paths()
    library = [paths["stdlib"], paths["platstdlib"], os.path.join(paths["platstdlib"], "lib-dynload")]
    archive = f"python{sys.version_info.major}{sys.version_info.minor}.zip"
    library.append(os.path.join(os.path.dirname(paths["stdlib"]), archive))
    return sorted(set(library))


def report_of(command, prefix, base_prefix, library):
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
    return {
        "command": command,
        "prefix": prefix,
        "base_prefix": base_prefix,
        "standard_library": library,
        "sys_path": sys.path,
        "modules": modules,
        "dist": {
            "version": distribution.version,
            "direct_url": json.loads(direct_url) if direct_url else None,
        },
        "site_packages": entries,
        "pth": pth,
    }


def main(app, *arguments):
    directory = os.environ["OSTREL_PROBE_DIR"]
    prefix, base_prefix, library = sys.prefix, sys.base_prefix, standard_library()
    command = arguments[0] if arguments else ""

    def write():
        path = os.path.join(directory, f"{os.getpid()}.json")
        with open(path, "w", encoding="utf-8") as written:
            json.dump(report_of(command, prefix, base_prefix, library), written)

    atexit.register(write)
    sys.argv = [app, *arguments]
    runpy.run_path(app, run_name="__main__")


if __name__ == "__main__":
    main(*sys.argv[1:])
