#!/usr/bin/env sh
# Builds the matrix fixtures of the TypeScript SDK: the stubs of the example contract (generate-fixture-stubs.sh), the
# compiled programs, and the two executables the cross-language matrix runs, at the paths it looks for them.
# Needs protoc and Node 22; it installs the dependencies where `node_modules` has none, and builds the SDK.
# Usage: scripts/build-fixtures.sh (from anywhere)
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
fixtures=$here/fixtures

cd "$here"
if [ ! -x node_modules/.bin/tsc ]; then
    npm ci --no-audit --no-fund
fi
npm run build

rm -rf "$fixtures/dist"
sh "$here/scripts/generate-fixture-stubs.sh"
node_modules/.bin/tsc -p "$fixtures/tsconfig.build.json"

# Each fixture is a program of its own, as every port's is: the matrix starts it with no environment of ours.
for role in caller responder; do
    cat > "$fixtures/$role" <<WRAPPER
#!/bin/sh
# Written by scripts/build-fixtures.sh; not committed.
exec node "$fixtures/dist/src/$role.js" "\$@"
WRAPPER
    chmod +x "$fixtures/$role"
done

echo "build-fixtures: $fixtures/caller and $fixtures/responder are built" >&2
