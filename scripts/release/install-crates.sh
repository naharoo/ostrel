#!/usr/bin/env sh
# Installs the packed crates of a release into an empty project as a consumer would, from an index and from
# nowhere else: the three crates are laid out as a local registry, and the consumer's settings replace the registry
# its manifest names with that directory, so a pin the directory does not hold fails rather than resolving from
# crates.io or from the workspace. Everything else the three depend on comes from crates.io, which the three
# names are never looked up in: their dependency entries belong to the local registry. The resolution is read
# back afterwards. Reads crates.io for the third-party dependencies; sends nothing anywhere.
# Usage: scripts/release/install-crates.sh <directory of the .crate files>
set -eu

here=$(cd "$(dirname "$0")" && pwd)
case ${1:-} in
    "") echo "usage: install-crates.sh <directory of the .crate files>" >&2; exit 2 ;;
    /*) crates=$1 ;;
    *) crates=$PWD/$1 ;;
esac
version=$(sh "$here/../workspace-version.sh")
names="ostrel-gateway-proto,ostrel-sdk,ostrel-codegen"
registry_url="sparse+https://ostrel-local.invalid/"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

# The settings, `paths` overrides, vendored sources and credentials of the machine are not in scope: cargo reads
# only the cargo home made here, and downloads the third-party crates into it.
CARGO_HOME=$work/cargo-home
export CARGO_HOME
mkdir -p "$CARGO_HOME"

python3 -I "$here/crates_index.py" index "$crates" "$work/registry" --version "$version" --names "$names" || exit 1

consumer=$work/consumer
mkdir -p "$consumer/src" "$consumer/.cargo"
dependencies=$(python3 -I "$here/crates_index.py" dependencies "$crates" --version "$version" --names "$names") || exit 1
cat > "$consumer/Cargo.toml" <<MANIFEST
[package]
name = "consumer"
version = "0.0.0"
edition = "2021"

[dependencies]
$dependencies

[workspace]
MANIFEST
cat > "$consumer/src/lib.rs" <<'SOURCE'
use ostrel_codegen::parameters::MessagesPath;
use ostrel_codegen::service_generator::StubServiceGenerator;
use ostrel_gateway_proto::detail_code::SEQ_GAP;
use ostrel_gateway_proto::ostrel::gateway::v1::Item;
use ostrel_gateway_proto::ostrel::FILE_DESCRIPTOR_SET;
use ostrel_sdk::RpcCode;

pub fn touched() -> String {
    let generator = StubServiceGenerator::new(FILE_DESCRIPTOR_SET.to_vec(), MessagesPath::this_module());
    format!("{generator:?} {SEQ_GAP} {:?} {:?}", Item::default(), RpcCode::Ok)
}
SOURCE
cat > "$consumer/.cargo/config.toml" <<CONFIG
[registries.ostrel-local]
index = "$registry_url"

[source.ostrel-local]
registry = "$registry_url"
replace-with = "ostrel-local-directory"

[source.ostrel-local-directory]
local-registry = "$work/registry"
CONFIG

cd "$consumer"
if ! cargo check --quiet; then
    echo "install-crates: the consumer does not resolve and compile against the local index" >&2
    exit 1
fi
python3 -I "$here/crates_index.py" lock Cargo.lock --source "$registry_url" --names "$names" \
    --crates "$crates" --version "$version" || exit 1
# Cargo unpacks the crates of a registry under the cargo home; a pin compiled from anywhere else was swapped.
cargo metadata --format-version 1 --locked --filter-platform "$(rustc -vV | sed -n 's/^host: //p')" > "$work/metadata.json"
python3 -I "$here/crates_index.py" sources "$work/metadata.json" --root "$CARGO_HOME/registry/src" --names "$names" || exit 1
for name in $(echo "$names" | tr ',' ' '); do
    echo "install-crates: $name@=$version resolves from the local index and compiles"
done
