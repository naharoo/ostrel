#!/usr/bin/env sh
# Publishes the npm packages of a release, or says what it would do.
# The packages are the tarballs `naharoo-ostrel-<name>-<version>.tgz` of the directory, built and checked by
# build-npm.sh; the SDK goes first because the test kit depends on it. Every package is asked about first and
# nothing is sent if one is published with other content.
# Usage: scripts/release/publish-npm.sh <plan|publish> <directory of the .tgz files>
# `publish` runs only on the push of the tag v<version>, in a job with `id-token: write`, and holds no token: npm
# (11.5.1 or later) exchanges the OIDC token of the job for one of the package, which exists only if the
# package's trusted publisher names this repository, the workflow release.yml and the environment release, and
# which npm records as provenance. The script refuses when a stored token is set beside it, so that no fallback
# can work unseen, and when the job has no OIDC token or npm is too old to use it.
set -eu

# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

mode=${1:-}
directory=${2:-}
require_mode "$mode" plan publish
version=$(release_version)
packages="sdk testkit"

if [ "$mode" = publish ]; then
    require_version_tag_push
    forbid_stored_tokens NODE_AUTH_TOKEN NPM_TOKEN
    forbid_npm_credential_settings
    require_oidc
    require_npm_at_least 11.5.1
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

for package in $pending; do
    npm publish "$directory/naharoo-ostrel-$package-$version.tgz" --access public
done
