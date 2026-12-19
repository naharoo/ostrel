#!/usr/bin/env sh
# Tests the scripts that publish, with stand-ins for every tool that could reach a registry: `cargo`, `npm`,
# `curl`, `docker`, `sleep` and the script that asks a registry about a version are programs of this test that log
# what they are asked and answer what the case scripted. What a case proves is what the scripts send, in what
# order, and that nothing is sent when the push of a version tag is missing, a secret is missing, a registry holds
# other content or cannot be read. No case reaches a network.
# Usage: scripts/release/publish-test.sh
set -eu

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

failures=0
cases=0

fail() {
    echo "FAIL: $1" >&2
    failures=$((failures + 1))
}

# The stand-ins, shared by every case. A tool logs its name and arguments to $LOG; the state script answers from
# the file $STATES, one line `<package> <state>` per package (a package it has no line for is free), and fails
# with status 2 for the state `unreadable`.
mkdir -p "$work/bin"
for tool in cargo npm docker sleep; do
    cat > "$work/bin/$tool" <<'STANDIN'
#!/usr/bin/env sh
printf '%s %s\n' "$(basename "$0")" "$*" >> "$LOG"
STANDIN
    chmod +x "$work/bin/$tool"
done
cat > "$work/bin/curl" <<'STANDIN'
#!/usr/bin/env sh
printf 'curl %s\n' "$*" >> "$LOG"
case "$*" in
    *publisher/upload*) echo "deployment-1" ;;
    *publisher/status*)
        state=$(sed -n '1p' "$CURL_STATES")
        sed -i.bak '1d' "$CURL_STATES" && rm -f "$CURL_STATES.bak"
        printf '{"deploymentId":"deployment-1","deploymentState":"%s"}' "$state"
        ;;
esac
STANDIN
chmod +x "$work/bin/curl"
cat > "$work/state" <<'STANDIN'
#!/usr/bin/env sh
registry=$1
case "$registry" in
    maven) package=$3 ;;
    *) package=$2 ;;
esac
printf 'state %s %s\n' "$registry" "$package" >> "$LOG"
answer=$(awk -v package="$package" '$1 == package { print $2 }' "$STATES")
case "$answer" in
    unreadable)
        echo "state: cannot tell" >&2
        exit 2
        ;;
    "") echo free ;;
    *) echo "$answer" ;;
esac
STANDIN
chmod +x "$work/state"

# A fresh fixture tree at the version 0.1.0, with an empty log and no states: the current directory of the case.
fixture() {
    root="$work/$1"
    rm -rf "$root"
    mkdir -p "$root/scripts" "$root/dist"
    printf '[workspace.package]\nversion = "0.1.0"\n' > "$root/Cargo.toml"
    cp "$here/../workspace-version.sh" "$root/scripts/workspace-version.sh"
    cp "$here/../require-free-image-tag.sh" "$root/scripts/require-free-image-tag.sh"
    : > "$root/log"
    : > "$root/states"
    : > "$root/curl-states"
}

# The push of the tag v0.1.0 by the maintainer, and every secret the publishing steps read.
as_the_tag() {
    export GITHUB_EVENT_NAME=push GITHUB_REF_TYPE=tag GITHUB_REF_NAME=v0.1.0
    export CARGO_REGISTRY_TOKEN=cargo-secret NODE_AUTH_TOKEN=npm-secret
    export CENTRAL_USERNAME=portal-user CENTRAL_PASSWORD=portal-secret
    export GITHUB_SHA=0123456789abcdef0123456789abcdef01234567
}

# Runs `scripts/release/<script> <arguments>` in the fixture $1 with the stand-ins first on the PATH, in the
# environment of the case, and records the exit status in $status and everything it printed in $output.
run() {
    name=$1
    tested=$2
    shift 2
    root="$work/$name"
    status=0
    output=$(
        cd "$root"
        PATH="$work/bin:$PATH" LOG="$root/log" STATES="$root/states" CURL_STATES="$root/curl-states" \
            OSTREL_REGISTRY_STATE="$work/state" OSTREL_NPMRC="$root/npmrc" OSTREL_BUNDLE="$root/bundle.zip" \
            OSTREL_CURL_CONFIG="$root/curl-config" OSTREL_POLL_SECONDS=0 \
            sh "$here/$tested" "$@" 2>&1
    ) || status=$?
}

