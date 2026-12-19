#!/usr/bin/env sh
# Regenerates src/ostrel/gateway/v1 from proto/ostrel/gateway/v1/gateway.proto and src/ostrel/options_pb2 from
# proto/ostrel/options.proto, which every generated contract module imports with the protoc on PATH (28.3, the one
# of the dev image), where the official generator puts it: the module follows the path of the proto file. It records
# the digest of the proto it read in wire.sha256, which a test compares with the proto in the repository so that a
# change to the proto cannot go unregenerated. Usage: scripts/generate-wire.sh (from sdks/python)
set -eu

cd "$(dirname "$0")/.."
root=../../proto
rm -f src/ostrel/gateway/v1/gateway_pb2.py src/ostrel/gateway/v1/gateway_pb2.pyi
rm -f src/ostrel/options_pb2.py src/ostrel/options_pb2.pyi
protoc -I"$root" --python_out=src --pyi_out=src "$root/ostrel/gateway/v1/gateway.proto" "$root/ostrel/options.proto"
digest() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d' ' -f1
    else
        shasum -a 256 "$1" | cut -d' ' -f1
    fi
}
{
    echo "$(digest "$root/ostrel/gateway/v1/gateway.proto")  ostrel/gateway/v1/gateway.proto"
    echo "$(digest "$root/ostrel/options.proto")  ostrel/options.proto"
} > wire.sha256
