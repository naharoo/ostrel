#!/usr/bin/env sh
# Builds the wheel, installs it into an empty virtual environment away from the source tree, has protoc
# write the example contract's messages, and imports the golden stub of the code generator against that
# installation. A source-tree import cannot show that the package shadows nothing a generated module
# imports from `ostrel`; an installed wheel can. Usage: scripts/check-wheel.sh (from sdks/python)
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
repo=$(cd "$here/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

python3 -m venv "$work/builder"
"$work/builder/bin/pip" install --quiet --disable-pip-version-check build hatchling==1.33.0
"$work/builder/bin/python" -m build --wheel --no-isolation --outdir "$work/wheels" "$here" >/dev/null

python3 -m venv "$work/clean"
"$work/clean/bin/pip" install --quiet --disable-pip-version-check "$work"/wheels/ostrel-*.whl

mkdir -p "$work/generated"
protoc -I"$repo/proto/examples" -I"$repo/proto" --python_out="$work/generated" \
    "$repo/proto/examples/acme/orders/v1/orders.proto"
golden="$repo/crates/ostrel-codegen/tests/golden/python/acme/orders/v1/orders_ostrel.py"
cp "$golden" "$work/generated/acme/orders/v1/orders_ostrel.py"

cd "$work"
PYTHONPATH="$work/generated" "$work/clean/bin/python" -I -c "
import sys
sys.path.insert(0, '$work/generated')
import ostrel
assert 'site-packages' in ostrel.__file__, ostrel.__file__
from acme.orders.v1 import orders_ostrel
print('wheel: the golden stub imports against the installed', ostrel.SDK_NAME, ostrel.SDK_VERSION)
"
