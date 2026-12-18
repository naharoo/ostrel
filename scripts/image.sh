#!/usr/bin/env sh
# Builds the release image for this machine's architecture from the binaries of `just dist` and runs the image
# test against it. Needs Docker and dist/; set IMAGE to name the image and REVISION for its label. IMAGE_PLATFORM
# (linux/amd64 or linux/arm64) builds and tests the image of the other architecture, which runs under emulation
# where the machine has it set up; READY_WITHIN then says how many seconds the slower start is given.
set -eu

version=$(scripts/workspace-version.sh)
image=${IMAGE:-ostrel:$version}
if [ -n "${IMAGE_PLATFORM:-}" ]; then
    platform=$IMAGE_PLATFORM
else
    case "$(uname -m)" in
        x86_64) platform=linux/amd64 ;;
        arm64 | aarch64) platform=linux/arm64 ;;
        *) echo "image: no image for $(uname -m)" >&2; exit 1 ;;
    esac
fi

docker build --platform "$platform" --tag "$image" \
    --build-arg "VERSION=$version" --build-arg "REVISION=${REVISION:-$(git rev-parse HEAD)}" .
docker image ls --format 'image: {{.Repository}}:{{.Tag}} {{.Size}} ({{.ID}})' "$image"
docker image inspect --format 'image: user {{.Config.User}} labels {{json .Config.Labels}}' "$image"
IMAGE_PLATFORM=$platform scripts/image-test.sh "$image" "$version"