check_status() {
    cases=$((cases + 1))
    if [ "$status" != "$2" ]; then
        fail "$1: exit status $status, expected $2; output: $output"
    fi
}

check_log() {
    cases=$((cases + 1))
    expected=$3
    actual=$(cat "$work/$1/log")
    if [ "$actual" != "$expected" ]; then
        fail "$2: the tools were asked
$actual
expected
$expected"
    fi
}

check_output() {
    cases=$((cases + 1))
    if [ "$output" != "$2" ]; then
        fail "$1: output was
$output
expected
$2"
    fi
}

no_tag_env() {
    unset GITHUB_EVENT_NAME GITHUB_REF_TYPE GITHUB_REF_NAME CARGO_REGISTRY_TOKEN NODE_AUTH_TOKEN
    unset CENTRAL_USERNAME CENTRAL_PASSWORD GITHUB_OUTPUT GITHUB_SHA
}

# --- every script refuses to publish unless the tag v<version> is pushed, and asks no registry before refusing

for script in "publish-crates.sh publish dist" "publish-npm.sh publish dist" "publish-pypi.sh publish dist" \
    "publish-maven.sh publish dist" "publish-image.sh publish"; do
    key=$(echo "$script" | tr ' ' '_')

    no_tag_env
    fixture "no_tag_$key"
    # shellcheck disable=SC2086
    run "no_tag_$key" $script
    check_status "no_tag_$key" 3
    check_output "no_tag_$key" "release: refusing to publish: this is not the push of a version tag"
    check_log "no_tag_$key" "no_tag_$key" ""

    no_tag_env
    as_the_tag
    GITHUB_EVENT_NAME=workflow_dispatch
    fixture "dispatched_$key"
    # shellcheck disable=SC2086
    run "dispatched_$key" $script
    check_status "dispatched_$key" 3
    check_output "dispatched_$key" "release: refusing to publish: this is not the push of a version tag"
    check_log "dispatched_$key" "dispatched_$key" ""

    no_tag_env
    as_the_tag
    GITHUB_REF_TYPE=branch
    fixture "branch_$key"
    # shellcheck disable=SC2086
    run "branch_$key" $script
    check_status "branch_$key" 3
    check_log "branch_$key" "branch_$key" ""

    no_tag_env
    as_the_tag
    GITHUB_REF_NAME=v0.2.0
    fixture "other_tag_$key"
    # shellcheck disable=SC2086
    run "other_tag_$key" $script
    check_status "other_tag_$key" 3
    check_output "other_tag_$key" "release: refusing to publish: the tag v0.2.0 is not v0.1.0, the version of the workspace"
    check_log "other_tag_$key" "other_tag_$key" ""
done

# --- a script given a mode it does not know says how it is used

no_tag_env
fixture bad_mode
run bad_mode publish-crates.sh deploy dist
check_status bad_mode 64
check_output bad_mode "usage: $here/publish-crates.sh <plan|publish> ..."

# --- the secrets a publishing step reads must be set, and are never printed

no_tag_env
as_the_tag
unset CARGO_REGISTRY_TOKEN
fixture crates_no_token
run crates_no_token publish-crates.sh publish dist
check_status crates_no_token 3
check_output crates_no_token "release: refusing to publish: CARGO_REGISTRY_TOKEN is not set"
check_log crates_no_token crates_no_token ""

no_tag_env
as_the_tag
CENTRAL_PASSWORD=""
fixture maven_no_password
run maven_no_password publish-maven.sh publish dist
check_status maven_no_password 3
check_output maven_no_password "release: refusing to publish: CENTRAL_PASSWORD is not set"
check_log maven_no_password maven_no_password ""

# --- crates

no_tag_env
as_the_tag
fixture crates_free
run crates_free publish-crates.sh publish dist
check_status crates_free 0
check_log crates_free crates_free "state crates ostrel-gateway-proto
state crates ostrel-codegen
state crates ostrel-sdk
cargo publish --locked -p ostrel-gateway-proto
cargo publish --locked -p ostrel-codegen
cargo publish --locked -p ostrel-sdk"
check_output crates_free "plan: crates ostrel-gateway-proto 0.1.0 is free: it would be published
plan: crates ostrel-codegen 0.1.0 is free: it would be published
plan: crates ostrel-sdk 0.1.0 is free: it would be published"

