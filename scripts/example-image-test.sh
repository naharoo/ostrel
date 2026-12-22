#!/usr/bin/env sh
# Tests scripts/example-image.sh against a repository it builds itself, with a `docker` and a `just` that stand in
# for the real ones and record what they were asked: the image the script names, whether it builds one, with which
# variables, and what it says when the image it built carries another commit than this one. Usage:
# scripts/example-image-test.sh
set -eu

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

unset OSTREL_IMAGE IMAGE REVISION
failures=0
cases=0

fail() {
    echo "FAIL: $1" >&2
    failures=$((failures + 1))
}

repo="$work/repo"
stubs="$work/stubs"
state="$work/state"
mkdir -p "$repo/scripts" "$stubs" "$state"
cp "$here/example-image.sh" "$here/workspace-version.sh" "$repo/scripts/"
printf '[workspace.package]\nversion = "7.8.9"\n' > "$repo/Cargo.toml"
git -C "$repo" init -q
git -C "$repo" -c user.name=t -c user.email=t@example.com add -A
git -C "$repo" -c user.name=t -c user.email=t@example.com commit -q -m fixture
head=$(git -C "$repo" rev-parse HEAD)

# `docker image inspect` answers with the label in $state/label, or fails where there is none, and records its call.
cat > "$stubs/docker" <<STUB
#!/usr/bin/env sh
echo "docker \$*" >> "$state/calls"
[ "\$1 \$2" = "image inspect" ] || exit 2
[ -f "$state/label" ] || exit 1
cat "$state/label"
STUB
# `just dist` records itself; `just image` records the variables it was given and leaves an image behind that carries
# $BUILT_LABEL, or else the revision it was given.
cat > "$stubs/just" <<STUB
#!/usr/bin/env sh
case "\$1" in
    dist) echo "just dist" >> "$state/calls" ;;
    image)
        echo "just image IMAGE=\${IMAGE-unset} REVISION=\${REVISION-unset}" >> "$state/calls"
        printf '%s\n' "\${BUILT_LABEL:-\${REVISION-}}" > "$state/label"
        ;;
    *) exit 2 ;;
esac
STUB
chmod +x "$stubs/docker" "$stubs/just"

# Runs the script with the environment given as arguments after the name; the label an image already carries is
# $LABEL (none when unset). Checks its exit status ($2), what it printed ($3) and what the stubs were asked ($4, one
# line per call).
run() {
    name=$1
    expected_status=$2
    expected_stdout=$3
    expected_calls=$4
    shift 4
    cases=$((cases + 1))
    rm -f "$state/calls" "$state/label"
    : > "$state/calls"
    [ -z "${LABEL-}" ] || printf '%s\n' "$LABEL" > "$state/label"
    status=0
    stdout=$(env "$@" PATH="$stubs:$PATH" sh "$repo/scripts/example-image.sh" 2> "$work/stderr") || status=$?
    calls=$(cat "$state/calls")
    [ "$status" = "$expected_status" ] || fail "$name: exit status $status, expected $expected_status; stderr: $(cat "$work/stderr")"
    [ "$stdout" = "$expected_stdout" ] || fail "$name: printed '$stdout', expected '$expected_stdout'"
    [ "$calls" = "$expected_calls" ] || fail "$name: the stubs were asked:
$calls
expected:
$expected_calls"
}

stderr_is() {
    cases=$((cases + 1))
    [ "$(cat "$work/stderr")" = "$2" ] || fail "$1: said '$(cat "$work/stderr")', expected '$2'"
}

inspected='docker image inspect --format {{index .Config.Labels "org.opencontainers.image.revision"}} ostrel:7.8.9'
built="just dist
just image IMAGE=ostrel:7.8.9 REVISION=$head"
rebuilt="$inspected
$built
$inspected"

LABEL='' run 'an image that is set and empty is refused' 1 '' '' OSTREL_IMAGE=
stderr_is 'an image that is set and empty is refused' 'example-image: OSTREL_IMAGE is set and empty; unset it or name an image'

LABEL='' run 'an image that is named is printed as written, without a look at Docker' 0 'registry.example/ostrel:other' '' OSTREL_IMAGE=registry.example/ostrel:other

LABEL=$head run 'an image of this commit is reused' 0 'ostrel:7.8.9' "$inspected" FOO=1

LABEL='' run 'an image that does not exist is built' 0 'ostrel:7.8.9' "$rebuilt" FOO=1

LABEL=0000000000000000000000000000000000000000 run 'an image of another commit is built' 0 'ostrel:7.8.9' "$rebuilt" FOO=1

LABEL=$head run 'variables of the caller do not leak into the build' 0 'ostrel:7.8.9' "$inspected" IMAGE=other:1 REVISION=zzz
LABEL='' run 'variables of the caller do not leak into the build when it builds' 0 'ostrel:7.8.9' "$rebuilt" IMAGE=other:1 REVISION=zzz

LABEL='' run 'an image built that carries another commit is refused' 1 '' "$rebuilt" BUILT_LABEL=1111111111111111111111111111111111111111
stderr_is 'an image built that carries another commit is refused' "example-image: building the image of this commit as ostrel:7.8.9
example-image: the image ostrel:7.8.9 carries the revision 1111111111111111111111111111111111111111 after the build, not $head"

printf 'edit\n' > "$repo/Cargo.lock"
LABEL=$head run 'an image of this commit is built again where the working tree has changes' 0 'ostrel:7.8.9' "$rebuilt" FOO=1
rm -f "$repo/Cargo.lock"

if [ "$failures" -ne 0 ]; then
    echo "example-image-test: $failures of $cases checks failed" >&2
    exit 1
fi
echo "example-image-test: $cases checks passed"
