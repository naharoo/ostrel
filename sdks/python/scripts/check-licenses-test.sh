#!/usr/bin/env sh
# Tests scripts/check-licenses.sh against fixture projects it builds itself: each is a package named ostrel whose
# dependencies, shipped or in the testkit extra, carry the licence the case chooses, and the exit status and the
# refusal are compared with exactly what the script must say. Needs the network, as the gate does.
# Usage: scripts/check-licenses-test.sh (from sdks/python)
set -eu

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

failures=0

fail() {
    echo "FAIL: $1" >&2
    failures=$((failures + 1))
}

# A package $1 whose licence classifier is $2.
dependency() {
    module=$(echo "$1" | tr - _)
    mkdir -p "$work/$1"
    cat > "$work/$1/pyproject.toml" <<TOML
[build-system]
requires = ["setuptools>=77"]
build-backend = "setuptools.build_meta"

[project]
name = "$1"
version = "1.0.0"
classifiers = ["License :: OSI Approved :: $2"]

[tool.setuptools]
py-modules = ["$module"]
TOML
    : > "$work/$1/$module.py"
}

# A project named ostrel that depends on $2 in the dependencies, and on $3 in the testkit extra; each is a
# TOML list of the fixture dependencies.
project() {
    mkdir -p "$work/$1"
    cat > "$work/$1/pyproject.toml" <<TOML
[build-system]
requires = ["setuptools>=77"]
build-backend = "setuptools.build_meta"

[project]
name = "ostrel"
version = "1.0.0"
dependencies = $2

[project.optional-dependencies]
testkit = $3

[tool.setuptools]
py-modules = ["ostrel"]
TOML
    : > "$work/$1/ostrel.py"
}

dependency mpl-lib "Mozilla Public License 2.0 (MPL 2.0)"
dependency psf-lib "Python Software Foundation License"
dependency gpl-lib "GNU General Public License v3 (GPLv3)"
dependency mit-lib "MIT License"

ref() { printf '"%s @ file://%s/%s"' "$1" "$work" "$1"; }

# Runs the script on the project $1 and checks its exit status ($2) and that its output holds the line $3.
check() {
    name=$1
    expected_status=$2
    expected_line=$3
    status=0
    output=$(sh "$here/check-licenses.sh" "$work/$name" 2>&1) || status=$?
    if [ "$status" != "$expected_status" ]; then
        fail "$name: exit status $status, expected $expected_status; output: $output"
    elif ! printf '%s\n' "$output" | grep -qF "$expected_line"; then
        fail "$name: the output lacks '$expected_line': $output"
    fi
}

project permissive_everywhere "[$(ref mit-lib)]" "[$(ref mit-lib)]"
check permissive_everywhere 0 "licences: every shipped package has a permitted licence"

project mpl_and_psf_in_the_extra "[]" "[$(ref mpl-lib), $(ref psf-lib)]"
check mpl_and_psf_in_the_extra 0 "licences: every shipped package has a permitted licence"

project mpl_that_ships "[$(ref mpl-lib)]" "[]"
check mpl_that_ships 1 "mpl-lib"

project gpl_in_the_extra "[]" "[$(ref gpl-lib)]"
check gpl_in_the_extra 1 "gpl-lib"

if [ "$failures" != 0 ]; then
    exit 1
fi
echo "check-licenses-test: 4 cases as expected"
