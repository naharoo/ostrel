#!/usr/bin/env sh
# Tests that consume-ts.sh cannot pass on code the repository built, and cannot pass without a call. Each case
# is a consumer that looks like the real one and is wrong in one way; each must fail, naming that way. The
# consumer that is not wrong is `just consume-ts`, which runs the same script without a mutation.
# Needs the packed tarballs, a node (OSTREL_BIN or OSTREL_IMAGE) and Docker, as consume-ts.sh does.
# Usage: scripts/consumers/ts-test.sh <directory of the tarballs>
set -eu

here=$(cd "$(dirname "$0")" && pwd)
repository=$(cd "$here/../.." && pwd)
case ${1:-} in
    "") echo "usage: ts-test.sh <directory of the tarballs>" >&2; exit 2 ;;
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
OSTREL_CONSUMER_WORK=$work/clean sh "$here/consume-ts.sh" "$artefacts" > "$work/clean.log" 2>&1 || {
    cat "$work/clean.log" >&2
    fail "the consumer as the release holds it does not pass"
}

# The name of a run is drawn, and the name a stub gives its enum values depends on what the name begins with: the
# first character of its hex digits is a digit or a letter, and a consumer must print the name either way.
for run in RUN_0123456789ABCDEF RUN_ABCDEF0123456789; do
    if OSTREL_CONSUMER_RUN=$run sh "$here/consume-ts.sh" "$artefacts" > "$work/$run.log" 2>&1; then
        echo "ok: a-run-named-$run"
    else
        sed 's/^/    /' "$work/$run.log" >&2
        fail "a-run-named-$run: the consumer does not print the name of its run"
    fi
done

# The consumer made of the template with one mutation, run against the tarballs: it must fail with $2 in what it said.
refuses() {
    name=$1
    expected=$2
    consumer=$work/$name
    cp -R "$here/typescript" "$consumer"
    mutate "$consumer"
    if sh "$here/consume-ts.sh" "$artefacts" "$consumer" > "$work/$name.log" 2>&1; then
        fail "$name: passed"
    elif ! grep -qF -- "$expected" "$work/$name.log"; then
        fail "$name: failed without saying: $expected"
        sed 's/^/    /' "$work/$name.log" >&2
    else
        echo "ok: $name refused: $expected"
    fi
}

# What a consumer must do: call. One that reaches the end of its caller without a call prints no reply.
mutate() { replace "$1/src/app.ts" "return call(flags(rest));" "return Promise.resolve();"; }
refuses silent-consumer "the consumer made no call: its caller printed no \`reply\` line"

mutate() { cp "$work/clean/consumer/generated/consumer/words/v1/words_ostrel.ts" "$1/src/words_ostrel.ts"; }
refuses stubs-from-the-repository "words_ostrel.ts: a generated stub lies in the consumer's own tree"

# A caller whose stub was generated for another run names that run, whatever its text says.
# shellcheck disable=SC2016 # TypeScript template text searched for verbatim: ${runName()} is the source's own, not a shell expansion.
mutate() { replace "$1/src/app.ts" 'run=${runName()}' "run=RUN_UNSET"; }
refuses a-stub-of-another-run "run=RUN_UNSET"

