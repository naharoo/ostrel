#!/usr/bin/env sh
# Runs the example tests of the Python test kit against the image of this commit: `ostrel:<workspace version>`,
# the one `just image` builds from the binaries of `just dist` (the steps of the release workflow), or the image
# OSTREL_IMAGE names. Without OSTREL_IMAGE, an image whose revision label is not this commit's is built again.
# Needs Docker, protoc, and a virtual environment with the `dev` extra (`./ready.sh` makes it).
# Usage: scripts/example-tests.sh [pytest arguments] (from sdks/python)
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$here/../.." && pwd)
cd "$repo"

if [ -z "${OSTREL_IMAGE:-}" ]; then
    version=$(scripts/workspace-version.sh)
    image=ostrel:$version
    revision=$(docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$image" 2>/dev/null || true)
    if [ "$revision" != "$(git rev-parse HEAD)" ]; then
        echo "example-tests: building the image of this commit as $image" >&2
        just dist
        just image
    fi
    OSTREL_IMAGE=$image
fi
export OSTREL_IMAGE
unset OSTREL_BIN
echo "example-tests: node from the image $OSTREL_IMAGE" >&2

cd "$here"
[ -x .venv/bin/pytest ] || { echo "example-tests: no .venv here; run ./ready.sh once" >&2; exit 1; }
exec .venv/bin/pytest --no-cov -m example tests/examples "$@"
