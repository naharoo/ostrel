#!/usr/bin/env sh
# Runs the four things a release must still do once it is published, against what the registries serve and nothing the
# repository built:
#   serve                      scripts/image-test.sh on the pulled image: its default command, `ostrel serve`, with a
#                              mounted configuration, as the user and on the read-only filesystem the image is meant
#                              for, ready, and drained by SIGTERM. The test kits replace that command with `dev`.
#   kits                       a node started from the released image through each test kit as the registries serve
#                              it (the `testkit` extra of `ostrel` from PyPI, `@naharoo/ostrel-testkit` from npm,
#                              `ostrel-testkit` from Maven Central), and a client of the kit connected to it.
#   examples <python|ts|java>  the example tests of that language's test kit, with the nodes started from the released
#                              image. The image is pulled first, so that the registry answers for the reference
#                              (a reference the registry does not hold fails here, with what it said, and never
#                              runs against a local image of the same name), and its revision label must be the
#                              commit of the tag.
#   consumers [directory]      the four consumers of the harness (M1's first call, made by a caller reaching a
#                              responder through three nodes on Redis), built from the files crates.io, npm, PyPI and
#                              Maven Central serve for this version, fetched by fetch_published.py into the one
#                              input each consumer takes (ADR 1082), with the nodes from the released image.
# Usage: scripts/release/check-released.sh serve
#        scripts/release/check-released.sh kits
#        scripts/release/check-released.sh examples <language>
#        scripts/release/check-released.sh consumers [<directory to fetch into>]
# The version is the workspace's; OSTREL_IMAGE names another image only to show a reference that does not exist
# failing. OSTREL_RELEASE_REVISION names the commit the image must carry (HEAD, which is the tag's commit on a tag).
# OSTREL_RELEASE_VERSION names a version to fetch instead of the workspace's, only to show one that was never
# published failing. OSTREL_MAVEN_POLLS is how many times the fetch asks Maven Central for a version it answers 404
# for, a minute apart, before it fails: Central serves a version up to an hour after accepting it. IMAGE_PLATFORM and
# READY_WITHIN reach image-test.sh unchanged.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
version=${OSTREL_RELEASE_VERSION:-$(cd "$root" && sh scripts/workspace-version.sh)}
image=${OSTREL_IMAGE:-ghcr.io/naharoo/ostrel:$version}
revision=${OSTREL_RELEASE_REVISION:-$(git -C "$root" rev-parse HEAD)}
mode=${1:-}

# A binary named by the machine would replace the image as the node, and what ran would not be what was released.
unset OSTREL_BIN

pull_released_image() {
    if ! docker pull --quiet "$image" > /dev/null; then
        echo "check-released: the registry did not give the image $image (docker pull said the above)" >&2
        exit 1
    fi
    carried=$(docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$image")
    if [ "$carried" != "$revision" ]; then
        echo "check-released: the image $image carries the revision '$carried', not $revision" >&2
        exit 1
    fi
}

case $mode in
    examples)
        language=${2:-}
        case $language in
            python | ts | java) ;;
            *) echo "usage: check-released.sh examples <python|ts|java>" >&2; exit 2 ;;
        esac
        pull_released_image
        export OSTREL_IMAGE="$image"
        cd "$root"
        just "example-tests-$language"
        echo "check-released: the example tests of the $language test kit passed against $image"
        ;;
    serve)
        [ "$#" -eq 1 ] || { echo "usage: check-released.sh serve" >&2; exit 2; }
        pull_released_image
        sh "$root/scripts/image-test.sh" "$image" "$version"
        echo "check-released: ostrel serve ran from the image the registry serves for $version"
        ;;
    kits)
        [ "$#" -eq 1 ] || { echo "usage: check-released.sh kits" >&2; exit 2; }
        pull_released_image
        export OSTREL_IMAGE="$image"
        for language in python ts java; do
            sh "$here/probe-kit-$language.sh" "$version"
        done
        echo "check-released: a node started through each published test kit from $image, and a client connected"
        ;;
    consumers)
        out=${2:-${CARGO_TARGET_DIR:-$root/target}/released}
        pull_released_image
        if [ -n "${OSTREL_MAVEN_POLLS:-}" ]; then
            python3 -I "$here/fetch_published.py" "$out" --version "$version" --maven-polls "$OSTREL_MAVEN_POLLS"
        else
            python3 -I "$here/fetch_published.py" "$out" --version "$version"
        fi
        export OSTREL_IMAGE="$image"
        sh "$root/scripts/consumers/consume-rust.sh" "$out/crates"
        sh "$root/scripts/consumers/consume-python.sh" "$out/python"
        sh "$root/scripts/consumers/consume-ts.sh" "$out/npm"
        sh "$root/scripts/consumers/consume-java.sh" "$out/maven"
        echo "check-released: four consumers, built from what the registries serve for $version, called through $image"
        ;;
    *)
        echo "usage: check-released.sh <serve|kits|examples <language>|consumers [<directory>]>" >&2
        exit 2
        ;;
esac
