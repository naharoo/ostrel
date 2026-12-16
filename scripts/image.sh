#!/usr/bin/env sh
# Builds the release image for this machine's architecture from the binaries of `just dist` and runs the image
# test against it. Needs Docker and dist/; set IMAGE to name the image and REVISION for its label.
set -eu

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
image=${IMAGE:-ostrel:$version}
case "$(uname -m)" in
    x86_64) platform=linux/amd64 ;;
    arm64 | aarch64) platform=linux/arm64 ;;
    *) echo "image: no image for $(uname -m)" >&2; exit 1 ;;
esac

docker build --platform "$platform" --tag "$image" \
    --build-arg "VERSION=$version" --build-arg "REVISION=${REVISION:-$(git rev-parse HEAD)}" .
docker image ls --format 'image: {{.Repository}}:{{.Tag}} {{.Size}} ({{.ID}})' "$image"
docker image inspect --format 'image: user {{.Config.User}} labels {{json .Config.Labels}}' "$image"
scripts/image-test.sh "$image" "$version"
