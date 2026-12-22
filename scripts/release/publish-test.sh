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
for tool in docker sleep; do
    cat > "$work/bin/$tool" <<'STANDIN'
#!/usr/bin/env sh
printf '%s %s\n' "$(basename "$0")" "$*" >> "$LOG"
STANDIN
    chmod +x "$work/bin/$tool"
done
cat > "$work/bin/npm" <<'STANDIN'
#!/usr/bin/env sh
printf 'npm %s\n' "$*" >> "$LOG"
case "$1" in
    --version) echo "${NPM_VERSION:-11.5.1}" ;;
    publish)
        # The report npm writes, to standard error, for a dry run: by default the package the tarball's name
        # says, so that a case scripting $NPM_REPORTS or $NPM_ACCESS is one where npm reports something else.
        case "$*" in
            *--dry-run*)
                rest=$(basename "$2" .tgz)
                rest=${rest#naharoo-}
                echo "npm notice Publishing to https://registry.npmjs.org/ with ${NPM_ACCESS:-tag latest and public access} (dry-run)" >&2
                echo "+ ${NPM_REPORTS:-@naharoo/${rest%-*}@${rest##*-}}" >&2
                ;;
        esac
        ;;
esac
STANDIN
chmod +x "$work/bin/npm"
cat > "$work/bin/cargo" <<'STANDIN'
#!/usr/bin/env sh
printf 'cargo %s\n' "$*" >> "$LOG"
case "$1" in
    publish)
        for crate; do :; done
        printf '%s %s\n' "$crate" "${PUBLISHED_AS:-same}" >> "$STATES"
        ;;
    package)
        # What `cargo package` writes: the crate each `-p` names, with the content of the crate the release
        # built, except for the crates of $REPACKED_DIFFERENTLY.
        mkdir -p "${CARGO_TARGET_DIR:-target}/package"
        while [ "$#" -gt 0 ]; do
            if [ "$1" = -p ]; then
                case " ${REPACKED_DIFFERENTLY:-} " in
                    *" $2 "*) printf 'repacked %s' "$2" > "${CARGO_TARGET_DIR:-target}/package/$2-0.1.0.crate" ;;
                    *) printf 'packed %s' "$2" > "${CARGO_TARGET_DIR:-target}/package/$2-0.1.0.crate" ;;
                esac
            fi
            shift
        done
        ;;
