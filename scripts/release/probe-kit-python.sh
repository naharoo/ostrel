#!/usr/bin/env sh
# Installs the Python test kit of a version from PyPI into a virtual environment of its own, starts a node through it
# from the image OSTREL_IMAGE names, and connects a client to it. The wheel is what PyPI serves, so a file the wheel
# lacks that only a started node needs is seen here and nowhere before a user.
# Usage: OSTREL_IMAGE=<image> scripts/release/probe-kit-python.sh <version>
set -eu

version=${1:?usage: probe-kit-python.sh <version>}
: "${OSTREL_IMAGE:?OSTREL_IMAGE names the image the node is started from}"
unset OSTREL_BIN
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

python3 -m venv "$work/venv"
"$work/venv/bin/python" -m pip install --quiet --disable-pip-version-check "ostrel[testkit]==$version"
cat > "$work/probe.py" <<'PROBE'
import asyncio
import importlib.metadata
import os
import sys

import ostrel
from ostrel.testkit import SourceKind, start_node

version, image = sys.argv[1], os.environ["OSTREL_IMAGE"]
installed = importlib.metadata.version("ostrel")
if installed != version:
    raise SystemExit(f"probe-kit-python: ostrel {installed} is installed, not {version}")
if "site-packages" not in ostrel.__file__:
    raise SystemExit(f"probe-kit-python: ostrel was loaded from {ostrel.__file__}, not from the installed wheel")


async def connect(node):
    client = await node.connect()
    await client.aclose()


with start_node() as node:
    if node.source.kind is not SourceKind.IMAGE or node.source.reference != image:
        raise SystemExit(f"probe-kit-python: the node came from {node.source}, not from the image {image}")
    asyncio.run(connect(node))
print(f"probe-kit-python: ostrel[testkit] {version} from PyPI started a node from {image} and connected")
PROBE
cd "$work"
"$work/venv/bin/python" -I "$work/probe.py" "$version"
