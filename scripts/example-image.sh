#!/usr/bin/env sh
# Prints the image the example tests of a test kit run a node from: the image OSTREL_IMAGE names, as it is written
# and without looking at whether it exists, or else `ostrel:<workspace version>` built from this commit when no image
# of that name carries this commit's revision label (a working tree with changes builds again, and the label of what
# was built is checked). Run from anywhere; progress goes to stderr, the reference alone
# to stdout.
set -eu

repo=$(cd "$(dirname "$0")/.." && pwd)
cd "$repo"

if [ -n "${OSTREL_IMAGE+set}" ]; then
    [ -n "$OSTREL_IMAGE" ] || { echo "example-image: OSTREL_IMAGE is set and empty; unset it or name an image" >&2; exit 1; }
    printf '%s\n' "$OSTREL_IMAGE"
    exit 0
fi

revision_label() {
    docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$image" 2>/dev/null || true
}

image=ostrel:$(scripts/workspace-version.sh)
head=$(git rev-parse HEAD)
# The label says HEAD even for an image built from a working tree with changes, so a tree with changes is built again.
if [ "$(revision_label)" != "$head" ] || [ -n "$(git status --porcelain)" ]; then
    echo "example-image: building the image of this commit as $image" >&2
    just dist >&2
    IMAGE="$image" REVISION="$head" just image >&2
    built=$(revision_label)
    [ "$built" = "$head" ] || {
        echo "example-image: the image $image carries the revision $built after the build, not $head" >&2
        exit 1
    }
fi
printf '%s\n' "$image"
