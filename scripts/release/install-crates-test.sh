#!/usr/bin/env sh
# Tests install-crates.sh against stand-in crates that carry the names and the version of the three crates of a
# release and no third-party dependency, so that no case reaches a network: cargo runs offline, and a pin that
# fell through to crates.io would fail for being offline, not succeed. What a case proves is where each pin is
# resolved from: the local index, whose source replaces the registry the consumer's manifest names, and nowhere
# else.
# Usage: scripts/release/install-crates-test.sh
set -eu

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

failures=0
cases=0
version=0.1.0

fail() {
    echo "FAIL: $1" >&2
    failures=$((failures + 1))
}

# A stand-in crate $1 at version $2 into the directory $3, laid out as `cargo package` does: one directory
# <name>-<version> holding the normalised manifest and the sources. $4, when given, is a dependency table of the
# manifest.
stand_in() {
    name=$1
    crate_version=$2
    target=$3
    dependencies=${4:-}
    tree=$(mktemp -d "$work/tree.XXXXXX")
    mkdir -p "$tree/$name-$crate_version/src"
    printf '[package]\nname = "%s"\nversion = "%s"\nedition = "2021"\n\n[dependencies]\n%s\n' \
        "$name" "$crate_version" "$dependencies" > "$tree/$name-$crate_version/Cargo.toml"
    printf 'pub const NAME: &str = "%s";\n' "$name" > "$tree/$name-$crate_version/src/lib.rs"
    mkdir -p "$target"
    tar -czf "$target/$name-$crate_version.crate" -C "$tree" "$name-$crate_version"
    rm -rf "$tree"
}

# A directory $1 of the three stand-ins: the sdk and the codegen depend on the proto, as the real ones do.
crates_dir() {
    rm -rf "$1"
    stand_in ostrel-gateway-proto "$version" "$1"
    stand_in ostrel-sdk "$version" "$1" "ostrel-gateway-proto = \"=$version\""
    stand_in ostrel-codegen "$version" "$1" "ostrel-gateway-proto = \"=$version\""
}

# A fixture tree whose Cargo.toml is a workspace at the version, the current directory of the case, as the
# repository root is of the release.
fixture() {
    root="$work/$1"
    rm -rf "$root"
    mkdir -p "$root/scripts"
    printf '[workspace.package]\nversion = "%s"\n' "$version" > "$root/Cargo.toml"
    cp "$here/../workspace-version.sh" "$root/scripts/workspace-version.sh"
}

# Runs install-crates.sh on the directory $2 of the case $1, offline, and records the exit status in $status and
# everything it printed in $output.
run() {
    name=$1
    shift
    cases=$((cases + 1))
    status=0
    output=$(cd "$work/$name" && CARGO_NET_OFFLINE=true CARGO_HOME="$work/$name-home" TMPDIR="${case_tmpdir:-${TMPDIR:-/tmp}}" \
        sh "$here/install-crates.sh" "$@" 2>&1) || status=$?
}

check_status() {
    if [ "$status" != "$2" ]; then
        fail "$1: exit status $status, not $2; it printed: $output"
    fi
}

# The output must hold the text $2, and for a case that expects an exit it is the text the failure names.
check_names() {
    case $output in
        *"$2"*) ;;
        *) fail "$1: the output does not name \"$2\"; it printed: $output" ;;
    esac
}

check_does_not_name() {
    case $output in
        *"$2"*) fail "$1: the output names \"$2\", which it must not; it printed: $output" ;;
    esac
}

# The three crates are there: each is resolved from the local index, and compiled against.
fixture all_present
crates_dir "$work/all_present-crates"
run all_present "$work/all_present-crates"
check_status all_present 0
check_names all_present "ostrel-gateway-proto@=$version resolves from the local index"
check_names all_present "ostrel-sdk@=$version resolves from the local index"
check_names all_present "ostrel-codegen@=$version resolves from the local index"

# A pin whose .crate is not in the directory fails naming the pin, whichever of the three it is.
for missing in ostrel-gateway-proto ostrel-sdk ostrel-codegen; do
    fixture "missing_$missing"
    crates_dir "$work/missing_$missing-crates"
    rm "$work/missing_$missing-crates/$missing-$version.crate"
    run "missing_$missing" "$work/missing_$missing-crates"
    check_status "missing_$missing" 1
    check_names "missing_$missing" "$missing@=$version"
    check_does_not_name "missing_$missing" "resolves from the local index"
done

# A .crate that is not the archive its name says fails naming the pin: unreadable, then another version inside.
fixture unreadable
crates_dir "$work/unreadable-crates"
printf 'not an archive' > "$work/unreadable-crates/ostrel-sdk-$version.crate"
run unreadable "$work/unreadable-crates"
check_status unreadable 1
check_names unreadable "ostrel-sdk@=$version"

