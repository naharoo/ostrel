#!/usr/bin/env sh
# Builds a Python consumer from the packed wheel of a release and from nowhere else, shows that it was, and has it
# make M1's first call: a caller reaching a responder through three nodes on Redis. The stubs are written by the
# generator of the released image (the SDK ships none), the wheel is installed from a file of the artefact directory,
# and the exchange is judged by the harness, which does not take the consumer's word for it.
# The nodes are OSTREL_BIN, else the image OSTREL_IMAGE, else the released image of this version; the generator is
# the image's binary only, and a binary named by OSTREL_BIN is refused for it.
# Reads PyPI for the third-party dependencies and the node's image where it is not local; sends nothing anywhere.
# Usage: scripts/consumers/consume-python.sh <directory of the wheel and the sdist> [<consumer directory>]
# OSTREL_CONSUMER_WORK names a directory to build in and keep; OSTREL_CONSUMER_EXCHANGE a built harness;
# OSTREL_CONSUMER_RUN the name of the run (RUN_ and sixteen hex digits), which is drawn when it is not named.
set -eu

here=$(cd "$(dirname "$0")/../release" && pwd)
consumers=$(cd "$(dirname "$0")" && pwd)
case ${1:-} in
    "") echo "usage: consume-python.sh <directory of the wheel and the sdist> [<consumer directory>]" >&2; exit 2 ;;
    /*) artefacts=$1 ;;
    *) artefacts=$PWD/$1 ;;
esac
template=${2:-$consumers/python}
version=$(cd "$here/../.." && sh scripts/workspace-version.sh)
package="consumer.words.v1"
stub_path="consumer/words/v1/words_ostrel.py"

# shellcheck source=environment.sh
. "$consumers/environment.sh"

# The interpreters of the consumer ignore the settings of the machine, so a path named here would be silently dropped:
# a machine that names one is refused, so that nobody believes it was read.
for name in PYTHONPATH PYTHONHOME; do
    value=$(printenv "$name" || true)
    if [ -n "$value" ]; then
        echo "consume-python: $name is set ($value): the consumer is built and run without it; unset it" >&2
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

consumer=$work/consumer
venv=$work/venv
mkdir -p "$consumer"
cp -R "$template"/. "$consumer/"
# The contract of this run names the run, so that only a stub generated from it can print the name.
run=${OSTREL_CONSUMER_RUN:-$(python3 -I "$consumers/provenance.py" run-name)}
python3 -I "$consumers/provenance.py" contract "$consumers/contract" "$consumer/contract" --run "$run"

python3 -I "$consumers/provenance.py" requirements "$consumer/requirements.txt" || exit 1
python3 -I "$consumers/provenance.py" tree "$consumer" || exit 1

scrubbed python3 -m venv "$venv"
wheel=$artefacts/ostrel-$version-py3-none-any.whl
if ! scrubbed "$venv/bin/python" -I -m pip install --isolated --disable-pip-version-check --quiet "$wheel" -r "$consumer/requirements.txt"; then
    echo "consume-python: the consumer does not resolve against the wheel of the release" >&2
    exit 1
fi

# The stub generator is the binary of the released image, linked under the name protoc looks for.
binary=$("$exchange" generator "$work/generator") || exit 1
mkdir -p "$work/plugins" "$work/generated"
ln -s "$binary" "$work/plugins/protoc-gen-ostrel"
protoc "-I$consumer/contract" "--plugin=protoc-gen-ostrel=$work/plugins/protoc-gen-ostrel" \
    "--python_out=$work/generated" "--pyi_out=$work/generated" "--ostrel_out=lang=python:$work/generated" \
    "$consumer/contract/consumer/words/v1/words.proto"
purelib=$("$venv/bin/python" -I -c 'import sysconfig; print(sysconfig.get_paths()["purelib"])')
cp -R "$work/generated/consumer" "$purelib/"
python3 -I "$consumers/provenance.py" python-stub "$purelib/$stub_path" --version "$version" || exit 1

# The program the harness runs: the interpreter of the environment, isolated from the machine's settings, under the
# probe that writes down what the interpreter imported and where ostrel was installed from, whichever command it runs.
mkdir "$work/probe"
cat > "$work/run" <<LAUNCHER
#!/bin/sh
exec env OSTREL_PROBE_DIR="$work/probe" "$venv/bin/python" -I "$consumers/python_probe.py" "$consumer/app.py" "\$@"
LAUNCHER
chmod +x "$work/run"
judge() {
    python3 -I "$consumers/provenance.py" python-resolution "$work/probe" --version "$version" --artefacts "$artefacts" \
        --commands "$1" --require "ostrel,$package.words_ostrel"
}

# `describe` runs here and imports what every command imports, so that the consumer that imports from the wrong place
# is refused before any node is started; the commands the exchange runs are judged after it.
if ! scrubbed "$work/run" describe "$work/probe.descriptor"; then
    echo "consume-python: the consumer does not run" >&2
    exit 1
fi
judge describe || exit 1
printf '%s\n' "$purelib/$stub_path" > "$work/stub-path"
echo "consume-python: ostrel@$version is installed from the wheel and the stubs of $package were written by the generator of the image"

"$exchange" "$work/run" ostrel-python "$run" || exit 1
judge describe,respond,call || exit 1
echo "consume-python: every command the consumer ran imported only what it was built from"
