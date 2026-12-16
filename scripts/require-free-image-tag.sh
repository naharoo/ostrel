#!/usr/bin/env sh
# Fails if the registry answers that the image reference exists: a published version is immutable, so a rerun of a
# release never replaces a digest. A reference the registry does not know is free, and so is one in a package that
# does not exist yet, which a registry answers with "denied" or "unauthorized" to the read of a manifest. Any other
# answer (an error, a network failure) fails, loudly, because it does not tell.
# Usage: scripts/require-free-image-tag.sh <image>:<version>
set -eu

reference=$1

if answer=$(docker buildx imagetools inspect "$reference" 2>&1); then
    echo "require-free-image-tag: $reference is already published; a version is immutable" >&2
    exit 1
fi
case $(printf '%s' "$answer" | tr '[:upper:]' '[:lower:]') in
    *"not found"* | *"name_unknown"* | *"manifest_unknown"* | *"denied"* | *"unauthorized"*)
        echo "require-free-image-tag: $reference is free"
        ;;
    *)
        echo "require-free-image-tag: could not tell whether $reference exists: $answer" >&2
        exit 1
        ;;
esac
