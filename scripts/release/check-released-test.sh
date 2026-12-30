#!/usr/bin/env sh
# Tests scripts/release/check-released.sh in a repository it builds itself, with a `docker`, a `just`, a `git`-free
# revision and stand-ins for the four consumers and the fetch that record what they were asked. What a case proves is
# the order and the refusal: the registry's answer for the image comes before anything runs, an image that is not the
# tag's, or that the registry does not hold, runs nothing, a fetch that fails runs no consumer, and every node is the
# released image whatever the machine says. No case reaches a network. Usage: scripts/release/check-released-test.sh
set -eu

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

unset OSTREL_IMAGE OSTREL_BIN OSTREL_RELEASE_REVISION OSTREL_RELEASE_VERSION
failures=0
cases=0

fail() {
    echo "FAIL: $1" >&2
    failures=$((failures + 1))
}

repo="$work/repo"
stubs="$work/stubs"
state="$work/state"
mkdir -p "$repo/scripts/release" "$repo/scripts/consumers" "$stubs" "$state"
cp "$here/check-released.sh" "$repo/scripts/release/"
cp "$here/../workspace-version.sh" "$repo/scripts/"
cat > "$repo/scripts/image-test.sh" <<STUB
#!/usr/bin/env sh
echo "image-test \$1 \$2 IMAGE_PLATFORM=\${IMAGE_PLATFORM-unset}" >> "$state/calls"
[ ! -f "$state/serve-fails" ] || { echo "image-test: not ready within 60s" >&2; exit 1; }
STUB
printf '[workspace.package]\nversion = "7.8.9"\n' > "$repo/Cargo.toml"
revision=1111111111111111111111111111111111111111

# `docker pull` fails with $state/refusal as its message where there is one; `docker image inspect` answers with the
# label in $state/label.
cat > "$stubs/docker" <<STUB
#!/usr/bin/env sh
echo "docker \$*" >> "$state/calls"
case "\$1 \$2" in
    "pull --quiet")
        if [ -f "$state/refusal" ]; then cat "$state/refusal" >&2; exit 1; fi
        ;;
    "image inspect") cat "$state/label" ;;
    *) exit 2 ;;
esac
STUB
cat > "$stubs/just" <<STUB
#!/usr/bin/env sh
echo "just \$1 OSTREL_IMAGE=\${OSTREL_IMAGE-unset} OSTREL_BIN=\${OSTREL_BIN-unset}" >> "$state/calls"
STUB
cat > "$repo/scripts/release/fetch_published.py" <<STUB
import sys
open("$state/calls", "a").write("fetch " + " ".join(sys.argv[1:]) + "\n")
if __import__("os").path.exists("$state/fetch-fails"):
    print("fetch-published: crates.io index refused: HTTP 404", file=sys.stderr)
    sys.exit(1)
STUB
for language in rust python ts java; do
    cat > "$repo/scripts/consumers/consume-$language.sh" <<STUB
#!/usr/bin/env sh
echo "consume-$language \$1 OSTREL_IMAGE=\${OSTREL_IMAGE-unset} OSTREL_BIN=\${OSTREL_BIN-unset}" >> "$state/calls"
STUB
done
for language in python ts java; do
    cat > "$repo/scripts/release/probe-kit-$language.sh" <<STUB
#!/usr/bin/env sh
echo "probe-kit-$language \$1 OSTREL_IMAGE=\${OSTREL_IMAGE-unset} OSTREL_BIN=\${OSTREL_BIN-unset}" >> "$state/calls"
[ ! -f "$state/probe-fails" ] || { echo "probe-kit-$language: the node did not answer" >&2; exit 1; }
STUB
done
chmod +x "$stubs/docker" "$stubs/just"

# run <name> <status> <calls> <arguments of the script>; the environment is what the caller exports.
run() {
    name=$1
    expected_status=$2
    expected_calls=$3
    shift 3
    cases=$((cases + 1))
    : > "$state/calls"
    status=0
    PATH="$stubs:$PATH" sh "$repo/scripts/release/check-released.sh" "$@" > "$work/stdout" 2> "$work/stderr" || status=$?
    calls=$(cat "$state/calls")
    [ "$status" = "$expected_status" ] || fail "$name: exit status $status, expected $expected_status; stderr: $(cat "$work/stderr")"
    [ "$calls" = "$expected_calls" ] || fail "$name: the stubs were asked:
$calls
expected:
$expected_calls"
}

