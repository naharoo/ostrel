#!/usr/bin/env sh
# Regenerates src/ostrel/_wire from proto/ostrel/gateway/v1/gateway.proto with the protoc on PATH (28.3, the one of the
# dev image), and records the digest of the proto it read in wire.sha256, which a test compares with the proto in the
# repository so that a change to the proto cannot go unregenerated. Usage: scripts/generate-wire.sh (from sdks/python)
set -eu

cd "$(dirname "$0")/.."
proto=../../proto/ostrel/gateway/v1/gateway.proto
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

mkdir -p "$work/ostrel/_wire"
# TEMPORARY: remove this grep once the corrected proto has landed on the base branch. protoc refuses a field that has
# the name of a reserved one, which the proto's `Identity` has; the proto is being fixed centrally, and until then the
# generator reads it without the reserved-name line, which has no effect on the wire.
grep -v '^  reserved "attributes";$' "$proto" > "$work/ostrel/_wire/gateway.proto"
rm -f src/ostrel/_wire/gateway_pb2.py src/ostrel/_wire/gateway_pb2.pyi
protoc -I"$work" --python_out=src --pyi_out=src ostrel/_wire/gateway.proto
if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$proto" | cut -d' ' -f1 > wire.sha256
else
    shasum -a 256 "$proto" | cut -d' ' -f1 > wire.sha256
fi
