#!/usr/bin/env sh
# Fails unless the registry answers that the image reference does not exist: a published version is immutable, so a
# rerun of a release never replaces a digest. Any other answer (an error, a network failure) also fails, loudly.
# Usage: scripts/require-free-image-tag.sh <image>:<version>
set -eu

reference=$1

if answer=$(docker buildx imagetools inspect "$reference" 2>&1); then
    echo "require-free-image-tag: $reference is already published; a version is immutable" >&2
    exit 1
fi
case "$answer" in
    *"not found"* | *"NAME_UNKNOWN"* | *"MANIFEST_UNKNOWN"*) echo "require-free-image-tag: $reference is free" ;;
    *)
        echo "require-free-image-tag: could not tell whether $reference exists: $answer" >&2
        exit 1
        ;;
esac
