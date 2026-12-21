#!/usr/bin/env sh
# Builds the matrix fixtures of the TypeScript SDK: the stubs of the example contract, the compiled programs, and the
# two executables the cross-language matrix runs, at the paths it looks for them.
# Needs protoc and Node 22; it installs the dependencies where `node_modules` has none, and builds the SDK.
# Usage: scripts/build-fixtures.sh (from anywhere)
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$here/../.." && pwd)
fixtures=$here/fixtures
generated=$fixtures/generated
golden=$repo/crates/ostrel-codegen/tests/golden/ts/acme/orders/v1/orders_ostrel.ts
protoc=${PROTOC:-protoc}

cd "$here"
if [ ! -x node_modules/.bin/tsc ]; then
    npm ci --no-audit --no-fund
fi
npm run build

rm -rf "$generated" "$fixtures/dist"
mkdir -p "$generated"
"$protoc" "-I$repo/proto/examples" "-I$repo/proto" \
    "--plugin=protoc-gen-es=$here/node_modules/.bin/protoc-gen-es" \
    "--es_out=$generated" '--es_opt=target=ts,import_extension=js' \
    "$repo/proto/examples/acme/orders/v1/orders.proto" "$repo/proto/ostrel/options.proto"
cp "$golden" "$generated/acme/orders/v1/orders_ostrel.ts"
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
