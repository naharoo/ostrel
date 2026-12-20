#!/usr/bin/env sh
# Builds the sdist and the wheel of the Python package of a release (`python -m build`, the wheel from the sdist),
# runs `twine check --strict` on them, and checks what is in them. Sends nothing anywhere: twine only reads.
# The licence is copied beside pyproject.toml for the build and removed after. Needs Python 3.11 or later; the tools are installed in a virtual environment of their own.
# Usage: scripts/release/build-python.sh <output directory>
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
case ${1:?usage: build-python.sh <output directory>} in
    /*) out=$1 ;;
    *) out=$PWD/$1 ;;
esac
version=$(cd "$root" && sh scripts/workspace-version.sh)

tools=$(mktemp -d)
trap 'rm -rf "$tools"; rm -f "$root/sdks/python/LICENSE"' EXIT INT TERM
cp "$root/LICENSE" "$root/sdks/python/LICENSE"
python3 -m venv "$tools"
"$tools/bin/python" -m pip install --quiet --disable-pip-version-check --require-hashes --only-binary :all: \
    --requirement "$(dirname "$0")/python-tools.lock"
rm -rf "$out"
mkdir -p "$out"
"$tools/bin/python" -m build --no-isolation --outdir "$out" "$root/sdks/python"
"$tools/bin/twine" check --strict "$out"/*
python3 -I "$here/artefacts.py" python "$out" --version "$version" --names ostrel
