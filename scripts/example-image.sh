#!/usr/bin/env sh
# Prints the image the example tests of a test kit run a node from: the image OSTREL_IMAGE names, as it is written
# and without looking at whether it exists, or else `ostrel:<workspace version>` built from this commit when no image
# of that name carries this commit's revision label. Run from anywhere; progress goes to stderr, the reference alone
# to stdout.
set -eu

repo=$(cd "$(dirname "$0")/.." && pwd)
cd "$repo"

if [ -n "${OSTREL_IMAGE+set}" ]; then
    [ -n "$OSTREL_IMAGE" ] || { echo "example-image: OSTREL_IMAGE is set and empty; unset it or name an image" >&2; exit 1; }
    printf '%s\n' "$OSTREL_IMAGE"
    exit 0
fi

image=ostrel:$(scripts/workspace-version.sh)
revision=$(docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$image" 2>/dev/null || true)
if [ "$revision" != "$(git rev-parse HEAD)" ]; then
    echo "example-image: building the image of this commit as $image" >&2
    just dist >&2
    just image >&2
fi
printf '%s\n' "$image"
