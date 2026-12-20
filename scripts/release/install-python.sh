#!/usr/bin/env sh
# Installs the wheel of a release, with its test kit extra, and the sdist, each into a virtual environment of its
# own, and checks that the installed version is the release's and that the package and its test kit import.
# Reads PyPI for the dependencies of the extra only; the package itself comes from the files. Sends nothing anywhere.
# Usage: scripts/release/install-python.sh <directory of the wheel and the sdist>
set -eu

version=$(sh "$(dirname "$0")/../workspace-version.sh")
case ${1:?usage: install-python.sh <directory of the wheel and the sdist>} in
    /*) dist=$1 ;;
    *) dist=$PWD/$1 ;;
esac
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

for kind in wheel sdist; do
    python3 -m venv "$work/$kind"
    "$work/$kind/bin/python" -m pip install --quiet --disable-pip-version-check --upgrade pip
    if [ "$kind" = wheel ]; then
        "$work/$kind/bin/python" -m pip install --quiet --disable-pip-version-check "$dist/ostrel-$version-py3-none-any.whl[testkit]"
    else
        "$work/$kind/bin/python" -m pip install --quiet --disable-pip-version-check "$dist/ostrel-$version.tar.gz[testkit]"
    fi
    (cd "$work" && "$work/$kind/bin/python" -I -c "
import importlib.metadata, sys
import ostrel, ostrel.testkit
installed = importlib.metadata.version('ostrel')
if installed != sys.argv[1]:
    raise SystemExit(f'ostrel installed at {installed}, not {sys.argv[1]}')
print(f'install-python: ostrel {installed} installed from the {sys.argv[2]} imports with its test kit')
" "$version" "$kind")
done
