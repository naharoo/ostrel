#!/usr/bin/env sh
# Publishes the Maven artefacts of a release to Maven Central through the Central Portal's publisher API, in two
# steps a long way apart, or says what it would do. Maven Central can never delete or yank a version, so it is
# the last thing a release does, and what it can refuse is learnt first:
#   validate  sends the artefacts (the file repository of the directory: the staging repository of the Gradle
#             build, signed with the release key and checked by artefacts.py) as one bundle that the Portal
#             validates and does not publish (USER_MANAGED), waits, a bounded number of times, for the answer
#             VALIDATED, and writes `deployment=<id>` to the file GITHUB_OUTPUT names (empty when Maven Central
#             already holds this very content);
#   publish   publishes the validated deployment named by OSTREL_DEPLOYMENT, and waits for PUBLISHED.
# A deployment that was validated and never published is dropped in the Portal by hand.
# Usage: scripts/release/publish-maven.sh <plan|validate|publish> <staging repository>
# `validate` and `publish` run only on the push of the tag v<version>, and read CENTRAL_USERNAME and
# CENTRAL_PASSWORD, the user token of the Portal, which reach curl through a configuration file that is removed
# afterwards. OSTREL_CENTRAL_POLLS and OSTREL_POLL_SECONDS bound the wait (60 polls, 20 seconds apart).
set -eu

# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

mode=${1:-}
staging=${2:-}
require_mode "$mode" plan validate publish
version=$(release_version)
group=io.github.naharoo
portal=${OSTREL_CENTRAL_URL:-https://central.sonatype.com}

if [ "$mode" != plan ]; then
    require_version_tag_push
    require_secrets CENTRAL_USERNAME CENTRAL_PASSWORD
fi

failed=0
free_names=""
held_names=""
for artifact in ostrel-sdk ostrel-testkit; do
    state=$(registry_state maven "$group" "$artifact" "$version" "$staging") || exit 2
    plan_line maven "$group:$artifact" "$version" "$state"
    case "$state" in
        free) free_names="${free_names:+$free_names and }$artifact" ;;
        same) held_names="${held_names:+$held_names and }$artifact" ;;
        different) failed=1 ;;
    esac
done
if [ "$failed" != 0 ]; then
    exit 1
fi
if [ -n "$free_names" ] && [ -n "$held_names" ]; then
    echo "publish-maven: $group:$held_names is published and $free_names is not: a deployment is atomic, so a release cannot have done that" >&2
    exit 1
fi
if [ "$mode" = plan ]; then
    exit 0
fi

# A deployment to name in the output of the validation: empty when there is nothing to validate.
write_deployment() {
    if [ -n "${GITHUB_OUTPUT:-}" ]; then
        echo "deployment=$1" >> "$GITHUB_OUTPUT"
    fi
}

if [ -n "$held_names" ]; then
    echo "publish-maven: $held_names of this version is published with this content; nothing to do"
    if [ "$mode" = validate ]; then
        write_deployment ""
    fi
    exit 0
fi

config=${OSTREL_CURL_CONFIG:-$(mktemp)}
bundle_directory=$(mktemp -d)
bundle=${OSTREL_BUNDLE:-$bundle_directory/ostrel-$version.zip}
trap 'rm -rf "$config" "$bundle_directory"' EXIT INT TERM
token=$(printf '%s:%s' "$CENTRAL_USERNAME" "$CENTRAL_PASSWORD" | base64 | tr -d '\n')
(umask 077 && printf 'header = "Authorization: Bearer %s"\n' "$token" > "$config")

# Prints the state the Portal gives a deployment.
deployment_state() {
    answer=$(curl --fail-with-body --silent --show-error --config "$config" \
        --request POST "$portal/api/v1/publisher/status?id=$1")
    printf '%s' "$answer" | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["deploymentState"])'
}

# Polls the deployment $1 until it is in the state $2, at most OSTREL_CENTRAL_POLLS times; a FAILED deployment
# stops it at once.
wait_for() {
    polls=${OSTREL_CENTRAL_POLLS:-60}
    while [ "$polls" -gt 0 ]; do
        current=$(deployment_state "$1")
        echo "publish-maven: deployment $1 is $current"
        if [ "$current" = "$2" ]; then
            return 0
        fi
        if [ "$current" = FAILED ]; then
            echo "publish-maven: the Portal refused deployment $1" >&2
            return 1
        fi
        polls=$((polls - 1))
        sleep "${OSTREL_POLL_SECONDS:-20}"
    done
    echo "publish-maven: deployment $1 did not reach $2 in time" >&2
    return 1
}

if [ "$mode" = validate ]; then
    python3 -I "$release_here/central_bundle.py" "$staging" "$group" "$bundle"
    deployment=$(curl --fail-with-body --silent --show-error --config "$config" \
        --request POST --form "bundle=@$bundle" \
        "$portal/api/v1/publisher/upload?name=ostrel-$version&publishingType=USER_MANAGED")
    deployment=$(printf '%s' "$deployment" | tr -d '"[:space:]')
    case "$deployment" in
        '' | *[!A-Za-z0-9-]*)
            echo "publish-maven: the Portal answered an upload with something that is not a deployment id" >&2
            exit 1
            ;;
    esac
    echo "publish-maven: uploaded the bundle as deployment $deployment (USER_MANAGED)"
    wait_for "$deployment" VALIDATED
    write_deployment "$deployment"
    exit 0
fi

deployment=${OSTREL_DEPLOYMENT:-}
if [ -z "$deployment" ]; then
    echo "publish-maven: there is no validated deployment to publish: the validation names it in OSTREL_DEPLOYMENT" >&2
    exit 1
fi
current=$(deployment_state "$deployment")
echo "publish-maven: deployment $deployment is $current"
case "$current" in
    PUBLISHED) exit 0 ;;
    PUBLISHING) ;;
    VALIDATED)
        curl --fail-with-body --silent --show-error --config "$config" \
            --request POST "$portal/api/v1/publisher/deployment/$deployment"
        ;;
    *)
        echo "publish-maven: deployment $deployment is $current, not VALIDATED: it is not published" >&2
        exit 1
        ;;
esac
wait_for "$deployment" PUBLISHED
