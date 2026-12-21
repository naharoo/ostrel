#!/usr/bin/env sh
# Fails when a dependency has a licence outside what the repository's policy permits for it.
# What ships is the package installed without its extras into a clean environment, and it is held to the
# permissive list. The testkit extra is installed into an environment of its own and is held to the permissive
# list plus the licences the policy permits for test-only dependencies that are never modified and never linked
# into the product. Build and test tooling that is not an extra is not shipped and is not checked here.
# Usage: scripts/check-licenses.sh [project directory] (from sdks/python)
set -eu

project=${1:-.}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

permissive="MIT;MIT License;MIT-0;Apache-2.0;Apache-2.0 OR BSD-3-Clause;Apache Software License;BSD-2-Clause;BSD-3-Clause;BSD License;ISC;ISC License (ISCL);Zlib;PSF-2.0;CC0-1.0;Unicode-3.0;Unicode-DFS-2016"
test_only="Mozilla Public License 2.0 (MPL 2.0);MPL-2.0;Python Software Foundation License"

python3 -m venv "$work/tool"
"$work/tool/bin/python" -m pip install --quiet --disable-pip-version-check pip-licenses==5.5.5

# Installs $2 into an environment of its own and fails when a package of it has a licence outside $3.
check() {
    python3 -m venv "$work/$1"
    "$work/$1/bin/python" -m pip install --quiet --disable-pip-version-check "$2"
    "$work/tool/bin/pip-licenses" --python "$work/$1/bin/python" --ignore-packages ostrel pip --allow-only="$3" --format=plain
}

check shipped "$project" "$permissive"
check testkit "${project}[testkit]" "$permissive;$test_only"
echo "licences: every shipped package has a permitted licence"
