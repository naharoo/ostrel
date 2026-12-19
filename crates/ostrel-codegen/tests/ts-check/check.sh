#!/bin/sh
# Type-checks the TypeScript golden against the real @bufbuild/protobuf, the output of protoc-gen-es, and the
# declaration of the runtime surface in surface/index.d.ts, with `usage_check.ts` calling and serving the stub, and
# type-checks the golden of the contract with keys in oneofs, whose emptiness tests read through case and value.
# Needs node 22, npm and protoc, and a network for npm. Run from anywhere; it works in a temporary directory.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp "$here/package.json" "$here/tsconfig.json" "$work/"
mkdir -p "$work/gen" "$work/surface"
(cd "$work" && npm install --no-audit --no-fund --no-package-lock >/dev/null)
mkdir -p "$work/node_modules/@naharoo/ostrel-sdk"
cp "$here/surface/index.d.ts" "$work/surface/index.d.ts"
cat > "$work/node_modules/@naharoo/ostrel-sdk/package.json" <<'JSON'
{"name":"@naharoo/ostrel-sdk","version":"0.1.0","type":"module","types":"index.d.ts","exports":{".":{"types":"./index.d.ts"}}}
JSON
cp "$here/surface/index.d.ts" "$work/node_modules/@naharoo/ostrel-sdk/index.d.ts"
protoc -I "$root/proto/examples" -I "$root/proto" \
  --plugin=protoc-gen-es="$work/node_modules/.bin/protoc-gen-es" \
  --es_out="$work/gen" --es_opt=target=ts,import_extension=js \
  "$root/proto/examples/acme/orders/v1/orders.proto" "$root/proto/ostrel/options.proto"
cp "$root/crates/ostrel-codegen/tests/golden/ts/acme/orders/v1/orders_ostrel.ts" "$work/gen/acme/orders/v1/"
cp "$here/usage_check.ts" "$work/gen/acme/orders/v1/"
protoc -I "$root/crates/ostrel-codegen/tests/fixtures" -I "$root/proto" \
  --plugin=protoc-gen-es="$work/node_modules/.bin/protoc-gen-es" \
  --es_out="$work/gen" --es_opt=target=ts,import_extension=js \
  "$root/crates/ostrel-codegen/tests/fixtures/acme/keys/v1/keys.proto"
cp "$root/crates/ostrel-codegen/tests/golden/ts-keys/acme/keys/v1/keys_ostrel.ts" "$work/gen/acme/keys/v1/"
cd "$work" && node_modules/.bin/tsc -p .
