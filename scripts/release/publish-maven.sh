#!/usr/bin/env sh
# Publishes the Maven artefacts of a release to Maven Central through the Central Portal's publisher API, or says
# what it would do. The artefacts are the file repository of the directory (the staging repository of the Gradle
# build, signed with the release key and checked by artefacts.py), sent as one bundle. The Portal validates the
# bundle, publishes it, and this script waits, a bounded number of times, for the answer PUBLISHED.
# Usage: scripts/release/publish-maven.sh <plan|publish> <staging repository>
# `publish` runs only on the push of the tag v<version>, and reads CENTRAL_USERNAME and CENTRAL_PASSWORD, the user
# token of the Portal, which reach curl through a configuration file that is removed afterwards. The bundle is
# published without a click unless OSTREL_CENTRAL_PUBLISHING_TYPE is USER_MANAGED. OSTREL_CENTRAL_POLLS and
# OSTREL_POLL_SECONDS bound the wait (60 polls, 20 seconds apart).
set -eu

# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

mode=${1:-}
staging=${2:-}
require_mode "$mode"
version=$(release_version)
group=io.github.naharoo
portal=${OSTREL_CENTRAL_URL:-https://central.sonatype.com}

if [ "$mode" = publish ]; then
    require_version_tag_push
    require_secrets CENTRAL_USERNAME CENTRAL_PASSWORD
fi

failed=0
free=0
for artifact in ostrel-sdk ostrel-testkit; do
    state=$(registry_state maven "$group" "$artifact" "$version" "$staging") || exit 2
    plan_line maven "$group:$artifact" "$version" "$state"
    case "$state" in
        free) free=$((free + 1)) ;;
        different) failed=1 ;;
    esac
done
if [ "$failed" != 0 ]; then
    exit 1
fi
if [ "$mode" = plan ]; then
    exit 0
fi
if [ "$free" = 0 ]; then
    echo "publish-maven: both artefacts are published with this content; nothing to send"
    exit 0
fi

bundle=${OSTREL_BUNDLE:-$(mktemp)}
config=${OSTREL_CURL_CONFIG:-$(mktemp)}
trap 'rm -f "$config"' EXIT INT TERM
python3 -I "$release_here/central_bundle.py" "$staging" "$group" "$bundle"
token=$(printf '%s:%s' "$CENTRAL_USERNAME" "$CENTRAL_PASSWORD" | base64 | tr -d '\n')
(umask 077 && printf 'header = "Authorization: Bearer %s"\n' "$token" > "$config")

kind=${OSTREL_CENTRAL_PUBLISHING_TYPE:-AUTOMATIC}
deployment=$(curl --fail-with-body --silent --show-error --config "$config" \
    --request POST --form "bundle=@$bundle" \
    "$portal/api/v1/publisher/upload?name=ostrel-$version&publishingType=$kind")
echo "publish-maven: uploaded the bundle as deployment $deployment ($kind)"

polls=${OSTREL_CENTRAL_POLLS:-60}
while [ "$polls" -gt 0 ]; do
    answer=$(curl --fail-with-body --silent --show-error --config "$config" \
        --request POST "$portal/api/v1/publisher/status?id=$deployment")
    deployment_state=$(printf '%s' "$answer" | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["deploymentState"])')
    echo "publish-maven: deployment $deployment is $deployment_state"
    case "$deployment_state" in
        PUBLISHED) exit 0 ;;
        FAILED)
            echo "publish-maven: the Portal refused the bundle: $answer" >&2
            exit 1
            ;;
        VALIDATED)
            if [ "$kind" = USER_MANAGED ]; then
                echo "publish-maven: the bundle is valid; publish it in the Portal" >&2
                exit 0
            fi
            ;;
    esac
    polls=$((polls - 1))
    sleep "${OSTREL_POLL_SECONDS:-20}"
done
echo "publish-maven: deployment $deployment did not reach PUBLISHED in time" >&2
exit 1
