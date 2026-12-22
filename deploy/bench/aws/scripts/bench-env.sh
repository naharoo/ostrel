#!/usr/bin/env sh
# Prints the lines that put the harness's inputs in the environment of the shell that evaluates them:
#
#   eval "$(bench-env)"
#
# The client secrets and the harness's Backend URL are read from Secrets Manager with the host's own role and live in
# that shell only. The bench-admin URL is not among them: the reset reads it for itself, so the harness never holds it.
set -eu

# shellcheck source=/dev/null # written by cloud-init
. /etc/ostrel-bench/bench.env

secret() {
    aws secretsmanager get-secret-value --region "$BENCH_REGION" --secret-id "$1" --query SecretString --output text
}

quoted() {
    printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"
}

printf 'export OSTREL_BENCH_RUNNER_URL=%s\n' "$(quoted "$(secret "$BENCH_RUNNER_URL_SECRET")")"
printf 'export OSTREL_BENCH_CLIENT_SECRET=%s\n' "$(quoted "$(secret "$BENCH_CLIENT_SECRET_SECRET")")"
printf 'export OSTREL_BENCH_ADMIN_CLIENT_SECRET=%s\n' "$(quoted "$(secret "$BENCH_ADMIN_CLIENT_SECRET_SECRET")")"
