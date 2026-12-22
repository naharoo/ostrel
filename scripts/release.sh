#!/usr/bin/env sh
# Releases the given version: sets the one version line of the repository everywhere a registry reads it, asks the
# lockfiles to follow, verifies the result with sdk-versions.sh, commits, tags v<version> and pushes master and the
# tag together, which starts the release workflow. Run from a clean master; a version is spent once, so an existing
# tag, a dirty tree or a master behind origin is refused before anything changes.
# Usage: scripts/release.sh <version | v<version>> [repository root]
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=${2:-$here/..}
cd "$root"

raw=${1:?usage: scripts/release.sh <version | v<version>> [repository root]}
version=${raw#v}
if ! printf '%s' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'; then
    echo "release: $raw is not a version of the shape <major>.<minor>.<patch> with an optional pre-release" >&2
    exit 1
fi
tag=v$version

branch=$(git symbolic-ref --short -q HEAD || echo "a detached HEAD")
if [ "$branch" != master ]; then
    echo "release: run it from master, not $branch" >&2
    exit 1
fi
if [ -n "$(git status --porcelain)" ]; then
    echo "release: the tree is not clean; the release commit must hold the version change and nothing else" >&2
    exit 1
fi
if git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
    echo "release: the tag $tag already exists" >&2
    exit 1
fi
if [ -n "$(git ls-remote --tags origin "refs/tags/$tag")" ]; then
    echo "release: the tag $tag already exists on origin" >&2
    exit 1
fi
git fetch -q origin master
if ! git merge-base --is-ancestor FETCH_HEAD HEAD; then
    echo "release: master is behind origin/master; pull first" >&2
    exit 1
fi

old=$(sh scripts/workspace-version.sh)
escaped=$(printf '%s' "$old" | sed 's/[.[\*^$]/\\&/g')

rewrite() {
    sed "$2" "$1" > "$1.release" && mv "$1.release" "$1"
}

rewrite Cargo.toml "s/^version = \"$escaped\"\$/version = \"$version\"/"
for crate in ostrel-sdk ostrel-codegen; do
    rewrite "crates/$crate/Cargo.toml" "s/version = \"=$escaped\"/version = \"=$version\"/"
done
rewrite sdks/java/gradle.properties "s/^version=.*\$/version=$version/"
for manifest in sdks/ts/package.json sdks/ts/packages/sdk/package.json sdks/ts/packages/testkit/package.json; do
    rewrite "$manifest" "s/^  \"version\": \"[^\"]*\"\(,\{0,1\}\)\$/  \"version\": \"$version\"\1/"
done
rewrite sdks/ts/packages/testkit/package.json "s/\"@naharoo\/ostrel-sdk\": \"$escaped\"/\"@naharoo\/ostrel-sdk\": \"$version\"/"
rewrite sdks/python/pyproject.toml "s/^version = \"[^\"]*\"\$/version = \"$version\"/"

tab=$(printf '\t')
while IFS=$tab read -r file template; do
    case $file in '' | '#'*) continue ;; esac
    [ -f "$file" ] || continue
    awk -v old="$old" -v new="$version" -v template="$template" '
        function with(version, i) { i = index(template, "@"); return substr(template, 1, i - 1) version substr(template, i + 1) }
        BEGIN { from = with(old); to = with(new) }
        { i = index($0, from); if (i > 0) $0 = substr($0, 1, i - 1) to substr($0, i + length(from)) }
        1' "$file" > "$file.release" && mv "$file.release" "$file"
done < "$here/version-lines.tsv"

if [ -f Cargo.lock ]; then
    cargo update --workspace --quiet
fi
if [ -f sdks/ts/package-lock.json ]; then
    (cd sdks/ts && npm install --package-lock-only --silent)
fi

sh scripts/sdk-versions.sh

if git diff --quiet; then
    echo "release: every manifest is already at $version; tagging the unchanged HEAD"
else
    git add -A
    git commit -q -m "chore(release): $tag"
fi
git tag -a "$tag" -m "$tag"
git push --atomic -q origin master "refs/tags/$tag"
echo "release: pushed master and the tag $tag; the release workflow runs from the tag"
