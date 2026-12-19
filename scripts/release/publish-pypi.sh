#!/usr/bin/env sh
# Decides what a release uploads to PyPI, and says so; the upload itself is the step of the workflow that uses
# PyPI's trusted publishing, which needs no secret. The files are the wheel and the sdist of the directory, built
# and checked by build-python.sh. `skip=true` is written to the file GITHUB_OUTPUT names when PyPI already holds
# both files with this content, so that a rerun of a half-finished release uploads nothing; any file PyPI holds
# with other content stops the release.
# Usage: scripts/release/publish-pypi.sh <plan|publish> <directory of the wheel and the sdist>
# `publish` runs only on the push of the tag v<version>.
set -eu

# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

mode=${1:-}
directory=${2:-}
require_mode "$mode" plan publish
version=$(release_version)

if [ "$mode" = publish ]; then
    require_version_tag_push
fi

failed=0
free=0
for file in "ostrel-$version-py3-none-any.whl" "ostrel-$version.tar.gz"; do
    state=$(registry_state pypi ostrel "$version" "$directory/$file") || exit 2
    plan_line pypi "$file" "$version" "$state"
    case "$state" in
        free) free=$((free + 1)) ;;
        different) failed=1 ;;
    esac
done
if [ "$failed" != 0 ]; then
    exit 1
fi
if [ "$free" = 0 ]; then
    skip=true
else
    skip=false
fi
echo "publish-pypi: skip=$skip"
if [ "$mode" = publish ] && [ -n "${GITHUB_OUTPUT:-}" ]; then
    echo "skip=$skip" >> "$GITHUB_OUTPUT"
fi
