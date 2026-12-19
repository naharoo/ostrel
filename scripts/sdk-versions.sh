#!/usr/bin/env sh
# Fails if the version of any SDK manifest differs from the version of the workspace, the one every crate, the
# released binary and every SDK carry, and names each manifest that differs, or that asks of another package of the
# workspace a version other than it.
# Usage: scripts/sdk-versions.sh [repository root]
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=${1:-$here/..}
cd "$root"

workspace=$(sh "$here/workspace-version.sh")
if [ -z "$workspace" ]; then
    echo "sdk-versions: Cargo.toml declares no workspace version" >&2
    exit 1
fi

declared() {
    case $1 in
        *.json) sed -n 's/^  "version": *"\([^"]*\)",\{0,1\}$/\1/p' "$1" | head -n 1 ;;
        *.toml) sed -n 's/^version = "\([^"]*\)"$/\1/p' "$1" | head -n 1 ;;
        *.properties) sed -n 's/^version=\(.*\)$/\1/p' "$1" | head -n 1 ;;
    esac
}

failed=0
for manifest in \
    sdks/java/gradle.properties \
    sdks/ts/package.json \
    sdks/ts/packages/sdk/package.json \
    sdks/ts/packages/testkit/package.json \
    sdks/python/pyproject.toml; do
    if [ ! -f "$manifest" ]; then
        echo "sdk-versions: $manifest does not exist" >&2
        failed=1
        continue
    fi
    version=$(declared "$manifest")
    if [ -z "$version" ]; then
        echo "sdk-versions: $manifest declares no version" >&2
        failed=1
    elif [ "$version" != "$workspace" ]; then
        echo "sdk-versions: $manifest is $version, the workspace is $workspace" >&2
        failed=1
    fi
done

# A package of the workspace that depends on another package of it asks for exactly the version of the workspace,
# because npm publishes the range as it is written.
for manifest in sdks/ts/packages/*/package.json; do
    [ -f "$manifest" ] || continue
    mismatched=$(sed -n 's/^ *"\(@naharoo\/ostrel-[a-z-]*\)": *"\([^"]*\)",\{0,1\}$/\1 \2/p' "$manifest" | while read -r name range; do
        if [ "$range" != "$workspace" ]; then
            echo "sdk-versions: $manifest depends on $name $range, the workspace is $workspace"
        fi
    done)
    if [ -n "$mismatched" ]; then
        echo "$mismatched" >&2
        failed=1
    fi
done

if [ "$failed" != 0 ]; then
    exit 1
fi
echo "sdk-versions: every SDK manifest is at $workspace"
