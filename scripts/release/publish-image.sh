#!/usr/bin/env sh
# Publishes the multi-architecture image of a release to ghcr.io, or says what it would do.
# Needs Docker with buildx and dist/ (the binaries of `just dist`), and, to publish, a login to the registry.
# A version already published is never replaced: the script stops when the registry holds the tag.
# Usage: scripts/release/publish-image.sh <plan|publish>
# `publish` runs only on the push of the tag v<version>.
set -eu

# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

mode=${1:-}
require_mode "$mode" plan publish
version=$(release_version)
image=${IMAGE:-ghcr.io/naharoo/ostrel}

if [ "$mode" = publish ]; then
    require_version_tag_push
fi

sh "$release_here/../require-free-image-tag.sh" "$image:$version"
if [ "$mode" = plan ]; then
    echo "plan: image $image:$version is free: it would be pushed for linux/amd64 and linux/arm64"
    exit 0
fi

docker buildx build --platform linux/amd64,linux/arm64 --push \
    --tag "$image:$version" \
    --build-arg "VERSION=$version" --build-arg "REVISION=${GITHUB_SHA:-$(git rev-parse HEAD)}" .