said() {
    cases=$((cases + 1))
    grep -qF -- "$2" "$work/stderr" || fail "$1: stderr lacks '$2': $(cat "$work/stderr")"
}

image=ghcr.io/naharoo/ostrel:7.8.9
pull="docker pull --quiet $image"
inspect="docker image inspect --format {{index .Config.Labels \"org.opencontainers.image.revision\"}} $image"
export OSTREL_RELEASE_REVISION=$revision
printf '%s\n' "$revision" > "$state/label"

run 'no mode is a usage error' 2 ''
run 'a language that has no test kit is a usage error' 2 '' examples rust
said 'a language that has no test kit is a usage error' 'usage: check-released.sh examples'

run 'the example tests of a kit run against the pulled image of the tag' 0 "$pull
$inspect
just example-tests-python OSTREL_IMAGE=$image OSTREL_BIN=unset" examples python

export OSTREL_BIN=/usr/local/bin/ostrel
run 'a binary of the machine never replaces the image' 0 "$pull
$inspect
just example-tests-ts OSTREL_IMAGE=$image OSTREL_BIN=unset" examples ts
unset OSTREL_BIN

printf 'manifest unknown: manifest unknown\n' > "$state/refusal"
run 'an image the registry does not hold runs no test and the registry is quoted' 1 "$pull" examples java
said 'an image the registry does not hold' "the registry did not give the image $image"
said 'an image the registry does not hold' 'manifest unknown'
rm -f "$state/refusal"

printf '2222222222222222222222222222222222222222\n' > "$state/label"
run 'an image of another commit runs no test' 1 "$pull
$inspect" examples python
said 'an image of another commit' "carries the revision '2222222222222222222222222222222222222222', not $revision"
printf '%s\n' "$revision" > "$state/label"

run 'serve runs the image test on the pulled image of the tag, with the version of the workspace' 0 "$pull
$inspect
image-test $image 7.8.9 IMAGE_PLATFORM=unset" serve

printf 'manifest unknown: manifest unknown\n' > "$state/refusal"
run 'serve on an image the registry does not hold runs no image test' 1 "$pull" serve
said 'serve on an image the registry does not hold' "the registry did not give the image $image"
rm -f "$state/refusal"

printf '2222222222222222222222222222222222222222\n' > "$state/label"
run 'serve on an image of another commit runs no image test' 1 "$pull
$inspect" serve
said 'serve on an image of another commit' "carries the revision '2222222222222222222222222222222222222222', not $revision"
printf '%s\n' "$revision" > "$state/label"

: > "$state/serve-fails"
run 'a serve that does not become ready fails the check' 1 "$pull
$inspect
image-test $image 7.8.9 IMAGE_PLATFORM=unset" serve
said 'a serve that does not become ready' 'not ready within 60s'
rm -f "$state/serve-fails"

run 'serve takes no further argument' 2 '' serve extra
said 'serve takes no further argument' 'usage: check-released.sh'

run 'the published kits start a node from the pulled image of the tag, one language after the other' 0 "$pull
$inspect
probe-kit-python 7.8.9 OSTREL_IMAGE=$image OSTREL_BIN=unset
probe-kit-ts 7.8.9 OSTREL_IMAGE=$image OSTREL_BIN=unset
probe-kit-java 7.8.9 OSTREL_IMAGE=$image OSTREL_BIN=unset" kits

export OSTREL_BIN=/usr/local/bin/ostrel
run 'a binary of the machine never replaces the image under a published kit' 0 "$pull
$inspect
probe-kit-python 7.8.9 OSTREL_IMAGE=$image OSTREL_BIN=unset
probe-kit-ts 7.8.9 OSTREL_IMAGE=$image OSTREL_BIN=unset
probe-kit-java 7.8.9 OSTREL_IMAGE=$image OSTREL_BIN=unset" kits
unset OSTREL_BIN

