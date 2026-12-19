#!/usr/bin/env sh
# Publishes the crates of a release to crates.io, or says what it would do.
# The crates are the files `<crate>-<version>.crate` of the directory, built and checked by build-crates.sh; the
# order is the order of their dependencies. Every crate is asked about first and nothing is sent if one of them
# is published with other content: a version of crates.io is never replaced.
# Usage: scripts/release/publish-crates.sh <plan|publish> <directory of the .crate files>
# `publish` runs only on the push of the tag v<version>, and reads the token of CARGO_REGISTRY_TOKEN.
set -eu

# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

mode=${1:-}
directory=${2:-}
require_mode "$mode"
version=$(release_version)
crates="ostrel-gateway-proto ostrel-codegen ostrel-sdk"

if [ "$mode" = publish ]; then
    require_version_tag_push
    require_secrets CARGO_REGISTRY_TOKEN
fi

pending=""
failed=0
for crate in $crates; do
    state=$(registry_state crates "$crate" "$version" "$directory/$crate-$version.crate") || exit 2
    plan_line crates "$crate" "$version" "$state"
    case "$state" in
        free) pending="$pending $crate" ;;
        different) failed=1 ;;
    esac
done
if [ "$failed" != 0 ]; then
    exit 1
fi
if [ "$mode" = plan ]; then
    exit 0
fi

for crate in $pending; do
    cargo publish --locked -p "$crate"
done
