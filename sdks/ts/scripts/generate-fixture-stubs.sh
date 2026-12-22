#!/usr/bin/env sh
# Generates the stubs of the example contract the matrix fixtures import, into fixtures/generated, which is not
# committed: the messages by protoc-gen-es and the Ostrel clients from the codegen golden file.
# The gate (`npm run ready`) runs it before the type-aware lint, so the lint resolves the fixtures' imports on a
# fresh checkout as it does beside stubs left by an earlier build.
# Needs protoc and the installed dependencies. Usage: scripts/generate-fixture-stubs.sh (from anywhere)
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$here/../.." && pwd)
generated=$here/fixtures/generated
golden=$repo/crates/ostrel-codegen/tests/golden/ts/acme/orders/v1/orders_ostrel.ts
protoc=${PROTOC:-protoc}

rm -rf "$generated"
mkdir -p "$generated"
"$protoc" "-I$repo/proto/examples" "-I$repo/proto" \
    "--plugin=protoc-gen-es=$here/node_modules/.bin/protoc-gen-es" \
    "--es_out=$generated" '--es_opt=target=ts,import_extension=js' \
    "$repo/proto/examples/acme/orders/v1/orders.proto" "$repo/proto/ostrel/options.proto"
cp "$golden" "$generated/acme/orders/v1/orders_ostrel.ts"
