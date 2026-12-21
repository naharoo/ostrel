#!/usr/bin/env sh
# Builds a TypeScript consumer from the packed tarball of a release and from nowhere else, shows that it was, and has it
# make M1's first call: a caller reaching a responder through three nodes on Redis. The stubs are written by the
# generator of the released image (the SDK ships none), the SDK is installed from a tarball of the artefact directory,
# the consumer is compiled by the compiler npm installed, and the exchange is judged by the harness, which does not
# take the consumer's word for it. What Node loaded is read back from inside every command the consumer ran.
# The nodes are OSTREL_BIN, else the image OSTREL_IMAGE, else the released image of this version; the generator is
# the image's binary only, and a binary named by OSTREL_BIN is refused for it.
# Reads npm for the third-party dependencies and the node's image where it is not local; sends nothing anywhere.
# Usage: scripts/consumers/consume-ts.sh <directory of the tarballs> [<consumer directory>]
# OSTREL_CONSUMER_WORK names a directory to build in and keep; OSTREL_CONSUMER_EXCHANGE a built harness;
# OSTREL_CONSUMER_RUN the name of the run (RUN_ and sixteen hex digits), which is drawn when it is not named.
set -eu

here=$(cd "$(dirname "$0")/../release" && pwd)
consumers=$(cd "$(dirname "$0")" && pwd)
case ${1:-} in
    "") echo "usage: consume-ts.sh <directory of the tarballs> [<consumer directory>]" >&2; exit 2 ;;
    /*) artefacts=$1 ;;
    *) artefacts=$PWD/$1 ;;
esac
template=${2:-$consumers/typescript}
version=$(cd "$here/../.." && sh scripts/workspace-version.sh)
package="consumer.words.v1"
sdk="@naharoo/ostrel-sdk"
tarball=naharoo-ostrel-sdk-$version.tgz
stub_path="generated/consumer/words/v1/words_ostrel.ts"
required="node_modules/$sdk,dist/generated/consumer/words/v1/words_ostrel.js"

# shellcheck source=environment.sh
. "$consumers/environment.sh"

# Node reads these from the machine and the consumer cannot tell: a machine that names one is refused, so that nobody
# believes it was ignored.
for name in NODE_PATH NODE_OPTIONS; do
    value=$(printenv "$name" || true)
    if [ -n "$value" ]; then
        echo "consume-ts: $name is set ($value): the consumer is built and run without it; unset it" >&2
        exit 1
    fi
done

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
work=$(cd "$work" && pwd -P)

consumer=$work/consumer
mkdir -p "$consumer"
cp -R "$template"/. "$consumer/"
# The contract of this run names the run, so that only a stub generated from it can print the name.
run=${OSTREL_CONSUMER_RUN:-$(python3 -I "$consumers/provenance.py" run-name)}
python3 -I "$consumers/provenance.py" contract "$consumers/contract" "$consumer/contract" --run "$run"

python3 -I "$consumers/provenance.py" ancestors "$consumer" || exit 1
python3 -I "$consumers/provenance.py" ts-tree "$consumer" || exit 1
python3 -I "$consumers/provenance.py" tree "$consumer" || exit 1
python3 -I "$consumers/provenance.py" ts-package "$consumer/package.json" --consumer "$consumer" --artefacts "$artefacts" || exit 1
python3 -I "$consumers/provenance.py" ts-config "$consumer/tsconfig.json" || exit 1

# The settings of the machine and of the user are not the consumer's: npm reads an empty configuration.
: > "$work/npmrc-user"
: > "$work/npmrc-global"
if ! (cd "$consumer" && scrubbed npm install --userconfig "$work/npmrc-user" --globalconfig "$work/npmrc-global" --no-audit --no-fund \
    --no-update-notifier --ignore-scripts --save "$artefacts/$tarball" > "$work/npm.log" 2>&1); then
    cat "$work/npm.log" >&2
    echo "consume-ts: the consumer does not install from the tarballs of the release" >&2
    exit 1
fi
python3 -I "$consumers/provenance.py" ts-package "$consumer/package.json" --consumer "$consumer" --artefacts "$artefacts" || exit 1
python3 -I "$consumers/provenance.py" ts-install "$consumer" --version "$version" --artefacts "$artefacts" --names "$sdk" || exit 1

# The stub generator is the binary of the released image, linked under the name protoc looks for; the messages are
# written by the official generator of protobuf-es that the consumer installed.
binary=$("$exchange" generator "$work/generator") || exit 1
mkdir -p "$work/plugins" "$consumer/generated"
ln -s "$binary" "$work/plugins/protoc-gen-ostrel"
protoc "-I$consumer/contract" "--plugin=protoc-gen-ostrel=$work/plugins/protoc-gen-ostrel" \
    "--plugin=protoc-gen-es=$consumer/node_modules/.bin/protoc-gen-es" \
    "--es_out=$consumer/generated" "--es_opt=target=ts,import_extension=js" "--ostrel_out=lang=ts:$consumer/generated" \
    "$consumer/contract/consumer/words/v1/words.proto"
python3 -I "$consumers/provenance.py" ts-stub "$consumer/$stub_path" --version "$version" || exit 1

# What the compiler read, read back from the compiler and not from the configuration that was meant to say it.
if ! (cd "$consumer" && scrubbed node node_modules/typescript/bin/tsc -p tsconfig.json --listFiles > "$work/tsc.out" 2>&1); then
    cat "$work/tsc.out" >&2
    echo "consume-ts: the consumer does not compile against what it was built from" >&2
    exit 1
fi
python3 -I "$consumers/provenance.py" tsc-files "$work/tsc.out" --consumer "$consumer" --require "$sdk" || exit 1

# The program the harness runs: Node, without the settings of the machine, with the probe that writes down what it
# loaded, whichever command it runs.
mkdir "$work/probe"
cat > "$work/run" <<LAUNCHER
#!/bin/sh
exec env -u NODE_PATH -u NODE_OPTIONS OSTREL_PROBE_DIR="$work/probe" node --import "$consumers/ts_probe.mjs" "$consumer/dist/src/app.js" "\$@"
LAUNCHER
chmod +x "$work/run"

# `describe` runs here and loads what every command loads at import, so that the consumer that imports from the wrong
# place is refused before any node is started; the commands the exchange runs are judged after it.
if ! scrubbed "$work/run" describe "$work/probe.descriptor"; then
    echo "consume-ts: the consumer does not run" >&2
    exit 1
fi
python3 -I "$consumers/provenance.py" ts-resolution "$work/probe" --consumer "$consumer" --commands describe --require "$required" || exit 1
echo "consume-ts: ostrel@$version is installed from the tarball and the stubs of $package were written by the generator of the image"

"$exchange" "$work/run" ostrel-ts "$run" || exit 1
python3 -I "$consumers/provenance.py" ts-resolution "$work/probe" --consumer "$consumer" --commands describe,respond,call --require "$required" || exit 1
echo "consume-ts: every command the consumer ran loaded only what it was built from"
