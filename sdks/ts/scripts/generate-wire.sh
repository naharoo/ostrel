#!/bin/sh
# Writes the protobuf-es messages of the gateway protocol into packages/sdk/src/wire/gen.
# Needs protoc (the dev image has it) and `npm ci` run in this directory. `--check` fails when the committed
# output differs from what the proto produces now.
set -eu
cd "$(dirname "$0")/.."
out=packages/sdk/src/wire/gen
target=$out
[ "${1:-}" = "--check" ] && target=$(mktemp -d)
rm -rf "$target/ostrel" 2>/dev/null || true
mkdir -p "$target"
protoc -I ../../proto \
  --plugin=protoc-gen-es=node_modules/.bin/protoc-gen-es \
  --es_out="$target" --es_opt=target=ts,import_extension=js \
  ostrel/gateway/v1/gateway.proto
node -e 'const{createHash}=require("node:crypto");const{readFileSync,writeFileSync}=require("node:fs");writeFileSync(process.argv[1]+"/PROTO_SHA256",createHash("sha256").update(readFileSync("../../proto/ostrel/gateway/v1/gateway.proto")).digest("hex")+"\n")' "$target"
if [ "${1:-}" = "--check" ]; then
  diff -r "$target" "$out" >/dev/null || { echo "the generated wire messages are stale: run scripts/generate-wire.sh" >&2; exit 1; }
  rm -rf "$target"
fi
