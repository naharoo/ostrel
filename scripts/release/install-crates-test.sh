#!/usr/bin/env sh
# Tests install-crates.sh against stand-in crates that carry the names and the version of the three crates of a
# release and no third-party dependency, so that no case reaches a network: cargo runs offline, and a pin that
# fell through to crates.io would fail for being offline, not succeed. What a case proves is where each pin is
# resolved from: the local index, whose source replaces the registry the consumer's manifest names, and nowhere
# else.
# Usage: scripts/release/install-crates-test.sh
set -eu

# On macOS, bsdtar packs AppleDouble `._*` entries beside each file unless told not to, and cargo refuses a
# .crate holding a file outside the crate's own directory. GNU tar ignores the variable.
COPYFILE_DISABLE=1
export COPYFILE_DISABLE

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
# <name>-<version> holding the normalised manifest and the sources. $4 is what follows `[package]` in the manifest,
# $5 the source of the library and $6, when given, a build script.
pack() {
    name=$1
    crate_version=$2
    target=$3
    tree=$(mktemp -d "$work/tree.XXXXXX")
    mkdir -p "$tree/$name-$crate_version/src"
    printf '[package]\nname = "%s"\nversion = "%s"\nedition = "2021"\n%s\n' \
        "$name" "$crate_version" "$4" > "$tree/$name-$crate_version/Cargo.toml"
    printf '%s\n' "$5" > "$tree/$name-$crate_version/src/lib.rs"
    if [ -n "${6:-}" ]; then
        printf '%s\n' "$6" > "$tree/$name-$crate_version/build.rs"
    fi
    mkdir -p "$target"
    tar -czf "$target/$name-$crate_version.crate" -C "$tree" "$name-$crate_version"
    rm -rf "$tree"
}

# The three stand-ins carry the items the consumer touches and the shapes of manifest the real crates use, so that
# the writer of the index meets cargo with each of them: a library of generated code written by a build script, a
# `links` key, a build dependency, a dependency of a target, an optional dependency renamed, with another crate's
# defaults off and a feature of it on, and enabled by a `dep:` feature, and features that gate a module.
proto_manifest='links = "ostrel_stand_in"

[features]
default = []
wire = []

[dependencies]'
proto_lib='pub mod detail_code {
    pub const SEQ_GAP: &str = "SEQ_GAP";
}
pub mod ostrel {
    pub const FILE_DESCRIPTOR_SET: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ostrel.fds.bin"));
    pub mod gateway {
        pub mod v1 {
            include!(concat!(env!("OUT_DIR"), "/ostrel.gateway.v1.rs"));
        }
    }
}'
proto_build='fn main() {
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(out.join("ostrel.fds.bin"), b"set").unwrap();
    std::fs::write(out.join("ostrel.gateway.v1.rs"), "#[derive(Debug, Default)] pub struct Item { pub seq: u64 }").unwrap();
}'
codegen_manifest='
[features]
extra = []
prost-build = ["dep:prost-build"]

[dependencies]
prost-build = { package = "ostrel-gateway-proto", version = "=0.1.0", default-features = false, features = ["wire"], optional = true }'
# A case puts text into the module the feature `prost-build` gates, or into the library beside it, through
# service_generator_extra and codegen_extra.
service_generator_extra=''
codegen_extra=''
codegen_lib() {
    cat <<LIB
pub mod parameters {
    #[derive(Debug)]
    pub struct MessagesPath;
    impl MessagesPath {
        pub fn this_module() -> Self {
            Self
        }
    }
}
#[cfg(feature = "prost-build")]
pub mod service_generator {
    $service_generator_extra
}
$codegen_extra
LIB
}
stub_service_generator='#[derive(Debug)]
    pub struct StubServiceGenerator(pub Vec<u8>);
    impl StubServiceGenerator {
        pub fn new(set: Vec<u8>, _messages: crate::parameters::MessagesPath) -> Self {
            Self(set)
        }
    }'
service_generator_extra=$stub_service_generator
sdk_manifest='build = "build.rs"

[features]
test-hooks = []

[dependencies]
ostrel-gateway-proto = "=0.1.0"

[target.'"'"'cfg(unix)'"'"'.dependencies]
ostrel-codegen = "=0.1.0"

