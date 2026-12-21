#!/usr/bin/env sh
# Builds the npm packages of a release and packs them (`npm pack`) into a directory, checks what is in the
# tarballs, and has npm say what publishing them would do (dry-run-npm.sh). The licence is copied beside each
# package.json for the pack and removed after. Sends nothing anywhere.
# Usage: scripts/release/build-npm.sh <output directory>
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
case ${1:?usage: build-npm.sh <output directory>} in
    /*) out=$1 ;;
    *) out=$PWD/$1 ;;
esac
version=$(cd "$root" && sh scripts/workspace-version.sh)

cd "$root/sdks/ts"
trap 'rm -f packages/sdk/LICENSE packages/testkit/LICENSE' EXIT INT TERM
npm ci --no-audit --no-fund
npm run build
cp "$root/LICENSE" packages/sdk/LICENSE
cp "$root/LICENSE" packages/testkit/LICENSE
rm -rf "$out"
mkdir -p "$out"
npm pack --workspace @naharoo/ostrel-sdk --workspace @naharoo/ostrel-testkit --pack-destination "$out"
python3 -I "$here/artefacts.py" npm "$out" --version "$version" --names @naharoo/ostrel-sdk,@naharoo/ostrel-testkit
(cd "$root" && sh "$here/dry-run-npm.sh" "$out")
