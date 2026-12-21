#!/usr/bin/env sh
# Tests scripts/release.sh against repositories it builds itself: each case is a git repository with the manifest
# layout of this one, a bare `origin`, and stand-ins for cargo and npm that record what they were asked. The
# script's exit status, output, the versions it wrote, the commit, the tag and what reached origin are compared
# with exactly what they must be. Reaches no network. Usage: scripts/release-test.sh
set -eu

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

failures=0
cases=0

fail() {
    echo "FAIL: $1" >&2
    failures=$((failures + 1))
}

# A git repository named $1 whose every manifest declares the version $2, with its lockfiles, the scripts the
# release needs, recording stand-ins for cargo and npm on bin/, and a bare clone beside it as `origin`.
fixture() {
    root="$work/$1"
    mkdir -p "$root/scripts" "$root/sdks/java" "$root/sdks/ts/packages/sdk" "$root/sdks/ts/packages/testkit" "$root/sdks/python" \
        "$root/crates/ostrel-sdk" "$root/crates/ostrel-codegen" "$root/crates/ostrel-gateway-proto" "$root/bin"
    cp "$here/workspace-version.sh" "$here/sdk-versions.sh" "$here/release.sh" "$root/scripts/"
    printf '[workspace.package]\nversion = "%s"\nedition = "2024"\n' "$2" > "$root/Cargo.toml"
    printf '# a lockfile stand-in\n' > "$root/Cargo.lock"
    printf 'group=io.github.naharoo\nversion=%s\n' "$2" > "$root/sdks/java/gradle.properties"
    printf '{\n  "name": "ostrel-sdks",\n  "version": "%s",\n  "private": true\n}\n' "$2" > "$root/sdks/ts/package.json"
    printf '{\n  "lockfileVersion": 3\n}\n' > "$root/sdks/ts/package-lock.json"
    printf '{\n  "name": "@naharoo/ostrel-sdk",\n  "version": "%s"\n}\n' "$2" > "$root/sdks/ts/packages/sdk/package.json"
    printf '{\n  "name": "@naharoo/ostrel-testkit",\n  "version": "%s",\n  "dependencies": {\n    "@naharoo/ostrel-sdk": "%s"\n  }\n}\n' "$2" "$2" > "$root/sdks/ts/packages/testkit/package.json"
    for crate in ostrel-sdk ostrel-codegen; do
        printf '[package]\nname = "%s"\nversion.workspace = true\n\n[dependencies]\nostrel-gateway-proto = { version = "=%s", path = "../ostrel-gateway-proto" }\n' "$crate" "$2" > "$root/crates/$crate/Cargo.toml"
    done
    printf '[package]\nname = "ostrel-gateway-proto"\nversion.workspace = true\n' > "$root/crates/ostrel-gateway-proto/Cargo.toml"
    printf '[project]\nname = "ostrel"\nversion = "%s"\n' "$2" > "$root/sdks/python/pyproject.toml"
    for tool in cargo npm; do
        printf '#!/usr/bin/env sh\necho "%s $*" >> "$RELEASE_TEST_CALLS"\n' "$tool" > "$root/bin/$tool"
        chmod +x "$root/bin/$tool"
    done
    git -C "$root" init -q -b master
    git -C "$root" config user.name release-test
    git -C "$root" config user.email release-test@invalid
    git -C "$root" add -A
    git -C "$root" commit -q -m "the tree before the release"
    git clone -q --bare "$root" "$work/$1-origin.git"
    git -C "$root" remote add origin "$work/$1-origin.git"
    git -C "$root" fetch -q origin
}

# Runs the release script of fixture $1 with the argument $2 and checks its exit status ($3) and, for a failure,
# that its output holds the line $4.
run() {
    cases=$((cases + 1))
    name=$1
    root="$work/$name"
    status=0
    output=$(cd "$root" && RELEASE_TEST_CALLS="$root/calls.log" PATH="$root/bin:$PATH" sh scripts/release.sh "$2" 2>&1) || status=$?
    if [ "$status" != "$3" ]; then
        fail "$name: exit status $status, expected $3; output: $output"
    elif [ "$3" != 0 ] && ! printf '%s\n' "$output" | grep -qF "$4"; then
        fail "$name: output was
$output
expected it to hold
$4"
    fi
}

expect() {
    cases=$((cases + 1))
    if ! eval "$2"; then
        fail "$1"
    fi
}

# A release from one version to the next: every manifest moves, the lockfiles are asked to follow, the commit and
# the annotated tag exist, and both reach origin together.
fixture moves 0.1.0
run moves 0.2.0 0
root="$work/moves"
expect "moves: every manifest is at 0.2.0" '[ "$(sh "$root/scripts/sdk-versions.sh" "$root")" = "sdk-versions: every SDK manifest is at 0.2.0" ]'
expect "moves: the commit says what it is" '[ "$(git -C "$root" log -1 --format=%s)" = "chore(release): v0.2.0" ]'
expect "moves: the tag is annotated and at HEAD" '[ "$(git -C "$root" for-each-ref --format="%(objecttype) %(*objectname)" refs/tags/v0.2.0)" = "tag $(git -C "$root" rev-parse HEAD)" ]'
expect "moves: origin holds the released commit" '[ "$(git -C "$work/moves-origin.git" rev-parse master)" = "$(git -C "$root" rev-parse HEAD)" ]'
expect "moves: origin holds the tag" 'git -C "$work/moves-origin.git" rev-parse -q --verify refs/tags/v0.2.0 >/dev/null'
expect "moves: Cargo.lock was asked to follow the workspace" 'grep -q "^cargo update --workspace" "$root/calls.log"'
expect "moves: the npm lockfile was asked to follow the manifests" 'grep -q "^npm install --package-lock-only" "$root/calls.log"'
expect "moves: the tree is clean after the release" '[ -z "$(git -C "$root" status --porcelain)" ]'

