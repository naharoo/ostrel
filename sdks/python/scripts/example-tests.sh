#!/usr/bin/env sh
# Runs the example tests of the Python test kit against the image `scripts/example-image.sh` names: the image of this
# commit, or the image OSTREL_IMAGE names, which is never replaced by another when it does not exist.
# Needs Docker, protoc, and a virtual environment with the `dev` extra (`./ready.sh` makes it).
# Usage: scripts/example-tests.sh [pytest arguments] (from sdks/python)
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$here/../.." && pwd)
cd "$repo"

OSTREL_IMAGE=$(scripts/example-image.sh)
export OSTREL_IMAGE
unset OSTREL_BIN
echo "example-tests: node from the image $OSTREL_IMAGE" >&2

cd "$here"
[ -x .venv/bin/pytest ] || { echo "example-tests: no .venv here; run ./ready.sh once" >&2; exit 1; }
exec .venv/bin/pytest --no-cov -m example tests/examples "$@"
