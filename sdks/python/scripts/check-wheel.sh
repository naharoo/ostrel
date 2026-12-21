#!/usr/bin/env sh
# Builds the wheel, installs it into an empty virtual environment away from the source tree, has protoc
# write the example contract's messages, imports the golden stub of the code generator against that
# installation, then uses the surface the stub needs (scripts/wheel_proof.py) and shows that the proof fails
# when an export is missing. A source-tree import cannot show that the package shadows nothing a generated
# module imports from `ostrel`; an installed wheel can. Usage: scripts/check-wheel.sh (from sdks/python)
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
"$work/clean/bin/python" -I "$here/scripts/wheel_proof.py" "$work/generated"

# The proof must be able to fail, in this scratch environment only. First the package stops listing a name the stub
# names in annotations; then, listed again, it no longer has the name, which only resolving the deferred
# annotations can find. Each time the proof must exit non-zero naming the name.
installed=$("$work/clean/bin/python" -I -c "import ostrel; print(ostrel.__file__)")
cp "$installed" "$work/ostrel-init.original"

fails_naming() {
    rm -rf "$(dirname "$installed")/__pycache__"
    if ! "$work/clean/bin/python" -I -c "import sys; sys.path.insert(0, sys.argv[1]); import acme.orders.v1.orders_ostrel" "$work/generated" >/dev/null 2>&1; then
        echo "wheel: the import of the stub failed for a package $1, so the proof is no longer shown to see more than it" >&2
        exit 1
    fi
    if "$work/clean/bin/python" -I "$here/scripts/wheel_proof.py" "$work/generated" >"$work/negative.out" 2>&1; then
        echo "wheel: the proof passed for a package $1" >&2
        exit 1
    fi
    if ! grep -q "Sender" "$work/negative.out"; then
        echo "wheel: the proof failed for a package $1 without naming Sender:" >&2
        cat "$work/negative.out" >&2
        exit 1
    fi
    echo "wheel: the import of the stub passes and the proof fails, naming Sender, for a package $1"
}

sed -i '/^    "Sender",$/d' "$installed"
fails_naming "that no longer lists Sender in __all__"
cp "$work/ostrel-init.original" "$installed"
sed -i '/^    Sender,$/d' "$installed"
fails_naming "that lists Sender and no longer has it"
