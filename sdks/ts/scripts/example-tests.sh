#!/usr/bin/env sh
# Runs the example tests of the TypeScript test kit against the image `scripts/example-image.sh` names: the image of
# this commit, or the image OSTREL_IMAGE names, which is never replaced by another when it does not exist.
# Needs Docker, protoc, and Node 22.
# Usage: scripts/example-tests.sh [vitest arguments] (from anywhere)
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$here/../.." && pwd)

OSTREL_IMAGE=$("$repo/scripts/example-image.sh")
export OSTREL_IMAGE
unset OSTREL_BIN
echo "example-tests: node from the image $OSTREL_IMAGE" >&2

cd "$here"
npm ci --no-audit --no-fund
npm run build
node checks/generate.mjs
exec node_modules/.bin/vitest run --config examples/vitest.config.ts "$@"
