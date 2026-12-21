#!/usr/bin/env sh
# Builds the matrix fixtures of the Java SDK: the stubs of the example contract, the compiled program, and the two
# executables the cross-language matrix runs, at the paths it looks for them.
# Needs JDK 21; Gradle comes from the wrapper.
# Usage: scripts/build-fixtures.sh (from anywhere)
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
cd "$here"
./gradlew --quiet --warning-mode=fail :fixtures:matrixFixtures
echo "build-fixtures: $here/fixtures/caller and $here/fixtures/responder are built" >&2