[build-dependencies]
ostrel-gateway-proto = "=0.1.0"'
sdk_lib='#[derive(Debug, Clone, Copy)]
pub enum RpcCode {
    Ok,
}'
sdk_build='fn main() {}'

# A directory $1 of the three stand-ins, each of which a case may replace: a case sets proto_lib, codegen_lib,
# sdk_lib, service_generator_extra or codegen_extra before calling and restores them after.
crates_dir() {
    rm -rf "$1"
    pack ostrel-gateway-proto "$version" "$1" "$proto_manifest" "$proto_lib" "$proto_build"
    pack ostrel-sdk "$version" "$1" "$sdk_manifest" "$sdk_lib" "$sdk_build"
    pack ostrel-codegen "$version" "$1" "$codegen_manifest" "$(codegen_lib)"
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
    check_names "missing_$missing" "$missing@=$version: $missing-$version.crate is not in $work/missing_$missing-crates"
    check_does_not_name "missing_$missing" "resolves from the local index"
done

# A .crate that is not the archive its name says fails naming the pin: unreadable, then another version inside.
fixture unreadable
crates_dir "$work/unreadable-crates"
printf 'not an archive' > "$work/unreadable-crates/ostrel-sdk-$version.crate"
run unreadable "$work/unreadable-crates"
check_status unreadable 1
check_names unreadable "ostrel-sdk@=$version: ostrel-sdk-$version.crate cannot be read as a crate ("

fixture another_version
crates_dir "$work/another_version-crates"
pack ostrel-sdk 0.9.9 "$work/another_version-scratch" "$sdk_manifest" "$sdk_lib" "$sdk_build"
cp "$work/another_version-scratch/ostrel-sdk-0.9.9.crate" "$work/another_version-crates/ostrel-sdk-$version.crate"
run another_version "$work/another_version-crates"
check_status another_version 1
check_names another_version "ostrel-sdk@=$version: ostrel-sdk-$version.crate holds no ostrel-sdk-$version/Cargo.toml"
check_does_not_name another_version "resolves from the local index"

# A crate whose folder says the version and whose manifest says another is refused by what it holds.
fixture manifest_of_another_version
crates_dir "$work/manifest_of_another_version-crates"
pack ostrel-sdk 0.9.9 "$work/manifest_of_another_version-scratch" "$sdk_manifest" "$sdk_lib" "$sdk_build"
mkdir "$work/manifest_of_another_version-unpacked"
tar -xzf "$work/manifest_of_another_version-scratch/ostrel-sdk-0.9.9.crate" -C "$work/manifest_of_another_version-unpacked"
mv "$work/manifest_of_another_version-unpacked/ostrel-sdk-0.9.9" "$work/manifest_of_another_version-unpacked/ostrel-sdk-$version"
tar -czf "$work/manifest_of_another_version-crates/ostrel-sdk-$version.crate" \
    -C "$work/manifest_of_another_version-unpacked" "ostrel-sdk-$version"
run manifest_of_another_version "$work/manifest_of_another_version-crates"
check_status manifest_of_another_version 1
check_names manifest_of_another_version "ostrel-sdk@=$version: ostrel-sdk-$version.crate holds ostrel-sdk 0.9.9, not ostrel-sdk $version"
check_does_not_name manifest_of_another_version "resolves from the local index"

# The index holds only the three crates: a dependency of one on a version the index does not hold fails in the
# resolution, and the failure names the local index, never crates.io, which the three names must not reach.
fixture unsatisfiable
crates_dir "$work/unsatisfiable-crates"
pack ostrel-sdk "$version" "$work/unsatisfiable-crates" '[dependencies]
ostrel-gateway-proto = "=9.9.9"' "$sdk_lib"
run unsatisfiable "$work/unsatisfiable-crates"
check_status unsatisfiable 1
check_names unsatisfiable "ostrel-gateway-proto"
check_names unsatisfiable "ostrel-local"
check_does_not_name unsatisfiable "crates.io"

# A decoy ostrel-sdk 0.1.0 with what the consumer uses of it, written to $1 with the library source $2.
decoy() {
    mkdir -p "$1/src"
    printf '[package]\nname = "ostrel-sdk"\nversion = "%s"\nedition = "2021"\n\n[features]\ntest-hooks = []\n' \
        "$version" > "$1/Cargo.toml"
    printf '%s\n' "$2" > "$1/src/lib.rs"
}
decoy_lib='#[derive(Debug, Clone, Copy)]
pub enum RpcCode {
    Ok,
}'

# The settings of the machine are not in scope: a `paths` override in the cargo home the caller names would swap a
# pin's sources for a directory, so the script has a cargo home of its own, and the decoy is never compiled.
fixture paths_in_cargo_home
crates_dir "$work/paths_in_cargo_home-crates"
decoy "$work/paths_in_cargo_home-decoy" 'compile_error!("the decoy was compiled");'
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
decoy "$work/paths_above-decoy" "$decoy_lib"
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
mkdir -p "$work/patched-above/.cargo" "$work/patched-above/tmp"
decoy "$work/patched-decoy" "$decoy_lib"
printf '[patch.ostrel-local]\nostrel-sdk = { path = "%s" }\n' "$work/patched-decoy" > "$work/patched-above/.cargo/config.toml"
case_tmpdir="$work/patched-above/tmp"
run patched "$work/patched-crates"
case_tmpdir=
check_status patched 1
check_names patched "ostrel-sdk@=$version: resolved from a path, not from the local index"
check_does_not_name patched "resolves from the local index"

# The consumer lives under a directory whose Cargo.toml is a workspace: it is not a member of it, so it must say so.
fixture inside_a_workspace
crates_dir "$work/inside_a_workspace-crates"
mkdir -p "$work/inside_a_workspace-above/tmp"
printf '[workspace]\nmembers = []\n' > "$work/inside_a_workspace-above/Cargo.toml"
case_tmpdir="$work/inside_a_workspace-above/tmp"
run inside_a_workspace "$work/inside_a_workspace-crates"
case_tmpdir=
check_status inside_a_workspace 0
check_names inside_a_workspace "ostrel-sdk@=$version resolves from the local index"
check_does_not_name inside_a_workspace "workspace"

# The consumer compiles what a consumer uses of each crate, and touches an item of each. A case that breaks one
# item, or one module, of one stand-in fails naming it: with nothing referenced, the three would compile as
# empty crates.
expect_compile_failure() {
    case_name=$1
    named=$2
    crates_dir "$work/$case_name-crates"
    fixture "$case_name"
    run "$case_name" "$work/$case_name-crates"
    check_status "$case_name" 1
    check_names "$case_name" "the consumer does not resolve and compile"
    check_names "$case_name" "$named"
    check_does_not_name "$case_name" "resolves from the local index"
}

# The module of a feature of the codegen is compiled, with a broken module inside it...
service_generator_extra='compile_error!("the service generator was compiled");'
expect_compile_failure service_generator_compiled "the service generator was compiled"
service_generator_extra=$stub_service_generator

# ... and so is every other feature of every crate, not only the one a consumer's build script turns on.
codegen_extra='#[cfg(feature = "extra")]
compile_error!("the extra feature was compiled");'
expect_compile_failure every_codegen_feature_compiled "the extra feature was compiled"
codegen_extra=''
sdk_lib_default=$sdk_lib
sdk_lib='#[cfg(feature = "test-hooks")]
compile_error!("the test hooks were compiled");
'"$sdk_lib_default"
expect_compile_failure every_sdk_feature_compiled "the test hooks were compiled"
sdk_lib=$sdk_lib_default

# Each item the consumer touches is needed: one missing from its crate fails, named.
service_generator_extra=''
expect_compile_failure codegen_without_stub_service_generator "StubServiceGenerator"
service_generator_extra=$stub_service_generator
sdk_lib='pub enum Other {}'
expect_compile_failure sdk_without_rpc_code "RpcCode"
sdk_lib=$sdk_lib_default
proto_lib_default=$proto_lib
proto_lib=$(printf '%s' "$proto_lib_default" | sed 's/pub const SEQ_GAP: &str = "SEQ_GAP";//')
expect_compile_failure proto_without_seq_gap "SEQ_GAP"
proto_lib=$(printf '%s' "$proto_lib_default" | sed 's|include!(concat!(env!("OUT_DIR"), "/ostrel.gateway.v1.rs"));||')
expect_compile_failure proto_without_generated_item "Item"
proto_lib=$(printf '%s' "$proto_lib_default" | sed 's|pub const FILE_DESCRIPTOR_SET.*||')
expect_compile_failure proto_without_descriptor_set "FILE_DESCRIPTOR_SET"
proto_lib=$proto_lib_default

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
