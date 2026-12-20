#!/usr/bin/env sh
# Builds the matrix fixtures of the Python SDK: the stubs of the example contract and the two executables the
# cross-language matrix runs, at the paths it looks for them (ADR 1042).
# Needs protoc and python3; it makes the virtual environment the fixtures run in where `./ready.sh` has not.
# Usage: scripts/build-fixtures.sh (from sdks/python)
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$here/../.." && pwd)
fixtures=$here/fixtures
generated=$fixtures/generated
golden=$repo/crates/ostrel-codegen/tests/golden/python/acme/orders/v1/orders_ostrel.py
contract=$repo/proto/examples/acme/orders/v1/orders.proto

python=$here/.venv/bin/python
if [ ! -x "$python" ]; then
    python3 -m venv "$here/.venv"
    "$python" -m pip install --quiet --disable-pip-version-check -e "$here"
fi

rm -rf "$generated"
mkdir -p "$generated"
protoc "-I$repo/proto/examples" "-I$repo/proto" "--python_out=$generated" "--pyi_out=$generated" \
    "$contract"
cp "$golden" "$generated/acme/orders/v1/orders_ostrel.py"

# Each fixture is a program of its own, as every port's is: the matrix starts it with no environment of ours.
for role in caller responder; do
    cat > "$fixtures/$role" <<WRAPPER
#!/bin/sh
# Written by scripts/build-fixtures.sh; not committed.
export PYTHONPATH="$generated:$fixtures:$here/src"
exec "$python" -m matrix.$role "\$@"
WRAPPER
    chmod +x "$fixtures/$role"
done

echo "build-fixtures: $fixtures/caller and $fixtures/responder are built" >&2