no_tag_env
as_the_tag
fixture crates_half_done
printf 'ostrel-gateway-proto same\n' > "$work/crates_half_done/states"
run crates_half_done publish-crates.sh publish dist
check_status crates_half_done 0
check_log crates_half_done crates_half_done "state crates ostrel-gateway-proto
state crates ostrel-codegen
state crates ostrel-sdk
cargo publish --locked -p ostrel-codegen
cargo publish --locked -p ostrel-sdk"

no_tag_env
as_the_tag
fixture crates_all_done
printf 'ostrel-gateway-proto same\nostrel-codegen same\nostrel-sdk same\n' > "$work/crates_all_done/states"
run crates_all_done publish-crates.sh publish dist
check_status crates_all_done 0
check_log crates_all_done crates_all_done "state crates ostrel-gateway-proto
state crates ostrel-codegen
state crates ostrel-sdk"

no_tag_env
as_the_tag
fixture crates_changed
printf 'ostrel-sdk different\n' > "$work/crates_changed/states"
run crates_changed publish-crates.sh publish dist
check_status crates_changed 1
check_log crates_changed crates_changed "state crates ostrel-gateway-proto
state crates ostrel-codegen
state crates ostrel-sdk"
check_output crates_changed "plan: crates ostrel-gateway-proto 0.1.0 is free: it would be published
plan: crates ostrel-codegen 0.1.0 is free: it would be published
plan: crates ostrel-sdk 0.1.0 is published with other content: the release would fail"

no_tag_env
as_the_tag
fixture crates_unreadable
printf 'ostrel-codegen unreadable\n' > "$work/crates_unreadable/states"
run crates_unreadable publish-crates.sh publish dist
check_status crates_unreadable 2
check_log crates_unreadable crates_unreadable "state crates ostrel-gateway-proto
state crates ostrel-codegen"

# the plan of a release reads the registry and writes nothing, on a branch, with no secret, on any ref

no_tag_env
fixture crates_plan
run crates_plan publish-crates.sh plan dist
check_status crates_plan 0
check_log crates_plan crates_plan "state crates ostrel-gateway-proto
state crates ostrel-codegen
state crates ostrel-sdk"

no_tag_env
fixture crates_plan_changed
printf 'ostrel-gateway-proto different\n' > "$work/crates_plan_changed/states"
run crates_plan_changed publish-crates.sh plan dist
check_status crates_plan_changed 1

# --- npm

no_tag_env
as_the_tag
fixture npm_free
run npm_free publish-npm.sh publish dist
check_status npm_free 0
check_log npm_free npm_free "state npm @naharoo/ostrel-sdk
state npm @naharoo/ostrel-testkit
npm publish dist/naharoo-ostrel-sdk-0.1.0.tgz --access public --userconfig $work/npm_free/npmrc
npm publish dist/naharoo-ostrel-testkit-0.1.0.tgz --access public --userconfig $work/npm_free/npmrc"
cases=$((cases + 1))
if [ -e "$work/npm_free/npmrc" ]; then
    fail "npm_free: the configuration file with the token was left behind"
fi
cases=$((cases + 1))
if grep -q "npm-secret" "$work/npm_free/log"; then
    fail "npm_free: the token reached a command line"
fi

no_tag_env
as_the_tag
fixture npm_sdk_done
printf '@naharoo/ostrel-sdk same\n' > "$work/npm_sdk_done/states"
run npm_sdk_done publish-npm.sh publish dist
check_status npm_sdk_done 0
check_log npm_sdk_done npm_sdk_done "state npm @naharoo/ostrel-sdk
state npm @naharoo/ostrel-testkit
npm publish dist/naharoo-ostrel-testkit-0.1.0.tgz --access public --userconfig $work/npm_sdk_done/npmrc"

