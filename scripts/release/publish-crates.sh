#!/usr/bin/env sh
# Publishes the crates of a release to crates.io, or says what it would do.
# The crates are the files `<crate>-<version>.crate` of the directory, built and checked by build-crates.sh; the
# order is the order of their dependencies, and what the registry holds afterwards is compared with them again. Every crate is asked about first and nothing is sent if one of them
# is published with other content: a version of crates.io is never replaced.
# Usage: scripts/release/publish-crates.sh <plan|publish> <directory of the .crate files>
# `publish` runs only on the push of the tag v<version>, and reads CARGO_REGISTRY_TOKEN, the short-lived token that
# rust-lang/crates-io-auth-action minted from the OIDC token of the job and revokes when the job ends: there is no
# stored token of crates.io, so no build script of a dependency can read one.
set -eu

# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

mode=${1:-}
directory=${2:-}
require_mode "$mode" plan publish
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

# `cargo publish` cannot upload a crate that is already packed: it packs from the source itself. So the crates are
# packed again here, before anything is sent, and each must be the very file the release built and installed: the
# bytes checked by build-crates.sh and install-crates.sh are then the bytes cargo packs to publish, not an
# assumption. Packing is reproducible (no timestamp or path enters a crate), so a difference means the tree is not
# the one that was built.
if [ -n "$pending" ]; then
    repack=""
    for crate in $pending; do
        repack="$repack -p $crate"
    done
    # shellcheck disable=SC2086 # the words of $repack are the arguments
    cargo package --locked --no-verify $repack
    for crate in $pending; do
        built=$(sha256_of "$directory/$crate-$version.crate")
        packed=$(sha256_of "${CARGO_TARGET_DIR:-target}/package/$crate-$version.crate")
        if [ "$built" != "$packed" ]; then
            echo "publish-crates: $crate $version packs again to sha256:$packed, not sha256:$built of the crate the release checked; nothing was sent" >&2
            exit 1
        fi
    done
fi

# `--no-verify`: cargo's verification compiles the crate with every dependency of it, which runs their build
# scripts with the token in the environment, short-lived as it is. The crates were built and compiled as the
# registry will serve them by build-crates.sh, from the same commit and without a token.
for crate in $pending; do
    cargo publish --locked --no-verify -p "$crate"
done

# What the registry now serves must be what build-crates.sh checked, which the comparison above promised and this
# confirms from the registry's side.
for crate in $pending; do
    state=$(registry_state crates "$crate" "$version" "$directory/$crate-$version.crate") || exit 2
    if [ "$state" != same ]; then
        echo "publish-crates: $crate $version is on the registry with other content than the crate the release checked" >&2
        exit 1
    fi
done
