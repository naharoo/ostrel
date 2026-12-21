#!/usr/bin/env sh
# Runs shellcheck over every shell script of the repository, with the options CI's release-scripts job uses.
# The shellcheck is the pinned one of the PyPI package of that name, installed into a virtual environment under the
# target directory, so the gate needs python3 and a registry read and nothing installed on the machine.
# Usage: scripts/shellcheck.sh
set -eu

version=0.10.0.1
root=$(cd "$(dirname "$0")/.." && pwd)
venv=${CARGO_TARGET_DIR:-$root/target}/shellcheck-venv

installed_version() {
    "$venv/bin/pip" show shellcheck-py 2> /dev/null | sed -n 's/^Version: //p'
}

# An installed pin is reused as it is. A failed install says what it was fetching from where, so that an unreachable
# registry is never read as a defect of a script.
if [ "$(installed_version)" != "$version" ]; then
    # The package has no wheel for Linux on aarch64, where it is built from its sdist: that needs `wheel`, no build
    # isolation, and a second read, of the shellcheck binary from the GitHub releases of the project.
    if ! { python3 -m venv "$venv" \
        && "$venv/bin/python" -m pip install --quiet --disable-pip-version-check wheel \
        && "$venv/bin/python" -m pip install --quiet --disable-pip-version-check --no-build-isolation "shellcheck-py==$version"; }; then
        echo "shellcheck: could not install shellcheck-py==$version from PyPI (and the shellcheck binary it downloads from GitHub releases) into $venv; no script was checked. This is the network or the registry, not a defect of a script." >&2
        exit 1
    fi
fi
if [ "$(installed_version)" != "$version" ]; then
    echo "shellcheck: shellcheck-py $version is not what $venv holds after the install" >&2
    exit 1
fi

cd "$root"
# Listed by find and not by git: the dev container sees a worktree whose git directory is outside its mount, where
# `git ls-files` fails. The pruned directories hold what is not the repository's own: agent hooks and work-package
# evidence (left out in CI too), and what builds and package managers write.
scripts=$(find . \( -name .git -o -name .agents -o -name .brief -o -name target -o -name build -o -name node_modules -o -name .venv \) -prune -o -type f -name '*.sh' -print)
if [ -z "$scripts" ]; then
    echo "shellcheck: no shell script found, which a repository of scripts cannot mean" >&2
    exit 1
fi
echo "$scripts" | tr '\n' '\0' | xargs -0 "$venv/bin/shellcheck" -x -P SCRIPTDIR