no_tag_env
as_the_tag
fixture npm_changed
printf '@naharoo/ostrel-testkit different\n' > "$work/npm_changed/states"
run npm_changed publish-npm.sh publish dist
check_status npm_changed 1
check_log npm_changed npm_changed "state npm @naharoo/ostrel-sdk
state npm @naharoo/ostrel-testkit"

no_tag_env
as_the_tag
unset NODE_AUTH_TOKEN
fixture npm_no_token
run npm_no_token publish-npm.sh publish dist
check_status npm_no_token 3
check_log npm_no_token npm_no_token ""

no_tag_env
fixture npm_plan
run npm_plan publish-npm.sh plan dist
check_status npm_plan 0
check_log npm_plan npm_plan "state npm @naharoo/ostrel-sdk
state npm @naharoo/ostrel-testkit"

# --- PyPI: the script only decides, and says so in the file the workflow reads

no_tag_env
as_the_tag
fixture pypi_free
GITHUB_OUTPUT="$work/pypi_free/output"
export GITHUB_OUTPUT
run pypi_free publish-pypi.sh publish dist
check_status pypi_free 0
check_log pypi_free pypi_free "state pypi ostrel
state pypi ostrel"
cases=$((cases + 1))
if [ "$(cat "$work/pypi_free/output")" != "skip=false" ]; then
    fail "pypi_free: the output file says $(cat "$work/pypi_free/output")"
fi

no_tag_env
as_the_tag
fixture pypi_done
printf 'ostrel same\n' > "$work/pypi_done/states"
GITHUB_OUTPUT="$work/pypi_done/output"
export GITHUB_OUTPUT
run pypi_done publish-pypi.sh publish dist
check_status pypi_done 0
cases=$((cases + 1))
if [ "$(cat "$work/pypi_done/output")" != "skip=true" ]; then
    fail "pypi_done: the output file says $(cat "$work/pypi_done/output")"
fi

no_tag_env
as_the_tag
fixture pypi_changed
printf 'ostrel different\n' > "$work/pypi_changed/states"
GITHUB_OUTPUT="$work/pypi_changed/output"
export GITHUB_OUTPUT
run pypi_changed publish-pypi.sh publish dist
check_status pypi_changed 1
cases=$((cases + 1))
if [ -e "$work/pypi_changed/output" ]; then
    fail "pypi_changed: an output was written for a release that stops"
fi

# --- Maven Central: the bundle goes up once, and the script waits for the Portal's answer a bounded number of times

stage_artefacts() {
    mkdir -p "$work/$1/staging/io/github/naharoo/ostrel-sdk/0.1.0"
    printf 'pom' > "$work/$1/staging/io/github/naharoo/ostrel-sdk/0.1.0/ostrel-sdk-0.1.0.pom"
}

no_tag_env
as_the_tag
fixture maven_published
stage_artefacts maven_published
printf 'VALIDATING\nPUBLISHING\nPUBLISHED\n' > "$work/maven_published/curl-states"
run maven_published publish-maven.sh publish staging
check_status maven_published 0
check_log maven_published maven_published "state maven ostrel-sdk
state maven ostrel-testkit
curl --fail-with-body --silent --show-error --config $work/maven_published/curl-config --request POST --form bundle=@$work/maven_published/bundle.zip https://central.sonatype.com/api/v1/publisher/upload?name=ostrel-0.1.0&publishingType=AUTOMATIC
curl --fail-with-body --silent --show-error --config $work/maven_published/curl-config --request POST https://central.sonatype.com/api/v1/publisher/status?id=deployment-1
sleep 0
curl --fail-with-body --silent --show-error --config $work/maven_published/curl-config --request POST https://central.sonatype.com/api/v1/publisher/status?id=deployment-1
sleep 0
curl --fail-with-body --silent --show-error --config $work/maven_published/curl-config --request POST https://central.sonatype.com/api/v1/publisher/status?id=deployment-1"
cases=$((cases + 1))
if [ -e "$work/maven_published/curl-config" ]; then
    fail "maven_published: the curl configuration with the token was left behind"
fi
cases=$((cases + 1))
if grep -q "portal-secret" "$work/maven_published/log"; then
    fail "maven_published: the token reached a command line"
