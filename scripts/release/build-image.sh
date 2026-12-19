#!/usr/bin/env sh
# Builds the multi-architecture image of a release from dist/ (`just dist`) into an OCI archive in a directory,
# with the exporter of buildx and no registry, and checks the platforms, the labels and the user in it. Needs
# Docker with a buildx builder of the docker-container driver. Sends nothing anywhere: nothing is pushed.
# Usage: scripts/release/build-image.sh <output directory>
set -eu

here=$(cd "$(dirname "$0")" && pwd)
out=${1:?usage: build-image.sh <output directory>}
version=$(sh "$here/../workspace-version.sh")
revision=${REVISION:-${GITHUB_SHA:-$(git rev-parse HEAD)}}

rm -rf "$out"
mkdir -p "$out"
docker buildx build --platform linux/amd64,linux/arm64 \
    --output "type=oci,dest=$out/ostrel-$version.oci.tar" \
    --build-arg "VERSION=$version" --build-arg "REVISION=$revision" .
python3 -I "$here/artefacts.py" image "$out" --version "$version" --revision "$revision"
