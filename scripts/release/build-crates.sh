#!/usr/bin/env sh
# Packages the crates of a release (`cargo package`, which unpacks each crate and compiles it as the registry would
# serve it) into a directory, and checks what is in them. Sends nothing anywhere.
# Usage: scripts/release/build-crates.sh <output directory>
set -eu

here=$(cd "$(dirname "$0")" && pwd)
out=${1:?usage: build-crates.sh <output directory>}
version=$(sh "$here/../workspace-version.sh")
crates="ostrel-gateway-proto ostrel-codegen ostrel-sdk"

cargo package --locked -p ostrel-gateway-proto -p ostrel-codegen -p ostrel-sdk

rm -rf "$out"
mkdir -p "$out"
for crate in $crates; do
    cp "${CARGO_TARGET_DIR:-target}/package/$crate-$version.crate" "$out/"
done
python3 -I "$here/artefacts.py" crates "$out" --version "$version" --names "$(echo "$crates" | tr ' ' ',')"
