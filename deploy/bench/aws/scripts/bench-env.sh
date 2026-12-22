#!/usr/bin/env sh
# Prints the lines that put the harness's inputs in the environment of the shell that evaluates them:
#
#   eval "$(bench-env)"
#
# The client secrets and the harness's Backend URL are read from Secrets Manager with the host's own role and live in
# that shell only. The bench-admin URL is not among them: the reset reads it for itself, so the harness never holds it.
set -eu

# shellcheck source=/dev/null # written by cloud-init; the file is a variable only for the test
. "${BENCH_ENV_FILE:-/etc/ostrel-bench/bench.env}"

fail() {
    echo "bench-env: $*" >&2
    exit 1
}

# A substitution inside the arguments of printf does not end the script when it fails, so each secret is read into a
# variable first, where a failure ends the script, and an empty one is refused: no line is printed unless all three are
# read.
secret() {
    value=$(aws secretsmanager get-secret-value --region "$BENCH_REGION" --secret-id "$1" --query SecretString --output text) \
        || fail "the secret $1 could not be read from Secrets Manager"
    [ -n "$value" ] || fail "the secret $1 is empty"
    printf '%s' "$value"
}

quoted() {
    printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"
}

runner_url=$(secret "$BENCH_RUNNER_URL_SECRET") || exit 1
client_secret=$(secret "$BENCH_CLIENT_SECRET_SECRET") || exit 1
admin_client_secret=$(secret "$BENCH_ADMIN_CLIENT_SECRET_SECRET") || exit 1

printf 'export OSTREL_BENCH_RUNNER_URL=%s\n' "$(quoted "$runner_url")"
printf 'export OSTREL_BENCH_CLIENT_SECRET=%s\n' "$(quoted "$client_secret")"
printf 'export OSTREL_BENCH_ADMIN_CLIENT_SECRET=%s\n' "$(quoted "$admin_client_secret")"
