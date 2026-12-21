#!/usr/bin/env sh
# Tests that consume-python.sh cannot pass on code the repository built, and cannot pass without a call. Each case
# is a consumer that looks like the real one and is wrong in one way; each must fail, naming that way. The
# consumer that is not wrong is `just consume-python`, which runs the same script without a mutation.
# Needs the packed wheel, a node (OSTREL_BIN or OSTREL_IMAGE) and Docker, as consume-python.sh does.
# Usage: scripts/consumers/python-test.sh <directory of the wheel and the sdist>
set -eu

here=$(cd "$(dirname "$0")" && pwd)
repository=$(cd "$here/../.." && pwd)
case ${1:-} in
    "") echo "usage: python-test.sh <directory of the wheel and the sdist>" >&2; exit 2 ;;
    /*) artefacts=$1 ;;
    *) artefacts=$PWD/$1 ;;
esac
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM
failures=0

fail() {
    echo "FAIL: $1" >&2
    failures=$((failures + 1))
}

# Replaces the one text $2 of the file $1 by $3, and says so if the file does not hold it exactly once.
replace() {
    python3 -I -c '
import sys
path, old, new = sys.argv[1:4]
text = open(path, encoding="utf-8").read()
if text.count(old) != 1:
    raise SystemExit(f"{path} holds {text.count(old)} of {old!r}, not one")
open(path, "w", encoding="utf-8").write(text.replace(old, new))
' "$1" "$2" "$3"
}

# The consumer as the release holds it, built once, so that the cases that need a stub the build wrote have one.
OSTREL_CONSUMER_WORK=$work/clean sh "$here/consume-python.sh" "$artefacts" > "$work/clean.log" 2>&1 || {
    cat "$work/clean.log" >&2
    fail "the consumer as the release holds it does not pass"
}

# The name of a run is drawn, and the name a stub gives its enum values depends on what the name begins with: the
# first character of its hex digits is a digit or a letter, and a consumer must print the name either way.
for run in RUN_0123456789ABCDEF RUN_ABCDEF0123456789; do
    if OSTREL_CONSUMER_RUN=$run sh "$here/consume-python.sh" "$artefacts" > "$work/$run.log" 2>&1; then
        echo "ok: a-run-named-$run"
    else
        sed 's/^/    /' "$work/$run.log" >&2
        fail "a-run-named-$run: the consumer does not print the name of its run"
    fi
done

# The consumer made of the template with one mutation, run against the wheel: it must fail with $2 in what it said.
refuses() {
    name=$1
    expected=$2
    consumer=$work/$name
    cp -R "$here/python" "$consumer"
    mutate "$consumer"
    if sh "$here/consume-python.sh" "$artefacts" "$consumer" > "$work/$name.log" 2>&1; then
        fail "$name: passed"
    elif ! grep -qF -- "$expected" "$work/$name.log"; then
        fail "$name: failed without saying: $expected"
        sed 's/^/    /' "$work/$name.log" >&2
    else
        echo "ok: $name refused: $expected"
    fi
}

mutate() { replace "$1/app.py" "asyncio.run(call(flags(rest)))" "pass"; }
refuses silent-consumer "the consumer made no call: its caller printed no \`reply\` line"

mutate() { cp "$work/clean/generated/consumer/words/v1/words_ostrel.py" "$1/words_ostrel.py"; }
refuses stubs-from-the-repository "words_ostrel.py: a generated stub lies in the consumer's own tree"

# A caller whose stub was generated for another run names that run, whatever its text says.
mutate() { replace "$1/app.py" "run={run_name()}" "run=RUN_UNSET"; }
refuses a-stub-of-another-run "run=RUN_UNSET"

# The second execution of the operation is the one that surfaces only once the responder is asked to end, after the
# caller has its reply: a harness that reads the responder before ending it never sees it.
mutate() { replace "$1/app.py" "            await serving.run_until(stopping)" "            await serving.run_until(stopping)
            say('handled Grüße ✓ 你好')"; }
refuses a-responder-that-handles-twice "the responder handled 2 calls, not exactly one"

# A consumer whose two sides print what the harness waits for and never reach a node: the reply and the one `handled`
# line are right, so only the record of the call in Redis shows that it did not go through the Backend.
mutate() {
    replace "$1/app.py" "asyncio.run(respond(flags(rest)))" "asyncio.run(pretend_to_respond())"
    replace "$1/app.py" "asyncio.run(call(flags(rest)))" "asyncio.run(pretend_to_call())"
    replace "$1/app.py" 'if __name__ == "__main__":' "async def pretend_to_respond():
    loop = asyncio.get_running_loop()
    stopping = loop.create_future()
    loop.add_signal_handler(signal.SIGTERM, lambda: stopping.done() or stopping.set_result(None))
    say('ready')
    say('handled Grüße ✓ 你好')
    await stopping


async def pretend_to_call():
    say(f'reply reversed=好你 ✓ eßürG sum=42 blob=7f8010ff00 by=ostrel-python run={run_name()}')


if __name__ == '__main__':"
}
refuses a-consumer-that-never-reaches-a-node "Redis holds no record of the call"

mutate() { printf 'foo @ git+https://example.invalid/foo.git\n' >> "$1/requirements.txt"; }
refuses a-direct-reference-to-a-repository "foo @ git+https://example.invalid/foo.git: a direct reference, which names where the package comes from"

mutate() { printf 'foo @ file://%s/sdks/python\n' "$repository" >> "$1/requirements.txt"; }
refuses a-direct-reference-to-a-path "a direct reference, which names where the package comes from"

# What the template asks pip to install is the template's own; ostrel is the harness's.
mutate() { printf -- '-e %s/sdks/python\n' "$repository" >> "$1/requirements.txt"; }
refuses an-editable-requirement "an editable install; the harness installs ostrel from the staged artefacts"

mutate() { printf 'ostrel @ file://%s/sdks/python\n' "$repository" >> "$1/requirements.txt"; }
refuses a-path-requirement-for-ostrel "a requirement for ostrel; the harness installs it from the staged artefacts"

mutate() { printf 'ostrel==0.1.0\n' >> "$1/requirements.txt"; }
refuses a-requirement-for-ostrel-by-version "a requirement for ostrel; the harness installs it from the staged artefacts"

mutate() { printf 'git+https://example.invalid/ostrel.git#subdirectory=sdks/python\n' >> "$1/requirements.txt"; }
refuses a-version-control-requirement "a version control requirement"

mutate() { printf '%s/sdks/python\n' "$repository" >> "$1/requirements.txt"; }
refuses a-requirement-that-is-a-path "a path requirement"

mutate() { printf -- '--find-links %s\n' "$repository" >> "$1/requirements.txt"; }
refuses an-option-that-moves-where-packages-come-from "an option that changes where packages come from"

# What the interpreter imported is what counts: the repository's source reaches it by the consumer's own sys.path
# entry, or by an entry the consumer removes again after importing from it.
mutate() { replace "$1/app.py" "import sys
" "import sys

sys.path.insert(0, '$repository/sdks/python/src')
"; }
refuses a-sys-path-entry-of-the-consumer "sys.path holds $repository/sdks/python/src, which is outside the environment of the consumer"

mutate() { replace "$1/app.py" "import sys
" "import sys

sys.path.insert(0, '$repository/sdks/python/src')
import ostrel

sys.path.remove('$repository/sdks/python/src')
"; }
refuses a-module-imported-from-the-repository "ostrel is imported from $repository/sdks/python/src/ostrel/__init__.py, outside the environment of the consumer"

# A path written from the environment's own prefix by `..` is the repository all the same, and so is a link inside the
# environment that leads there: the interpreter keeps the path as written, so only where it leads says what it is.
mutate() { replace "$1/app.py" "import sys
" "import os
import sys

sys.path.insert(0, os.path.join(sys.prefix, os.path.relpath('$repository/sdks/python/src', sys.prefix)))
"; }
refuses a-sys-path-entry-written-from-the-prefix-by-dot-dot "/sdks/python/src, which is outside the environment of the consumer"

mutate() { replace "$1/app.py" "import sys
" "import os
import sys

os.symlink('$repository/sdks/python/src', sys.prefix + '/linked')
sys.path.insert(0, sys.prefix + '/linked')
"; }
refuses a-sys-path-entry-that-is-a-link-in-the-environment "/linked, which is outside the environment of the consumer"

# Only the commands that make the call are where a consumer can hide the repository: each is judged on its own.
mutate() { replace "$1/app.py" "async def call(read):
" "async def call(read):
    sys.path.insert(0, '$repository/sdks/python/src')
"; }
refuses a-sys-path-entry-added-by-call-alone "call: sys.path holds $repository/sdks/python/src, which is outside the environment of the consumer"

mutate() { replace "$1/app.py" "async def respond(read):
" "async def respond(read):
    sys.path.insert(0, '$repository/sdks/python/src')
"; }
refuses a-sys-path-entry-added-by-respond-alone "respond: sys.path holds $repository/sdks/python/src, which is outside the environment of the consumer"

# The correct install names its artefacts however the machine does: with a space and a `..` in the path, which pip
# writes percent-encoded and without the `..`, and through a link, which pip keeps. Refusing any of them is wrong.
mkdir -p "$work/an artefact directory/elsewhere"
cp -R "$artefacts" "$work/an artefact directory/wheels"
ln -s "$work/an artefact directory/wheels" "$work/wheels-by-link"
if (cd "$work" && sh "$here/consume-python.sh" "an artefact directory/elsewhere/../wheels" > "$work/dot-dot.log" 2>&1); then
    echo "ok: artefacts-named-with-a-space-and-a-dot-dot passed"
else
    sed 's/^/    /' "$work/dot-dot.log" >&2
    fail "artefacts-named-with-a-space-and-a-dot-dot: the correct install was refused"
fi
if sh "$here/consume-python.sh" "$work/wheels-by-link" > "$work/link.log" 2>&1; then
    echo "ok: artefacts-named-through-a-link passed"
else
    sed 's/^/    /' "$work/link.log" >&2
    fail "artefacts-named-through-a-link: the correct install was refused"
fi

# The generator is the binary of the released image: a binary the repository built is refused for that step.
mutate() { :; }
if OSTREL_BIN=/bin/true sh "$here/consume-python.sh" "$artefacts" > "$work/binary.log" 2>&1; then
    fail "a-generator-the-repository-built: passed"
elif grep -qF -- "is not the released artefact: a stub generator is taken from an image" "$work/binary.log"; then
    echo "ok: a-generator-the-repository-built refused"
else
    fail "a-generator-the-repository-built: failed without saying so"
    sed 's/^/    /' "$work/binary.log" >&2
fi

if PYTHONPATH=$repository/sdks/python/src sh "$here/consume-python.sh" "$artefacts" > "$work/pythonpath.log" 2>&1; then
    fail "a-pythonpath-of-the-machine: passed"
elif grep -qF -- "PYTHONPATH is set" "$work/pythonpath.log"; then
    echo "ok: a-pythonpath-of-the-machine refused"
else
    fail "a-pythonpath-of-the-machine: failed without saying so"
    sed 's/^/    /' "$work/pythonpath.log" >&2
fi

# Nothing to install is a consumer that does not resolve, and says so.
mkdir "$work/no-wheel"
if sh "$here/consume-python.sh" "$work/no-wheel" > "$work/no-wheel.log" 2>&1; then
    fail "a-directory-without-the-wheel: passed"
elif grep -qF -- "the consumer does not resolve against the wheel of the release" "$work/no-wheel.log"; then
    echo "ok: a-directory-without-the-wheel refused"
else
    fail "a-directory-without-the-wheel: failed without saying so"
    sed 's/^/    /' "$work/no-wheel.log" >&2
fi

# The settings of the machine are not the consumer's: pip options in the environment must not reach the install.
if PIP_NO_INDEX=1 PIP_FIND_LINKS=/nonexistent PIP_INDEX_URL=http://127.0.0.1:9/ \
    sh "$here/consume-python.sh" "$artefacts" > "$work/environment.log" 2>&1; then
    echo "ok: a-machine-whose-environment-sets-pip-options built the consumer without reading them"
else
    cat "$work/environment.log" >&2
    fail "a-machine-whose-environment-sets-pip-options: its options reached the install"
fi

[ "$failures" -eq 0 ] || exit 1
echo "python-test: every case of a consumer that cannot count was refused"