# The ts test kit's dependency on the sdk moves with the version, or npm publishes a dependency on a version that
# does not exist.
expect "moves: the test kit depends on the sdk at 0.2.0" 'grep -q "\"@naharoo/ostrel-sdk\": \"0.2.0\"" "$root/sdks/ts/packages/testkit/package.json"'

# A leading v is the tag's spelling of the same version.
fixture v_prefixed 0.1.0
run v_prefixed v0.2.0 0
expect "v_prefixed: the manifests are at 0.2.0" '[ "$(sh "$work/v_prefixed/scripts/sdk-versions.sh" "$work/v_prefixed")" = "sdk-versions: every SDK manifest is at 0.2.0" ]'
expect "v_prefixed: the tag is v0.2.0" 'git -C "$work/v_prefixed" rev-parse -q --verify refs/tags/v0.2.0 >/dev/null'

# A version that is not <major>.<minor>.<patch> with an optional pre-release is refused before anything changes.
fixture malformed 0.1.0
run malformed 0.2 1 "release: 0.2 is not a version of the shape <major>.<minor>.<patch>"
expect "malformed: nothing changed" '[ -z "$(git -C "$work/malformed" status --porcelain)" ] && [ -z "$(git -C "$work/malformed" tag -l)" ]'

# A pre-release suffix is a version (ADR 0541 marks its tag as a pre-release).
fixture prereleased 0.1.0
run prereleased 0.2.0-rc.1 0
expect "prereleased: the tag is v0.2.0-rc.1" 'git -C "$work/prereleased" rev-parse -q --verify refs/tags/v0.2.0-rc.1 >/dev/null'

# Only master is released: the tagged commit must be on it.
fixture off_master 0.1.0
git -C "$work/off_master" checkout -q -b wp/elsewhere
run off_master 0.2.0 1 "release: run it from master, not wp/elsewhere"
expect "off_master: nothing changed" '[ -z "$(git -C "$work/off_master" status --porcelain)" ] && [ -z "$(git -C "$work/off_master" tag -l)" ]'

# A dirty tree is refused: the release commit must hold the version change and nothing else.
fixture dirty 0.1.0
echo stray >> "$work/dirty/Cargo.toml"
run dirty 0.2.0 1 "release: the tree is not clean"
expect "dirty: no tag was made" '[ -z "$(git -C "$work/dirty" tag -l)" ]'

# A tag that exists, locally or on origin, is refused: a version is spent once.
fixture tagged 0.1.0
git -C "$work/tagged" tag v0.2.0
run tagged 0.2.0 1 "release: the tag v0.2.0 already exists"
fixture tagged_on_origin 0.1.0
git -C "$work/tagged_on_origin-origin.git" tag v0.2.0
run tagged_on_origin 0.2.0 1 "release: the tag v0.2.0 already exists on origin"
expect "tagged_on_origin: nothing changed" '[ -z "$(git -C "$work/tagged_on_origin" status --porcelain)" ] && [ -z "$(git -C "$work/tagged_on_origin" tag -l)" ]'

# A master behind origin is refused: the tag must point at what origin will hold.
fixture behind 0.1.0
scratch="$work/behind-scratch"
git clone -q "$work/behind-origin.git" "$scratch"
git -C "$scratch" config user.name release-test
git -C "$scratch" config user.email release-test@invalid
git -C "$scratch" commit -q --allow-empty -m "a commit the releasing clone has not pulled"
git -C "$scratch" push -q origin master
run behind 0.2.0 1 "release: master is behind origin/master; pull first"

# A repository already at the version gets no commit, only the tag: the release is of what master already is.
fixture already_there 0.2.0
before=$(git -C "$work/already_there" rev-parse HEAD)
run already_there 0.2.0 0
expect "already_there: no commit was added" '[ "$(git -C "$work/already_there" rev-parse HEAD)" = "'"$before"'" ]'
expect "already_there: the tag is at the unchanged HEAD" '[ "$(git -C "$work/already_there" for-each-ref --format="%(*objectname)" refs/tags/v0.2.0)" = "'"$before"'" ]'
expect "already_there: origin holds the tag" 'git -C "$work/already_there-origin.git" rev-parse -q --verify refs/tags/v0.2.0 >/dev/null'

if [ "$failures" != 0 ]; then
    echo "release-test: $failures of $cases cases failed" >&2
    exit 1
fi
echo "release-test: $cases cases passed"