fixture another_version
crates_dir "$work/another_version-crates"
stand_in ostrel-sdk 0.9.9 "$work/another_version-scratch"
cp "$work/another_version-scratch/ostrel-sdk-0.9.9.crate" "$work/another_version-crates/ostrel-sdk-$version.crate"
run another_version "$work/another_version-crates"
check_status another_version 1
check_names another_version "ostrel-sdk@=$version"

# The index holds only the three crates: a dependency of one on a version the index does not hold fails in the
# resolution, and the failure names the local index, never crates.io, which the three names must not reach.
fixture unsatisfiable
crates_dir "$work/unsatisfiable-crates"
stand_in ostrel-sdk "$version" "$work/unsatisfiable-crates" 'ostrel-gateway-proto = "=9.9.9"'
run unsatisfiable "$work/unsatisfiable-crates"
check_status unsatisfiable 1
check_names unsatisfiable "ostrel-gateway-proto"
check_names unsatisfiable "ostrel-local"
check_does_not_name unsatisfiable "crates.io"

# A decoy ostrel-sdk 0.1.0 that must never be compiled: its source does not build.
decoy() {
    mkdir -p "$1/src"
    printf '[package]\nname = "ostrel-sdk"\nversion = "%s"\nedition = "2021"\n' "$version" > "$1/Cargo.toml"
    printf 'compile_error!("the decoy was compiled");\n' > "$1/src/lib.rs"
}

# The settings of the machine are not in scope: a `paths` override in the cargo home the caller names would swap a
# pin's sources for a directory, so the script has a cargo home of its own, and the decoy is never compiled.
fixture paths_in_cargo_home
crates_dir "$work/paths_in_cargo_home-crates"
decoy "$work/paths_in_cargo_home-decoy"
mkdir -p "$work/paths_in_cargo_home-home"
printf 'paths = ["%s"]\n' "$work/paths_in_cargo_home-decoy" > "$work/paths_in_cargo_home-home/config.toml"
run paths_in_cargo_home "$work/paths_in_cargo_home-crates"
check_status paths_in_cargo_home 0
check_names paths_in_cargo_home "ostrel-sdk@=$version resolves from the local index"
check_does_not_name paths_in_cargo_home "the decoy was compiled"

# A settings file in a directory above the one the consumer lives in cannot be left out of scope, so what was
# compiled is read back: a `paths` override there leaves the lock as it was, and the sources of the pin are not the
# crate's.
fixture paths_above
crates_dir "$work/paths_above-crates"
mkdir -p "$work/paths_above-above/.cargo" "$work/paths_above-above/tmp"
decoy "$work/paths_above-decoy"
printf '' > "$work/paths_above-decoy/src/lib.rs"
printf 'paths = ["%s"]\n' "$work/paths_above-decoy" > "$work/paths_above-above/.cargo/config.toml"
case_tmpdir="$work/paths_above-above/tmp"
run paths_above "$work/paths_above-crates"
case_tmpdir=
check_status paths_above 1
check_names paths_above "ostrel-sdk@=$version: compiled from"
check_names paths_above "not from the local index"
check_does_not_name paths_above "resolves from the local index"

# A patch in a settings file above the consumer resolves a pin from a directory instead of from the index: the
# resolution is read back, and every pin must come from the index.
fixture patched
crates_dir "$work/patched-crates"
mkdir -p "$work/patched-above/.cargo" "$work/patched-above/tmp" "$work/patched-decoy/src"
printf '[package]\nname = "ostrel-sdk"\nversion = "%s"\nedition = "2021"\n' "$version" > "$work/patched-decoy/Cargo.toml"
: > "$work/patched-decoy/src/lib.rs"
printf '[patch.ostrel-local]\nostrel-sdk = { path = "%s" }\n' "$work/patched-decoy" > "$work/patched-above/.cargo/config.toml"
case_tmpdir="$work/patched-above/tmp"
run patched "$work/patched-crates"
case_tmpdir=
check_status patched 1
check_names patched "ostrel-sdk@=$version: resolved from a path, not from the local index"
check_does_not_name patched "resolves from the local index"

# The consumer is built outside the repository: a Cargo.toml above the directory it runs in is not its workspace.
fixture outside
crates_dir "$work/outside-crates"
run outside "$work/outside-crates"
check_status outside 0
check_does_not_name outside "workspace"

# No directory is a usage error.
fixture usage
status=0
output=$(cd "$work/usage" && sh "$here/install-crates.sh" 2>&1) || status=$?
cases=$((cases + 1))
check_status usage 2
check_names usage "usage: install-crates.sh"

if [ "$failures" != 0 ]; then
    echo "install-crates-test: $failures checks failed in $cases cases" >&2
    exit 1
fi
echo "install-crates-test: $cases cases passed"
