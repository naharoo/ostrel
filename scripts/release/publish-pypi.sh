#!/usr/bin/env sh
# Decides what a release uploads to PyPI, and stages it; the upload itself is the step of the workflow that uses
# PyPI's trusted publishing, which needs no secret. The files are the wheel and the sdist of the directory, built
# and checked by build-python.sh.
#
# PyPI holds files, not releases, and refuses a file it already holds, whatever its content. So each file is
# asked about on its own and only the ones PyPI does not hold are copied into the directory named by the output
# `packages-dir`, which the upload step sends: a release whose wheel arrived and whose sdist did not is completed
# by a rerun that sends the sdist alone. `skip=true` is written to the file GITHUB_OUTPUT names when PyPI already
# holds both files with this content, so that such a rerun uploads nothing; any file PyPI holds with other
# content stops the release.
#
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
free_files=
for file in "ostrel-$version-py3-none-any.whl" "ostrel-$version.tar.gz"; do
    state=$(registry_state pypi ostrel "$version" "$directory/$file") || exit 2
    plan_line pypi "$file" "$version" "$state"
    case "$state" in
        free) free_files="$free_files $file" ;;
        different) failed=1 ;;
    esac
done
if [ "$failed" != 0 ]; then
    exit 1
fi
if [ -z "$free_files" ]; then
    skip=true
else
    skip=false
fi
echo "publish-pypi: skip=$skip"
if [ "$mode" != publish ]; then
    exit 0
fi

# The files the upload step sends, and nothing else: a file PyPI already holds would be refused and would fail
# the rerun that is meant to complete the release. The path is absolute, because the step that reads it is an
# action and not this script's shell.
case $directory in
    /*) staged=$directory/to-upload ;;
    *) staged=$PWD/$directory/to-upload ;;
esac
rm -rf "$staged"
mkdir -p "$staged"
for file in $free_files; do
    cp "$directory/$file" "$staged/$file"
    echo "publish-pypi: $file would be uploaded"
done
if [ -n "${GITHUB_OUTPUT:-}" ]; then
    echo "skip=$skip" >> "$GITHUB_OUTPUT"
    echo "packages-dir=$staged" >> "$GITHUB_OUTPUT"
fi
