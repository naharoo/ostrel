#!/usr/bin/env sh
# Fails when a dependency that ships has a licence outside the permissive list of the repository's policy.
# What ships is the package installed without its extras into a clean environment; build and test tooling is not
# shipped and is not checked here. Usage: scripts/check-licenses.sh (from sdks/python)
set -eu

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

python3 -m venv "$work/shipped"
"$work/shipped/bin/python" -m pip install --quiet --disable-pip-version-check .
python3 -m venv "$work/tool"
"$work/tool/bin/python" -m pip install --quiet --disable-pip-version-check pip-licenses==5.5.5

allowed="MIT;MIT License;Apache-2.0;Apache Software License;BSD-2-Clause;BSD-3-Clause;BSD License;ISC;ISC License (ISCL);Zlib;MIT-0;Apache-2.0 OR BSD-3-Clause;CC0-1.0;Unicode-3.0;Unicode-DFS-2016;PSF-2.0"
"$work/tool/bin/pip-licenses" --python "$work/shipped/bin/python" --ignore-packages ostrel pip --allow-only="$allowed" --format=plain
echo "licences: every shipped package has a permitted licence"
