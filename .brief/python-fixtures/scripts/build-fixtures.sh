#!/usr/bin/env sh
# Builds the matrix fixtures of the Python SDK: the stubs of the example contract and the two executables the
# cross-language matrix runs, at the paths it looks for them (ADR 1042).
# Needs protoc and a virtual environment with the SDK (`./ready.sh` makes one). Usage: from sdks/python.
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$here/../.." && pwd)
fixtures=$here/fixtures
generated=$fixtures/generated
golden=$repo/crates/ostrel-codegen/tests/golden/python/acme/orders/v1/orders_ostrel.py
contract=$repo/proto/examples/acme/orders/v1/orders.proto

python=$here/.venv/bin/python
[ -x "$python" ] || python=$(command -v python3)

rm -rf "$generated"
mkdir -p "$generated"
protoc "-I$repo/proto/examples" "-I$repo/proto" "--python_out=$generated" "$contract"
cp "$golden" "$generated/acme/orders/v1/orders_ostrel.py"

# Each fixture is a program of its own, as every port's is: the matrix starts it with no environment of ours.
for role in caller responder; do
    cat > "$fixtures/$role" <<WRAPPER
#!/bin/sh
# Written by scripts/build-fixtures.sh; not committed.
PYTHONPATH="$generated:$fixtures:$here/src" export PYTHONPATH
exec "$python" -m matrix.$role "\$@"
WRAPPER
    chmod +x "$fixtures/$role"
done

echo "build-fixtures: $fixtures/caller and $fixtures/responder are built" >&2