printf 'manifest unknown: manifest unknown\n' > "$state/refusal"
run 'kits on an image the registry does not hold start no node' 1 "$pull" kits
said 'kits on an image the registry does not hold' "the registry did not give the image $image"
rm -f "$state/refusal"

printf '2222222222222222222222222222222222222222\n' > "$state/label"
run 'kits on an image of another commit start no node' 1 "$pull
$inspect" kits
said 'kits on an image of another commit' "carries the revision '2222222222222222222222222222222222222222', not $revision"
printf '%s\n' "$revision" > "$state/label"

: > "$state/probe-fails"
run 'a kit that starts no node ends the check at its language' 1 "$pull
$inspect
probe-kit-python 7.8.9 OSTREL_IMAGE=$image OSTREL_BIN=unset" kits
said 'a kit that starts no node' 'probe-kit-python: the node did not answer'
rm -f "$state/probe-fails"

run 'kits takes no further argument' 2 '' kits extra
said 'kits takes no further argument' 'usage: check-released.sh kits'

export OSTREL_IMAGE=registry.example/nowhere:1
printf 'denied\n' > "$state/refusal"
run 'a reference that is named is pulled like the released one and refused by the registry' 1 "docker pull --quiet registry.example/nowhere:1" examples python
said 'a reference that is named' 'the registry did not give the image registry.example/nowhere:1'
rm -f "$state/refusal"
unset OSTREL_IMAGE

run 'the consumers are built from the fetched files and call through the released image' 0 "$pull
$inspect
fetch $work/out --version 7.8.9
consume-rust $work/out/crates OSTREL_IMAGE=$image OSTREL_BIN=unset
consume-python $work/out/python OSTREL_IMAGE=$image OSTREL_BIN=unset
consume-ts $work/out/npm OSTREL_IMAGE=$image OSTREL_BIN=unset
consume-java $work/out/maven OSTREL_IMAGE=$image OSTREL_BIN=unset" consumers "$work/out"

: > "$state/fetch-fails"
run 'a version no registry holds runs no consumer' 1 "$pull
$inspect
fetch $work/out --version 7.8.9" consumers "$work/out"
said 'a version no registry holds' 'crates.io index refused: HTTP 404'
rm -f "$state/fetch-fails"

export OSTREL_RELEASE_VERSION=9.9.9
run 'a version named by hand is the one fetched' 0 "docker pull --quiet ghcr.io/naharoo/ostrel:9.9.9
docker image inspect --format {{index .Config.Labels \"org.opencontainers.image.revision\"}} ghcr.io/naharoo/ostrel:9.9.9
fetch $work/out --version 9.9.9
consume-rust $work/out/crates OSTREL_IMAGE=ghcr.io/naharoo/ostrel:9.9.9 OSTREL_BIN=unset
consume-python $work/out/python OSTREL_IMAGE=ghcr.io/naharoo/ostrel:9.9.9 OSTREL_BIN=unset
consume-ts $work/out/npm OSTREL_IMAGE=ghcr.io/naharoo/ostrel:9.9.9 OSTREL_BIN=unset
consume-java $work/out/maven OSTREL_IMAGE=ghcr.io/naharoo/ostrel:9.9.9 OSTREL_BIN=unset" consumers "$work/out"
unset OSTREL_RELEASE_VERSION

export OSTREL_MAVEN_POLLS=90
run 'the polls Maven Central is given are passed to the fetch' 0 "$pull
$inspect
fetch $work/out --version 7.8.9 --maven-polls 90
consume-rust $work/out/crates OSTREL_IMAGE=$image OSTREL_BIN=unset
consume-python $work/out/python OSTREL_IMAGE=$image OSTREL_BIN=unset
consume-ts $work/out/npm OSTREL_IMAGE=$image OSTREL_BIN=unset
consume-java $work/out/maven OSTREL_IMAGE=$image OSTREL_BIN=unset" consumers "$work/out"
unset OSTREL_MAVEN_POLLS

if [ "$failures" -ne 0 ]; then
    echo "check-released-test: $failures of $cases checks failed" >&2
    exit 1
fi
echo "check-released-test: $cases checks passed"
