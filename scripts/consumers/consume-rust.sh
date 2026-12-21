#!/usr/bin/env sh
# Builds a Rust consumer from the packed crates of a release and from nowhere else, shows that it was, and has it
# make M1's first call: a caller reaching a responder through three nodes on Redis. The crates come from a local
# index that replaces the registry (the settings of the machine are not read), the resolution and the stubs are read
# back, and the exchange is judged by the harness, which does not take the consumer's word for it.
# The node is OSTREL_BIN, else the image OSTREL_IMAGE, else the released image of this version. Reads crates.io for
# the third-party dependencies and the node's image where it is not local; sends nothing anywhere.
# Usage: scripts/consumers/consume-rust.sh <directory of the .crate files> [<consumer directory>]
# OSTREL_CONSUMER_WORK names a directory to build in and keep; OSTREL_CONSUMER_EXCHANGE a built harness.
set -eu

here=$(cd "$(dirname "$0")/../release" && pwd)
consumers=$(cd "$(dirname "$0")" && pwd)
case ${1:-} in
    "") echo "usage: consume-rust.sh <directory of the .crate files> [<consumer directory>]" >&2; exit 2 ;;
    /*) crates=$1 ;;
    *) crates=$PWD/$1 ;;
esac
template=${2:-$consumers/rust}
version=$(cd "$here/../.." && sh scripts/workspace-version.sh)
names="ostrel-gateway-proto,ostrel-sdk,ostrel-codegen"
package="consumer.words.v1"

# The harness is the repository's own and is built with the machine's own settings, before the consumer's are made.
exchange=${OSTREL_CONSUMER_EXCHANGE:-}
if [ -z "$exchange" ]; then
    (cd "$here/../.." && cargo build --locked --quiet -p ostrel-e2e --bin ostrel-e2e-consumer-exchange)
    exchange=$(cd "$here/../.." && cargo metadata --format-version 1 --no-deps | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/debug/ostrel-e2e-consumer-exchange
fi

if [ -n "${OSTREL_CONSUMER_WORK:-}" ]; then
    work=$OSTREL_CONSUMER_WORK
    rm -rf "$work"
    mkdir -p "$work"
else
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT INT TERM
fi

# Cargo reads the settings of every ancestor directory of where it builds, and no flag turns that off, so a consumer
# is not built under a directory that holds any.
directory=$(cd "$work" && pwd -P)
while [ "$directory" != / ]; do
    directory=$(dirname "$directory")
    for settings in "$directory/.cargo/config.toml" "$directory/.cargo/config"; do
        if [ -e "$settings" ]; then
            echo "consume-rust: $settings would be read by the build of the consumer; build it under a directory with no cargo settings above it" >&2
            exit 1
        fi
    done
done

# Runs a command with the environment of the machine reduced to what finds the tools, the network and the consumer's
# own directories. An allowlist and not a denylist, since the next variable cargo reads would be inherited too:
# RUSTFLAGS, RUSTC, RUSTC_WRAPPER and CARGO_BUILD_RUSTFLAGS can each change what is compiled and linked.
scrubbed() (
    for name in $(env | sed -n 's/^\([A-Za-z_][A-Za-z0-9_]*\)=.*/\1/p'); do
        case $name in
            PATH | HOME | TMPDIR | LANG | LC_ALL | RUSTUP_HOME | CARGO_HOME | CARGO_TARGET_DIR | CARGO_BUILD_JOBS | CARGO_INCREMENTAL | SSL_CERT_FILE | SSL_CERT_DIR | *_proxy | *_PROXY) ;;
            *) unset "$name" ;;
        esac
    done
    "$@"
)

# shellcheck source=../release/local-registry.sh
. "$here/local-registry.sh"
local_registry_index || exit 1

# The build script is the harness's: a template that wrote its own could write its own stub.
if [ -e "$template/build.rs" ]; then
    echo "consume-rust: the template carries a build script, which only the harness writes" >&2
    exit 1
fi
consumer=$work/consumer
mkdir -p "$consumer/src"
cp "$consumers/rust-build.rs" "$consumer/build.rs"
cp "$template"/*.rs "$consumer/src/"
# The contract of this run names the run, so that only a stub generated from it can print the name.
run=$(python3 -I "$consumers/provenance.py" run-name)
python3 -I "$consumers/provenance.py" contract "$consumers/contract" "$consumer/contract" --run "$run"
pin() { printf '%s = { version = "=%s", registry = "ostrel-local"%s }\n' "$1" "$version" "${2:-}"; }
{
    while IFS= read -r line; do
        case $line in
            @DEPENDENCIES@) pin ostrel-sdk ;;
            @BUILD_DEPENDENCIES@) pin ostrel-codegen ', features = ["prost-build"]' ;;
            *) printf '%s\n' "$line" ;;
        esac
    done < "$template/Cargo.toml.in"
} > "$consumer/Cargo.toml"
local_registry_config "$consumer"

python3 -I "$consumers/provenance.py" manifest "$consumer/Cargo.toml" --names "$names" || exit 1
python3 -I "$consumers/provenance.py" tree "$consumer" || exit 1

cd "$consumer"
CARGO_TARGET_DIR=$consumer/target
export CARGO_TARGET_DIR
if ! scrubbed cargo build --quiet --message-format=json-render-diagnostics > "$work/build.json"; then
    echo "consume-rust: the consumer does not resolve and compile against the local index" >&2
    exit 1
fi
scrubbed local_registry_read_back || exit 1
out_dir=$(python3 -I "$consumers/provenance.py" out-dir "$work/build.json" --package consumer) || exit 1
python3 -I "$consumers/provenance.py" compiled "$consumer/target/debug/consumer.d" --root "$consumer" \
    --out-dir "$out_dir" --registry-src "$CARGO_HOME/registry/src" --package "$package" --version "$version" || exit 1
printf '%s\n' "$out_dir" > "$work/out-dir"
for name in $(echo "$names" | tr ',' ' '); do
    echo "consume-rust: $name@=$version resolves from the local index and compiles"
done
echo "consume-rust: the stubs of $package were written by the installed codegen into $out_dir, and are what was compiled"

"$exchange" "$consumer/target/debug/consumer" ostrel-rust "$run"
