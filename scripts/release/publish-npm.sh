#!/usr/bin/env sh
# Publishes the npm packages of a release, or says what it would do.
# The packages are the tarballs `naharoo-ostrel-<name>-<version>.tgz` of the directory, built and checked by
# build-npm.sh; the SDK goes first because the test kit depends on it. Every package is asked about first and
# nothing is sent if one is published with other content.
# Usage: scripts/release/publish-npm.sh <plan|publish> <directory of the .tgz files>
# `publish` runs only on the push of the tag v<version>, and reads the token of NODE_AUTH_TOKEN, which it hands
# to npm in a configuration file of its own that it removes afterwards (OSTREL_NPMRC names it).
set -eu

# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

mode=${1:-}
directory=${2:-}
require_mode "$mode"
version=$(release_version)
packages="sdk testkit"

if [ "$mode" = publish ]; then
    require_version_tag_push
    require_secrets NODE_AUTH_TOKEN
fi

pending=""
failed=0
for package in $packages; do
    name="@naharoo/ostrel-$package"
    state=$(registry_state npm "$name" "$version" "$directory/naharoo-ostrel-$package-$version.tgz") || exit 2
    plan_line npm "$name" "$version" "$state"
    case "$state" in
        free) pending="$pending $package" ;;
        different) failed=1 ;;
    esac
done
if [ "$failed" != 0 ]; then
    exit 1
fi
if [ "$mode" = plan ]; then
    exit 0
fi

npmrc=${OSTREL_NPMRC:-$(mktemp)}
trap 'rm -f "$npmrc"' EXIT INT TERM
(umask 077 && printf '//registry.npmjs.org/:_authToken=%s\n' "$NODE_AUTH_TOKEN" > "$npmrc")
for package in $pending; do
    npm publish "$directory/naharoo-ostrel-$package-$version.tgz" --access public --userconfig "$npmrc"
done