esac
STANDIN
chmod +x "$work/bin/cargo"
cat > "$work/bin/curl" <<'STANDIN'
#!/usr/bin/env sh
printf 'curl %s\n' "$*" >> "$LOG"
case "$*" in
    *publisher/upload*) echo "deployment-1" ;;
    *publisher/deployment/*) ;;
    *publisher/status*)
        state=$(sed -n '1p' "$CURL_STATES")
        sed -i.bak '1d' "$CURL_STATES" && rm -f "$CURL_STATES.bak"
        printf '{"deploymentId":"deployment-1","deploymentState":"%s"}' "$state"
        ;;
esac
STANDIN
chmod +x "$work/bin/curl"
# PyPI holds files, not packages: a release can have its wheel public and its sdist missing, so the stand-in
# answers per file, as registry_state.py's `_pypi` does, and a case scripts a state per file name.
# The dry run of the Maven publication makes a key and verifies with it; the cases of its counting are about the
# count, so gpg answers without a keyring.
cat > "$work/bin/gpg" <<'STANDIN'
#!/usr/bin/env sh
printf 'gpg %s\n' "$*" >> "$LOG"
case "$*" in
    *--export-secret-keys*) echo "-----BEGIN PGP PRIVATE KEY BLOCK-----" ;;
    *--export*) echo "-----BEGIN PGP PUBLIC KEY BLOCK-----" ;;
esac
STANDIN
chmod +x "$work/bin/gpg"
cat > "$work/state" <<'STANDIN'
#!/usr/bin/env sh
registry=$1
case "$registry" in
    maven) package=$3 ;;
    pypi) package=$(basename "$4") ;;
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

# The push of the tag v0.1.0 by the maintainer, and every credential the publishing steps read: the short-lived
# token the crates.io action minted, the OIDC of the job (npm and PyPI trust it and hold no token), and the Maven
# Central user token, the one secret of the release environment a script reads.
as_the_tag() {
    export GITHUB_EVENT_NAME=push GITHUB_REF_TYPE=tag GITHUB_REF_NAME=v0.1.0
    export CARGO_REGISTRY_TOKEN=cargo-secret
    export ACTIONS_ID_TOKEN_REQUEST_URL=https://oidc.invalid/token ACTIONS_ID_TOKEN_REQUEST_TOKEN=oidc-secret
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

check_says() {
    cases=$((cases + 1))
    case "$output" in
        *"$2"*) ;;
        *)
            fail "$1: the output does not say
$2
it was
$output"
            ;;
    esac
}

no_tag_env() {
    unset GITHUB_EVENT_NAME GITHUB_REF_TYPE GITHUB_REF_NAME CARGO_REGISTRY_TOKEN NODE_AUTH_TOKEN NPM_TOKEN NPM_VERSION
    unset ACTIONS_ID_TOKEN_REQUEST_URL ACTIONS_ID_TOKEN_REQUEST_TOKEN
    unset CENTRAL_USERNAME CENTRAL_PASSWORD GITHUB_OUTPUT GITHUB_SHA
}

# --- every script refuses to publish unless the tag v<version> is pushed, and asks no registry before refusing

for script in "publish-crates.sh publish dist" "publish-npm.sh publish dist" "publish-pypi.sh publish dist" \
    "publish-maven.sh validate dist" "publish-maven.sh publish dist" "publish-image.sh publish" "preflight.sh check"; do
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
fixture maven_validate_no_password
run maven_validate_no_password publish-maven.sh validate dist
check_status maven_validate_no_password 3
check_output maven_validate_no_password "release: refusing to publish: CENTRAL_PASSWORD is not set"
check_log maven_validate_no_password maven_validate_no_password ""

# --- crates

# The crates the release built, which are what the registry is asked to hold: a file per crate in dist.
built_crates() {
    for built in ostrel-gateway-proto ostrel-codegen ostrel-sdk; do
        printf 'packed %s' "$built" > "$work/$1/dist/$built-0.1.0.crate"
    done
}

no_tag_env
as_the_tag
fixture crates_free
built_crates crates_free
run crates_free publish-crates.sh publish dist
check_status crates_free 0
check_log crates_free crates_free "state crates ostrel-gateway-proto
state crates ostrel-codegen
state crates ostrel-sdk
cargo package --locked --no-verify -p ostrel-gateway-proto -p ostrel-codegen -p ostrel-sdk
cargo publish --locked --no-verify -p ostrel-gateway-proto
cargo publish --locked --no-verify -p ostrel-codegen
cargo publish --locked --no-verify -p ostrel-sdk
state crates ostrel-gateway-proto
state crates ostrel-codegen
state crates ostrel-sdk"
check_output crates_free "plan: crates ostrel-gateway-proto 0.1.0 is free: it would be published
plan: crates ostrel-codegen 0.1.0 is free: it would be published
plan: crates ostrel-sdk 0.1.0 is free: it would be published"

no_tag_env
as_the_tag
fixture crates_half_done
built_crates crates_half_done
printf 'ostrel-gateway-proto same\n' > "$work/crates_half_done/states"
run crates_half_done publish-crates.sh publish dist
check_status crates_half_done 0
check_log crates_half_done crates_half_done "state crates ostrel-gateway-proto
state crates ostrel-codegen
state crates ostrel-sdk
cargo package --locked --no-verify -p ostrel-codegen -p ostrel-sdk
cargo publish --locked --no-verify -p ostrel-codegen
cargo publish --locked --no-verify -p ostrel-sdk
state crates ostrel-codegen
state crates ostrel-sdk"

no_tag_env
as_the_tag
fixture crates_differ_after
built_crates crates_differ_after
PUBLISHED_AS=different
export PUBLISHED_AS
run crates_differ_after publish-crates.sh publish dist
unset PUBLISHED_AS
check_status crates_differ_after 1
cases=$((cases + 1))
case "$output" in
    *"publish-crates: ostrel-gateway-proto 0.1.0 is on the registry with other content than the crate the release checked"*) ;;
    *) fail "crates_differ_after: the output was $output" ;;
esac

# The crates are packed again to be published, and what cargo would send is checked before anything is: a crate
# that packs to other bytes than the one the release built and installed stops the publication with both digests,
# whichever of the three it is, and nothing is sent.
sha256_of() {
    printf '%s' "$1" | python3 -I -c 'import hashlib, sys; print(hashlib.sha256(sys.stdin.buffer.read()).hexdigest())'
}
for crate in ostrel-gateway-proto ostrel-codegen ostrel-sdk; do
    no_tag_env
    as_the_tag
    fixture "crates_repacked_$crate"
    built_crates "crates_repacked_$crate"
    REPACKED_DIFFERENTLY=$crate
    export REPACKED_DIFFERENTLY
    run "crates_repacked_$crate" publish-crates.sh publish dist
    unset REPACKED_DIFFERENTLY
    check_status "crates_repacked_$crate" 1
    check_output "crates_repacked_$crate" "plan: crates ostrel-gateway-proto 0.1.0 is free: it would be published
plan: crates ostrel-codegen 0.1.0 is free: it would be published
plan: crates ostrel-sdk 0.1.0 is free: it would be published
publish-crates: $crate 0.1.0 packs again to sha256:$(sha256_of "repacked $crate"), not sha256:$(sha256_of "packed $crate") of the crate the release checked; nothing was sent"
    check_log "crates_repacked_$crate" "crates_repacked_$crate" "state crates ostrel-gateway-proto
state crates ostrel-codegen
state crates ostrel-sdk
cargo package --locked --no-verify -p ostrel-gateway-proto -p ostrel-codegen -p ostrel-sdk"
done

no_tag_env
as_the_tag
fixture crates_all_done
built_crates crates_all_done
printf 'ostrel-gateway-proto same\nostrel-codegen same\nostrel-sdk same\n' > "$work/crates_all_done/states"
run crates_all_done publish-crates.sh publish dist
check_status crates_all_done 0
check_log crates_all_done crates_all_done "state crates ostrel-gateway-proto
state crates ostrel-codegen
state crates ostrel-sdk"

no_tag_env
as_the_tag
fixture crates_changed
built_crates crates_changed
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

# --- npm: trusted publishing only; a stored token would take its place, so one is refused

no_tag_env
as_the_tag
fixture npm_free
run npm_free publish-npm.sh publish dist
check_status npm_free 0
check_log npm_free npm_free "npm --version
state npm @naharoo/ostrel-sdk
state npm @naharoo/ostrel-testkit
npm publish dist/naharoo-ostrel-sdk-0.1.0.tgz --access public
npm publish dist/naharoo-ostrel-testkit-0.1.0.tgz --access public"
cases=$((cases + 1))
if grep -q "oidc-secret" "$work/npm_free/log"; then
    fail "npm_free: the OIDC token reached a command line"
fi

no_tag_env
as_the_tag
fixture npm_sdk_done
printf '@naharoo/ostrel-sdk same\n' > "$work/npm_sdk_done/states"
run npm_sdk_done publish-npm.sh publish dist
check_status npm_sdk_done 0
check_log npm_sdk_done npm_sdk_done "npm --version
state npm @naharoo/ostrel-sdk
state npm @naharoo/ostrel-testkit
npm publish dist/naharoo-ostrel-testkit-0.1.0.tgz --access public"

no_tag_env
as_the_tag
fixture npm_changed
printf '@naharoo/ostrel-testkit different\n' > "$work/npm_changed/states"
run npm_changed publish-npm.sh publish dist
check_status npm_changed 1
check_log npm_changed npm_changed "npm --version
state npm @naharoo/ostrel-sdk
state npm @naharoo/ostrel-testkit"

for token in NODE_AUTH_TOKEN NPM_TOKEN npm_config__authToken NPM_CONFIG__AUTH npm_config_always_auth; do
    no_tag_env
    as_the_tag
    export "$token=a-stored-token"
    fixture "npm_stored_$token"
    run "npm_stored_$token" publish-npm.sh publish dist
    unset "$token"
    check_status "npm_stored_$token" 3
    check_output "npm_stored_$token" "release: refusing to publish: $token is set, and this registry publishes by trusted publishing: a stored token would take its place"
    check_log "npm_stored_$token" "npm_stored_$token" ""
done

no_tag_env
as_the_tag
unset ACTIONS_ID_TOKEN_REQUEST_URL
fixture npm_no_oidc
run npm_no_oidc publish-npm.sh publish dist
check_status npm_no_oidc 3
check_output npm_no_oidc "release: refusing to publish: the job has no OIDC token to exchange (ACTIONS_ID_TOKEN_REQUEST_URL is not set): trusted publishing needs id-token: write"
check_log npm_no_oidc npm_no_oidc ""

no_tag_env
as_the_tag
NPM_VERSION=10.9.2
export NPM_VERSION
fixture npm_too_old
run npm_too_old publish-npm.sh publish dist
unset NPM_VERSION
check_status npm_too_old 3
check_output npm_too_old "release: refusing to publish: npm 10.9.2 is older than 11.5.1, the first with trusted publishing"
check_log npm_too_old npm_too_old "npm --version"

no_tag_env
fixture npm_plan
run npm_plan publish-npm.sh plan dist
check_status npm_plan 0
check_log npm_plan npm_plan "state npm @naharoo/ostrel-sdk
state npm @naharoo/ostrel-testkit"

# --- the dry run of the Maven publication verifies a signature of every file that needs one
#
# `package-maven.sh` counted the signatures it verified and printed the count. A tree it found none in — a build
# that signed nothing, a layout its `find` no longer matches — printed "0 signatures verified" and exited 0:
# the reassuring line was the one a failure produced. The count is now compared with the files that must be
# signed, which is what the check was always trusted to mean.

# A staged repository of $2 signed files and $3 unsigned ones, with the checksums Maven Central wants, and no
# Gradle or gpg: `OSTREL_MAVEN_BUILD` stands in for the build, so the case is only about the counting.
maven_tree() {
    staged="$work/$1/staged"
    rm -rf "$staged"
    directory="$staged/io/github/naharoo/ostrel-sdk/0.1.0"
    mkdir -p "$directory"
    number=0
    while [ "$number" -lt "$2" ]; do
        number=$((number + 1))
        printf 'artefact' > "$directory/signed-$number.jar"
        printf -- '-----BEGIN PGP SIGNATURE-----\n' > "$directory/signed-$number.jar.asc"
        printf 'deadbeef' > "$directory/signed-$number.jar.sha256"
    done
    number=0
    while [ "$number" -lt "$3" ]; do
        number=$((number + 1))
        printf 'artefact' > "$directory/unsigned-$number.jar"
    done
}

no_tag_env
fixture maven_every_file_signed
maven_tree maven_every_file_signed 3 0
OSTREL_MAVEN_BUILD=true
export OSTREL_MAVEN_BUILD
run maven_every_file_signed package-maven.sh staged
check_status maven_every_file_signed 0
check_says maven_every_file_signed "package-maven: 3 of 3 files that must be signed have a signature verified against the key of this run"

# The shape the old check could not see: nothing was signed at all.
no_tag_env
fixture maven_nothing_signed
maven_tree maven_nothing_signed 0 2
run maven_nothing_signed package-maven.sh staged
check_status maven_nothing_signed 1
check_says maven_nothing_signed "package-maven: 0 of 2 files that must be signed have a signature"

# The purest shape of all: a build that produced nothing. Verifying every signature found is no check at all
# when there is nothing to find.
no_tag_env
fixture maven_built_nothing
maven_tree maven_built_nothing 0 0
run maven_built_nothing package-maven.sh staged
check_status maven_built_nothing 1
check_says maven_built_nothing "package-maven: 0 of 0 files that must be signed have a signature"

# Gradle's own index of the file repository is signed by nothing, and is not an artefact of the release.
no_tag_env
fixture maven_with_gradle_metadata
maven_tree maven_with_gradle_metadata 2 0
printf 'index' > "$work/maven_with_gradle_metadata/staged/io/github/naharoo/ostrel-sdk/maven-metadata.xml"
run maven_with_gradle_metadata package-maven.sh staged
check_status maven_with_gradle_metadata 0
check_says maven_with_gradle_metadata "package-maven: 2 of 2 files that must be signed have a signature"

# And the shape between them: a file the build left unsigned beside files it signed.
no_tag_env
fixture maven_one_file_unsigned
maven_tree maven_one_file_unsigned 2 1
run maven_one_file_unsigned package-maven.sh staged
unset OSTREL_MAVEN_BUILD
check_status maven_one_file_unsigned 1
check_says maven_one_file_unsigned "package-maven: 2 of 3 files that must be signed have a signature"

# --- npm: the dry run of the publication, on the very tarballs the release would send

no_tag_env
fixture npm_dry_run
run npm_dry_run dry-run-npm.sh dist
check_status npm_dry_run 0
check_log npm_dry_run npm_dry_run "npm publish $work/npm_dry_run/dist/naharoo-ostrel-sdk-0.1.0.tgz --access public --dry-run
npm publish $work/npm_dry_run/dist/naharoo-ostrel-testkit-0.1.0.tgz --access public --dry-run"
check_says npm_dry_run "dry-run-npm: @naharoo/ostrel-sdk@0.1.0 would be published, with the tag latest and public access"
check_says npm_dry_run "dry-run-npm: @naharoo/ostrel-testkit@0.1.0 would be published, with the tag latest and public access"

# A tarball npm reads as another package, or another version, than the release promises.
no_tag_env
fixture npm_dry_run_of_another_package
NPM_REPORTS="@naharoo/ostrel-sdk@0.0.1"
export NPM_REPORTS
run npm_dry_run_of_another_package dry-run-npm.sh dist
unset NPM_REPORTS
check_status npm_dry_run_of_another_package 1
check_says npm_dry_run_of_another_package "dry-run-npm: the dry run of @naharoo/ostrel-sdk does not say '+ @naharoo/ostrel-sdk@0.1.0'"

# A package npm would publish privately, or under another tag, is not the publication the release promises.
no_tag_env
fixture npm_dry_run_not_public
NPM_ACCESS="tag latest and restricted access"
export NPM_ACCESS
run npm_dry_run_not_public dry-run-npm.sh dist
unset NPM_ACCESS
check_status npm_dry_run_not_public 1
check_says npm_dry_run_not_public "does not say 'tag latest and public access'"

# --- PyPI: the script decides per file, stages the files that are free, and says so in the file the workflow
# reads. PyPI refuses a file it already holds, so a release whose wheel is public and whose sdist is not can only
# be completed by uploading the sdist alone.

the_wheel=ostrel-0.1.0-py3-none-any.whl
the_sdist=ostrel-0.1.0.tar.gz

# What the publishing step would send, one file a line.
check_uploads() {
    cases=$((cases + 1))
    directory=$(sed -n 's/^packages-dir=//p' "$work/$1/output")
    if [ -z "$directory" ] || [ ! -d "$directory" ]; then
        fail "$1: the decision named no directory of files to upload"
        return
    fi
    actual=$(find "$directory" -mindepth 1 -maxdepth 1 -exec basename {} \; | sort | tr '\n' ' ')
    if [ "$actual" != "$2" ]; then
        fail "$1: the step would upload '$actual', expected '$2'"
    fi
}

no_tag_env
as_the_tag
fixture pypi_free
printf 'x' > "$work/pypi_free/dist/$the_wheel"
printf 'x' > "$work/pypi_free/dist/$the_sdist"
GITHUB_OUTPUT="$work/pypi_free/output"
export GITHUB_OUTPUT
run pypi_free publish-pypi.sh publish dist
check_status pypi_free 0
check_log pypi_free pypi_free "state pypi $the_wheel
state pypi $the_sdist"
check_says pypi_free "publish-pypi: skip=false"
check_uploads pypi_free "$the_wheel $the_sdist "

no_tag_env
as_the_tag
fixture pypi_done
printf 'x' > "$work/pypi_done/dist/$the_wheel"
printf 'x' > "$work/pypi_done/dist/$the_sdist"
printf '%s same\n%s same\n' "$the_wheel" "$the_sdist" > "$work/pypi_done/states"
GITHUB_OUTPUT="$work/pypi_done/output"
export GITHUB_OUTPUT
run pypi_done publish-pypi.sh publish dist
check_status pypi_done 0
check_says pypi_done "publish-pypi: skip=true"

# The half-finished release the operations guide tells an operator to re-run: PyPI holds the wheel and not the
# sdist. Sending both again is refused by PyPI for the wheel, so only the sdist goes.
no_tag_env
as_the_tag
fixture pypi_half_done
printf 'x' > "$work/pypi_half_done/dist/$the_wheel"
printf 'x' > "$work/pypi_half_done/dist/$the_sdist"
printf '%s same\n' "$the_wheel" > "$work/pypi_half_done/states"
GITHUB_OUTPUT="$work/pypi_half_done/output"
export GITHUB_OUTPUT
run pypi_half_done publish-pypi.sh publish dist
check_status pypi_half_done 0
check_says pypi_half_done "publish-pypi: skip=false"
check_uploads pypi_half_done "$the_sdist "

# And the other way round, so that neither file is the one the script happens to handle.
no_tag_env
as_the_tag
fixture pypi_half_done_the_other_way
printf 'x' > "$work/pypi_half_done_the_other_way/dist/$the_wheel"
printf 'x' > "$work/pypi_half_done_the_other_way/dist/$the_sdist"
printf '%s same\n' "$the_sdist" > "$work/pypi_half_done_the_other_way/states"
GITHUB_OUTPUT="$work/pypi_half_done_the_other_way/output"
export GITHUB_OUTPUT
run pypi_half_done_the_other_way publish-pypi.sh publish dist
check_status pypi_half_done_the_other_way 0
check_uploads pypi_half_done_the_other_way "$the_wheel "

no_tag_env
as_the_tag
fixture pypi_changed
printf 'x' > "$work/pypi_changed/dist/$the_wheel"
printf 'x' > "$work/pypi_changed/dist/$the_sdist"
printf '%s different\n' "$the_wheel" > "$work/pypi_changed/states"
GITHUB_OUTPUT="$work/pypi_changed/output"
export GITHUB_OUTPUT
run pypi_changed publish-pypi.sh publish dist
check_status pypi_changed 1
cases=$((cases + 1))
if [ -e "$work/pypi_changed/output" ]; then
    fail "pypi_changed: an output was written for a release that stops"
fi

# --- Maven Central: the bundle goes up once, early, to be validated and not published; the last step publishes
# the validated deployment. Each waits for the Portal's answer a bounded number of times.

stage_artefacts() {
    mkdir -p "$work/$1/staging/io/github/naharoo/ostrel-sdk/0.1.0"
    printf 'pom' > "$work/$1/staging/io/github/naharoo/ostrel-sdk/0.1.0/ostrel-sdk-0.1.0.pom"
}

# The line the log holds for a request to the Portal of the case $1: $2 is what comes after `--request POST`.
portal() {
    printf 'curl --fail-with-body --silent --show-error --config %s/%s/curl-config --request POST %s' "$work" "$1" "$2"
}

no_tag_env
as_the_tag
fixture maven_validated
stage_artefacts maven_validated
printf 'VALIDATING\nVALIDATED\n' > "$work/maven_validated/curl-states"
GITHUB_OUTPUT="$work/maven_validated/output"
export GITHUB_OUTPUT
run maven_validated publish-maven.sh validate staging
check_status maven_validated 0
check_log maven_validated maven_validated "state maven ostrel-sdk
state maven ostrel-testkit
curl --fail-with-body --silent --show-error --config $work/maven_validated/curl-config --request POST --form bundle=@$work/maven_validated/bundle.zip https://central.sonatype.com/api/v1/publisher/upload?name=ostrel-0.1.0&publishingType=USER_MANAGED
$(portal maven_validated 'https://central.sonatype.com/api/v1/publisher/status?id=deployment-1')
sleep 0
$(portal maven_validated 'https://central.sonatype.com/api/v1/publisher/status?id=deployment-1')"
cases=$((cases + 1))
if [ "$(cat "$work/maven_validated/output")" != "deployment=deployment-1" ]; then
    fail "maven_validated: the output file says $(cat "$work/maven_validated/output")"
fi
cases=$((cases + 1))
if [ -e "$work/maven_validated/curl-config" ]; then
    fail "maven_validated: the curl configuration with the token was left behind"
fi
cases=$((cases + 1))
if grep -q "portal-secret" "$work/maven_validated/log"; then
    fail "maven_validated: the token reached a command line"
fi
cases=$((cases + 1))
if [ "$(unzip -Z1 "$work/maven_validated/bundle.zip")" != "io/github/naharoo/ostrel-sdk/0.1.0/ostrel-sdk-0.1.0.pom" ]; then
    fail "maven_validated: the bundle does not hold the staged files"
fi
unset GITHUB_OUTPUT

no_tag_env
as_the_tag
fixture maven_validation_fails
stage_artefacts maven_validation_fails
printf 'VALIDATING\nFAILED\n' > "$work/maven_validation_fails/curl-states"
run maven_validation_fails publish-maven.sh validate staging
check_status maven_validation_fails 1

no_tag_env
as_the_tag
fixture maven_never_validated
stage_artefacts maven_never_validated
printf 'PENDING\nPENDING\nPENDING\nPENDING\nPENDING\n' > "$work/maven_never_validated/curl-states"
OSTREL_CENTRAL_POLLS=3
export OSTREL_CENTRAL_POLLS
run maven_never_validated publish-maven.sh validate staging
unset OSTREL_CENTRAL_POLLS
check_status maven_never_validated 1
cases=$((cases + 1))
polls=$(grep -c 'publisher/status' "$work/maven_never_validated/log")
if [ "$polls" != 3 ]; then
    fail "maven_never_validated: the Portal was asked $polls times, expected 3"
fi

no_tag_env
as_the_tag
fixture maven_validate_done
stage_artefacts maven_validate_done
printf 'ostrel-sdk same\nostrel-testkit same\n' > "$work/maven_validate_done/states"
GITHUB_OUTPUT="$work/maven_validate_done/output"
export GITHUB_OUTPUT
run maven_validate_done publish-maven.sh validate staging
check_status maven_validate_done 0
check_log maven_validate_done maven_validate_done "state maven ostrel-sdk
state maven ostrel-testkit"
cases=$((cases + 1))
if [ "$(cat "$work/maven_validate_done/output")" != "deployment=" ]; then
    fail "maven_validate_done: the output file says $(cat "$work/maven_validate_done/output")"
fi
unset GITHUB_OUTPUT

no_tag_env
as_the_tag
fixture maven_validate_changed
stage_artefacts maven_validate_changed
printf 'ostrel-testkit different\n' > "$work/maven_validate_changed/states"
run maven_validate_changed publish-maven.sh validate staging
check_status maven_validate_changed 1
check_log maven_validate_changed maven_validate_changed "state maven ostrel-sdk
state maven ostrel-testkit"

no_tag_env
as_the_tag
fixture maven_half_published
stage_artefacts maven_half_published
printf 'ostrel-sdk same\n' > "$work/maven_half_published/states"
run maven_half_published publish-maven.sh validate staging
check_status maven_half_published 1
cases=$((cases + 1))
case "$output" in
    *"publish-maven: io.github.naharoo:ostrel-sdk is published and ostrel-testkit is not: a deployment is atomic, so a release cannot have done that"*) ;;
    *) fail "maven_half_published: the output was $output" ;;
esac
check_log maven_half_published maven_half_published "state maven ostrel-sdk
state maven ostrel-testkit"

# the last step: the deployment the early step validated is published, and nothing else is ever sent

no_tag_env
as_the_tag
OSTREL_DEPLOYMENT=deployment-1
export OSTREL_DEPLOYMENT
fixture maven_final
stage_artefacts maven_final
printf 'VALIDATED\nPUBLISHING\nPUBLISHED\n' > "$work/maven_final/curl-states"
run maven_final publish-maven.sh publish staging
check_status maven_final 0
check_log maven_final maven_final "state maven ostrel-sdk
state maven ostrel-testkit
$(portal maven_final 'https://central.sonatype.com/api/v1/publisher/status?id=deployment-1')
$(portal maven_final 'https://central.sonatype.com/api/v1/publisher/deployment/deployment-1')
$(portal maven_final 'https://central.sonatype.com/api/v1/publisher/status?id=deployment-1')
sleep 0
$(portal maven_final 'https://central.sonatype.com/api/v1/publisher/status?id=deployment-1')"
cases=$((cases + 1))
if [ -e "$work/maven_final/curl-config" ]; then
    fail "maven_final: the curl configuration with the token was left behind"
fi

fixture maven_final_not_validated
stage_artefacts maven_final_not_validated
printf 'FAILED\n' > "$work/maven_final_not_validated/curl-states"
run maven_final_not_validated publish-maven.sh publish staging
check_status maven_final_not_validated 1
cases=$((cases + 1))
if grep -q 'publisher/deployment/' "$work/maven_final_not_validated/log"; then
    fail "maven_final_not_validated: a deployment that is not VALIDATED was published"
fi

fixture maven_final_already_published
stage_artefacts maven_final_already_published
printf 'PUBLISHED\n' > "$work/maven_final_already_published/curl-states"
run maven_final_already_published publish-maven.sh publish staging
check_status maven_final_already_published 0
cases=$((cases + 1))
if grep -q 'publisher/deployment/' "$work/maven_final_already_published/log"; then
    fail "maven_final_already_published: a published deployment was published again"
fi

fixture maven_final_never_done
stage_artefacts maven_final_never_done
printf 'VALIDATED\nPUBLISHING\nPUBLISHING\nPUBLISHING\nPUBLISHING\n' > "$work/maven_final_never_done/curl-states"
OSTREL_CENTRAL_POLLS=3
export OSTREL_CENTRAL_POLLS
run maven_final_never_done publish-maven.sh publish staging
unset OSTREL_CENTRAL_POLLS
check_status maven_final_never_done 1
cases=$((cases + 1))
polls=$(grep -c 'publisher/status' "$work/maven_final_never_done/log")
if [ "$polls" != 4 ]; then
    fail "maven_final_never_done: the Portal was asked $polls times, expected 4 (one before, three after)"
fi

unset OSTREL_DEPLOYMENT
fixture maven_final_no_deployment
stage_artefacts maven_final_no_deployment
run maven_final_no_deployment publish-maven.sh publish staging
check_status maven_final_no_deployment 1
cases=$((cases + 1))
case "$output" in
    *"publish-maven: there is no validated deployment to publish"*) ;;
    *) fail "maven_final_no_deployment: the output was $output" ;;
esac
cases=$((cases + 1))
if grep -q curl "$work/maven_final_no_deployment/log"; then
    fail "maven_final_no_deployment: the Portal was asked without a deployment"
fi

fixture maven_final_done
stage_artefacts maven_final_done
printf 'ostrel-sdk same\nostrel-testkit same\n' > "$work/maven_final_done/states"
run maven_final_done publish-maven.sh publish staging
check_status maven_final_done 0
check_log maven_final_done maven_final_done "state maven ostrel-sdk
state maven ostrel-testkit"

no_tag_env
as_the_tag
fixture maven_final_changed
stage_artefacts maven_final_changed
printf 'ostrel-testkit different\n' > "$work/maven_final_changed/states"
OSTREL_DEPLOYMENT=deployment-1
export OSTREL_DEPLOYMENT
run maven_final_changed publish-maven.sh publish staging
unset OSTREL_DEPLOYMENT
check_status maven_final_changed 1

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