# The second execution of the operation is the one that surfaces only once the responder is asked to end, after the
# caller has its reply: a harness that reads the responder before ending it never sees it.
mutate() { replace "$1/src/app.ts" "  await serving.runUntil(stopping.signal);" "  await serving.runUntil(stopping.signal);
  say('handled Grüße ✓ 你好');"; }
refuses a-responder-that-handles-twice "the responder handled 2 calls, not exactly one"

# A consumer whose two sides print what the harness waits for and never reach a node: the reply and the one `handled`
# line are right, so only the record of the call in Redis shows that it did not go through the Backend.
mutate() {
    replace "$1/src/app.ts" "return respond(flags(rest));" "return pretendToRespond();"
    replace "$1/src/app.ts" "return call(flags(rest));" "return pretendToCall();"
    replace "$1/src/app.ts" "async function main(" "function pretendToRespond(): Promise<void> {
  say('ready');
  say('handled Grüße ✓ 你好');
  return new Promise((resolve) => {
    process.on('SIGTERM', () => {
      resolve();
    });
  });
}

function pretendToCall(): Promise<void> {
  say(\`reply reversed=好你 ✓ eßürG sum=42 blob=7f8010ff00 by=ostrel-ts run=\${runName()}\`);
  return Promise.resolve();
}

async function main("; }
refuses a-consumer-that-never-reaches-a-node "Redis holds no record of the call"

# What npm is asked to install is the template's own, third-party ones; ostrel is the harness's, from the tarballs.
sdk='@naharoo/ostrel-sdk'
tarball=$(cd "$artefacts" 2>/dev/null && ls naharoo-ostrel-sdk-*.tgz 2>/dev/null || echo naharoo-ostrel-sdk-0.1.0.tgz)
set_dependency() {
    python3 -I -c '
import json, sys
path, name, spec = sys.argv[1:4]
manifest = json.load(open(path, encoding="utf-8"))
manifest["dependencies"][name] = spec
json.dump(manifest, open(path, "w", encoding="utf-8"), indent=2)
' "$1/package.json" "$2" "$3"
}
set_section() {
    python3 -I -c '
import json, sys
path, section, value = sys.argv[1:4]
manifest = json.load(open(path, encoding="utf-8"))
manifest[section] = json.loads(value)
json.dump(manifest, open(path, "w", encoding="utf-8"), indent=2)
' "$1/package.json" "$2" "$3"
}

mutate() { set_dependency "$1" "$sdk" "file:$repository/sdks/ts/packages/sdk"; }
refuses a-file-directory-dependency "a directory, which npm links into node_modules; only a packed tarball of the staged artefacts may be a file: dependency"

mutate() { set_dependency "$1" "$sdk" "link:$repository/sdks/ts/packages/sdk"; }
refuses a-link-dependency "a link: dependency, which resolves to the directory it names"

mutate() { set_dependency "$1" "$sdk" "workspace:*"; }
refuses a-workspace-dependency "the workspace: protocol, which resolves to a workspace of the repository"

mutate() { set_dependency "$1" "$sdk" "0.1.0"; }
refuses an-ostrel-package-from-the-registry "ostrel packages come from the tarballs of the staged artefacts, which the harness installs"

mutate() { set_dependency "$1" "words" "npm:$sdk@0.1.0"; }
refuses an-alias-of-an-ostrel-package "an alias of an ostrel package, which comes from the staged artefacts"

mutate() { mkdir -p "$work/elsewhere"; cp "$artefacts/$tarball" "$work/elsewhere/"; set_dependency "$1" "$sdk" "file:$work/elsewhere/$tarball"; }
refuses a-tarball-that-is-not-of-the-staged-artefacts "a tarball that is not in the staged artefacts $artefacts"

mutate() { set_section "$1" overrides "{\"$sdk\": \"file:$repository/sdks/ts/packages/sdk\"}"; }
refuses an-override-of-an-ostrel-package "overrides: the manifest redirects packages, and a redirect can send an ostrel package anywhere"

mutate() { set_section "$1" resolutions "{\"$sdk\": \"file:$repository/sdks/ts/packages/sdk\"}"; }
refuses a-resolution-of-an-ostrel-package "resolutions: the manifest redirects packages, and a redirect can send an ostrel package anywhere"

mutate() { printf 'registry=http://127.0.0.1:9/\n' > "$1/.npmrc"; }
refuses an-npm-configuration-of-the-consumer ".npmrc: a configuration of a package manager can move where packages come from"

mutate() { printf '{}\n' > "$1/package-lock.json"; }
refuses a-lock-the-harness-did-not-write "package-lock.json: a lock the harness did not write can pin any package to any source"

mutate() { mkdir -p "$1/node_modules/@naharoo"; ln -s "$repository/sdks/ts/packages/sdk" "$1/node_modules/@naharoo/ostrel-sdk"; }
refuses a-symlink-in-node_modules "node_modules: the harness installs it; a template that brings one brings what it holds, symlinks included"

# A TypeScript route with no analogue in the other languages: the compiler reads the repository's source for an import
# while Node runs the installed package.
mutate() { replace "$1/tsconfig.json" '"outDir": "dist",' "\"outDir\": \"dist\", \"baseUrl\": \".\", \"paths\": {\"$sdk\": [\"$repository/sdks/ts/packages/sdk/src/index.ts\"]},"; }
refuses a-tsconfig-that-maps-an-ostrel-import-to-the-repository "tsconfig.json: compilerOptions.paths maps an import to a path of the repository's source, not to what npm installed"

mutate() { printf '{"extends": "%s/sdks/ts/tsconfig.base.json", "include": ["src", "generated"]}\n' "$repository" > "$1/tsconfig.json"; }
refuses a-tsconfig-that-extends-the-repositorys "tsconfig.json: extends brings the settings of another file, which can map an import to the repository"

# What Node loaded is what counts, in every command the consumer implements: a module the consumer imports in one
# command only is outside the environment of that command alone.
printf 'export const decoy = 1;\n' > "$work/decoy.mjs"
mutate() { replace "$1/src/app.ts" "async function main(" "const decoy: string = '$work/decoy.mjs';
await import(decoy);

async function main("; }
refuses a-module-loaded-from-outside-at-import "describe: loaded $work/decoy.mjs, which is outside the consumer's node_modules and its own build"

mutate() { replace "$1/src/app.ts" "async function call(read: Map<string, string>): Promise<void> {" "async function call(read: Map<string, string>): Promise<void> {
  const decoy: string = '$work/decoy.mjs';
  await import(decoy);"; }
refuses a-module-loaded-from-outside-by-call-alone "call: loaded $work/decoy.mjs, which is outside the consumer's node_modules and its own build"

mutate() { replace "$1/src/app.ts" "async function respond(read: Map<string, string>): Promise<void> {" "async function respond(read: Map<string, string>): Promise<void> {
  const decoy: string = '$work/decoy.mjs';
  await import(decoy);"; }
refuses a-module-loaded-from-outside-by-respond-alone "respond: loaded $work/decoy.mjs, which is outside the consumer's node_modules and its own build"

mutate() { set_dependency "$1" "left-pad" "$repository/sdks/ts/packages/sdk"; }
refuses a-bare-path-dependency "left-pad: $repository/sdks/ts/packages/sdk: a path, which npm links or copies from where it lies and not from the staged artefacts"

mutate() { set_dependency "$1" "left-pad" "naharoo/ostrel"; }
refuses a-repository-shorthand-dependency "left-pad: naharoo/ostrel: a repository shorthand, which npm fetches from a repository and not from the staged artefacts"

# A packed tarball of the artefact directory is the correct consumer, and passes.
consumer=$work/a-file-tarball-dependency
cp -R "$here/typescript" "$consumer"
set_dependency "$consumer" "$sdk" "file:$artefacts/$tarball"
if sh "$here/consume-ts.sh" "$artefacts" "$consumer" > "$work/tarball.log" 2>&1; then
    echo "ok: a-file-tarball-dependency passed"
else
    sed 's/^/    /' "$work/tarball.log" >&2
    fail "a-file-tarball-dependency: the correct way to install the packed tarball was refused"
fi

# The artefacts named awkwardly are the correct consumer all the same: npm writes the path into the lock as it was
# given, relative to the consumer and with the link, the space and the `..` kept, so nothing may be read from its text
# alone.
mkdir -p "$work/an artefact directory/elsewhere"
cp -R "$artefacts" "$work/an artefact directory/tarballs"
ln -s "$work/an artefact directory/tarballs" "$work/tarballs-by-link"
if (cd "$work" && sh "$here/consume-ts.sh" "an artefact directory/elsewhere/../tarballs" > "$work/dot-dot.log" 2>&1); then
    echo "ok: artefacts-named-with-a-space-and-a-dot-dot passed"
else
    sed 's/^/    /' "$work/dot-dot.log" >&2
    fail "artefacts-named-with-a-space-and-a-dot-dot: the correct install was refused"
fi
if sh "$here/consume-ts.sh" "$work/tarballs-by-link" > "$work/link.log" 2>&1; then
    echo "ok: artefacts-named-through-a-link passed"
else
    sed 's/^/    /' "$work/link.log" >&2
    fail "artefacts-named-through-a-link: the correct install was refused"
fi

# A node_modules above the consumer is where Node looks after its own.
mkdir -p "$work/above/node_modules"
if OSTREL_CONSUMER_WORK=$work/above/work sh "$here/consume-ts.sh" "$artefacts" > "$work/above.log" 2>&1; then
    fail "a-node_modules-above-the-consumer: passed"
elif grep -qF -- "a node_modules above the consumer, which Node resolves from after its own" "$work/above.log"; then
    echo "ok: a-node_modules-above-the-consumer refused"
else
    fail "a-node_modules-above-the-consumer: failed without saying so"
    sed 's/^/    /' "$work/above.log" >&2
fi

if NODE_PATH=$repository/sdks/ts/node_modules sh "$here/consume-ts.sh" "$artefacts" > "$work/nodepath.log" 2>&1; then
    fail "a-node_path-of-the-machine: passed"
elif grep -qF -- "NODE_PATH is set" "$work/nodepath.log"; then
    echo "ok: a-node_path-of-the-machine refused"
else
    fail "a-node_path-of-the-machine: failed without saying so"
    sed 's/^/    /' "$work/nodepath.log" >&2
fi

# The generator is the binary of the released image: a binary the repository built is refused for that step.
if OSTREL_BIN=/bin/true sh "$here/consume-ts.sh" "$artefacts" > "$work/binary.log" 2>&1; then
    fail "a-generator-the-repository-built: passed"
elif grep -qF -- "is not the released artefact: a stub generator is taken from an image" "$work/binary.log"; then
    echo "ok: a-generator-the-repository-built refused"
else
    fail "a-generator-the-repository-built: failed without saying so"
    sed 's/^/    /' "$work/binary.log" >&2
fi

# Nothing to install is a consumer that does not resolve, and says so.
mkdir "$work/no-tarball"
if sh "$here/consume-ts.sh" "$work/no-tarball" > "$work/no-tarball.log" 2>&1; then
    fail "a-directory-without-the-tarball: passed"
elif grep -qF -- "the consumer does not install from the tarballs of the release" "$work/no-tarball.log"; then
    echo "ok: a-directory-without-the-tarball refused"
else
    fail "a-directory-without-the-tarball: failed without saying so"
    sed 's/^/    /' "$work/no-tarball.log" >&2
fi

# The settings of the machine are not the consumer's: npm options in the environment must not reach the install.
if npm_config_registry=http://127.0.0.1:9/ npm_config_offline=true npm_config_userconfig=/nonexistent \
    sh "$here/consume-ts.sh" "$artefacts" > "$work/environment.log" 2>&1; then
    echo "ok: a-machine-whose-environment-sets-npm-options built the consumer without reading them"
else
    cat "$work/environment.log" >&2
    fail "a-machine-whose-environment-sets-npm-options: its options reached the install"
fi

[ "$failures" -eq 0 ] || exit 1
echo "ts-test: every case of a consumer that cannot count was refused"
