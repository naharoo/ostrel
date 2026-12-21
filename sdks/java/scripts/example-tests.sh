#!/usr/bin/env sh
# Runs the example tests of the Java test kit against the image `scripts/example-image.sh` names: the image of this
# commit, or the image OSTREL_IMAGE names, which is never replaced by another when it does not exist.
# Needs Docker and JDK 21.
# Usage: scripts/example-tests.sh [gradle arguments] (from anywhere)
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$here/../.." && pwd)

OSTREL_IMAGE=$("$repo/scripts/example-image.sh")
export OSTREL_IMAGE
unset OSTREL_BIN
echo "example-tests: node from the image $OSTREL_IMAGE" >&2

cd "$here"
exec ./gradlew --warning-mode=fail :ostrel-testkit:exampleTests "$@"
