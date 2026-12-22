#!/usr/bin/env sh
# Fails if the version of any SDK manifest differs from the version of the workspace, the one every crate, the
# released binary and every SDK carry, and names each manifest that differs. The dependencies a registry reads as
# part of a package, that of each published crate on ostrel-gateway-proto and those a package of the workspace
# declares on another, are versions too, and must be the workspace's.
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

# One version line: a published crate takes the version of the workspace and has none of its own.
for crate in ostrel-gateway-proto ostrel-sdk ostrel-codegen; do
    manifest=crates/$crate/Cargo.toml
    if [ ! -f "$manifest" ]; then
        echo "sdk-versions: $manifest does not exist" >&2
        failed=1
        continue
    fi
    if ! grep -q '^version\.workspace = true$' "$manifest"; then
        echo "sdk-versions: $manifest does not take the version of the workspace (version.workspace = true)" >&2
        failed=1
    fi
    [ "$crate" = ostrel-gateway-proto ] && continue
    version=$(sed -n 's/^ostrel-gateway-proto = {.*version = "\([^"]*\)".*}$/\1/p' "$manifest" | head -n 1)
    case $version in
        =*) version=${version#=} ;;
        ?*)
            echo "sdk-versions: $manifest depends on ostrel-gateway-proto $version, which is not the exact requirement =$workspace" >&2
            failed=1
            continue
            ;;
    esac
    if [ -z "$version" ]; then
        echo "sdk-versions: $manifest declares no version of ostrel-gateway-proto" >&2
        failed=1
    elif [ "$version" != "$workspace" ]; then
        echo "sdk-versions: $manifest depends on ostrel-gateway-proto $version, the workspace is $workspace" >&2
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

# The npm test kit is published with the SDK as its dependency: the loop above reads the version it asks for, and
# a test kit that asks for none would publish without it.
testkit=sdks/ts/packages/testkit/package.json
if [ -f "$testkit" ] && ! grep -q '"@naharoo/ostrel-sdk":' "$testkit"; then
    echo "sdk-versions: $testkit declares no dependency on @naharoo/ostrel-sdk" >&2
    failed=1
fi

# The lines of source that carry the version, named in version-lines.tsv: what a runtime announces in its Hello, the
# range it admits and the range each generated stub declares.
tab=$(printf '\t')
while IFS=$tab read -r file template; do
    case $file in '' | '#'*) continue ;; esac
    if [ ! -f "$file" ]; then
        echo "sdk-versions: $file does not exist" >&2
        failed=1
        continue
    fi
    expected=$(printf '%s' "$template" | awk -v version="$workspace" '{ i = index($0, "@"); print substr($0, 1, i - 1) version substr($0, i + 1) }')
    if ! grep -qF -e "$expected" "$file"; then
        echo "sdk-versions: $file does not hold $expected" >&2
        failed=1
    fi
done < "$here/version-lines.tsv"

if [ "$failed" != 0 ]; then
    exit 1
fi
echo "sdk-versions: every SDK manifest is at $workspace"
