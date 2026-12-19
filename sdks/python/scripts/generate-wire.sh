#!/usr/bin/env sh
# Regenerates src/ostrel/gateway/v1 from proto/ostrel/gateway/v1/gateway.proto with the protoc on PATH (28.3, the one
# of the dev image), where the official generator puts it: the module follows the path of the proto file. It records
# the digest of the proto it read in wire.sha256, which a test compares with the proto in the repository so that a
# change to the proto cannot go unregenerated. Usage: scripts/generate-wire.sh (from sdks/python)
set -eu

cd "$(dirname "$0")/.."
root=../../proto
rm -f src/ostrel/gateway/v1/gateway_pb2.py src/ostrel/gateway/v1/gateway_pb2.pyi
protoc -I"$root" --python_out=src --pyi_out=src "$root/ostrel/gateway/v1/gateway.proto"
if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$root/ostrel/gateway/v1/gateway.proto" | cut -d' ' -f1 > wire.sha256
else
    shasum -a 256 "$root/ostrel/gateway/v1/gateway.proto" | cut -d' ' -f1 > wire.sha256
fi