fi
cases=$((cases + 1))
if [ "$(unzip -Z1 "$work/maven_published/bundle.zip")" != "io/github/naharoo/ostrel-sdk/0.1.0/ostrel-sdk-0.1.0.pom" ]; then
    fail "maven_published: the bundle does not hold the staged files"
fi

no_tag_env
as_the_tag
fixture maven_refused
stage_artefacts maven_refused
printf 'VALIDATING\nFAILED\n' > "$work/maven_refused/curl-states"
run maven_refused publish-maven.sh publish staging
check_status maven_refused 1

no_tag_env
as_the_tag
fixture maven_never_done
stage_artefacts maven_never_done
printf 'PENDING\nPENDING\nPENDING\nPENDING\nPENDING\n' > "$work/maven_never_done/curl-states"
OSTREL_CENTRAL_POLLS=3
export OSTREL_CENTRAL_POLLS
run maven_never_done publish-maven.sh publish staging
unset OSTREL_CENTRAL_POLLS
check_status maven_never_done 1
cases=$((cases + 1))
polls=$(grep -c 'publisher/status' "$work/maven_never_done/log")
if [ "$polls" != 3 ]; then
    fail "maven_never_done: the Portal was asked $polls times, expected 3"
fi

no_tag_env
as_the_tag
fixture maven_done
stage_artefacts maven_done
printf 'ostrel-sdk same\nostrel-testkit same\n' > "$work/maven_done/states"
run maven_done publish-maven.sh publish staging
check_status maven_done 0
check_log maven_done maven_done "state maven ostrel-sdk
state maven ostrel-testkit"

no_tag_env
as_the_tag
fixture maven_changed
stage_artefacts maven_changed
printf 'ostrel-testkit different\n' > "$work/maven_changed/states"
run maven_changed publish-maven.sh publish staging
check_status maven_changed 1
check_log maven_changed maven_changed "state maven ostrel-sdk
state maven ostrel-testkit"

no_tag_env
fixture maven_plan
stage_artefacts maven_plan
run maven_plan publish-maven.sh plan staging
check_status maven_plan 0
check_log maven_plan maven_plan "state maven ostrel-sdk
state maven ostrel-testkit"

# --- the image is pushed for both architectures only on the tag, and only for a tag the registry does not hold

# A `docker` that answers the lookup of the tag as the registry would: unknown, or published.
docker_that_knows() {
    cat > "$work/bin/docker" <<STANDIN
#!/usr/bin/env sh
printf 'docker %s\n' "\$*" >> "\$LOG"
case "\$*" in
    *imagetools*) echo "$1" >&2; exit $2 ;;
esac
STANDIN
    chmod +x "$work/bin/docker"
}

no_tag_env
as_the_tag
docker_that_knows "ERROR: ghcr.io/naharoo/ostrel:0.1.0: not found" 1
fixture image_free
run image_free publish-image.sh publish
check_status image_free 0
check_log image_free image_free "docker buildx imagetools inspect ghcr.io/naharoo/ostrel:0.1.0
docker buildx build --platform linux/amd64,linux/arm64 --push --tag ghcr.io/naharoo/ostrel:0.1.0 --build-arg VERSION=0.1.0 --build-arg REVISION=0123456789abcdef0123456789abcdef01234567 ."

no_tag_env
as_the_tag
docker_that_knows "" 0
fixture image_published
run image_published publish-image.sh publish
check_status image_published 1
check_log image_published image_published "docker buildx imagetools inspect ghcr.io/naharoo/ostrel:0.1.0"

no_tag_env
docker_that_knows "ERROR: ghcr.io/naharoo/ostrel:0.1.0: not found" 1
fixture image_plan
run image_plan publish-image.sh plan
check_status image_plan 0
check_log image_plan image_plan "docker buildx imagetools inspect ghcr.io/naharoo/ostrel:0.1.0"
check_output image_plan "require-free-image-tag: ghcr.io/naharoo/ostrel:0.1.0 is free
plan: image ghcr.io/naharoo/ostrel:0.1.0 is free: it would be pushed for linux/amd64 and linux/arm64"

if [ "$failures" != 0 ]; then
    echo "publish-test: $failures of $cases checks failed" >&2
    exit 1
fi
echo "publish-test: $cases checks passed"
