#!/usr/bin/env sh
# Shared by the scripts that publish: what a version tag is, what a registry says about a version, and the
# one place that refuses a write to a registry. Sourced, never run. Run the scripts from the repository root.

release_here=$(cd "$(dirname "$0")" && pwd)

# Prints the workspace version, the one every package of a release carries.
release_version() {
    sh "$release_here/../workspace-version.sh"
}

# Refuses, with exit status 3, unless this is the push of the tag `v<workspace version>`. A run by hand
# (workflow_dispatch) never passes, even on a tag, so that a manual run cannot take a version.
require_version_tag_push() {
    if [ "${GITHUB_EVENT_NAME:-}" != push ] || [ "${GITHUB_REF_TYPE:-}" != tag ]; then
        echo "release: refusing to publish: this is not the push of a version tag" >&2
        exit 3
    fi
    expected=v$(release_version)
    if [ "${GITHUB_REF_NAME:-}" != "$expected" ]; then
        echo "release: refusing to publish: the tag ${GITHUB_REF_NAME:-} is not $expected, the version of the workspace" >&2
        exit 3
    fi
}

# Refuses, with exit status 3, when a variable the publishing step reads is unset or empty. Names only; the
# value is never printed.
require_secrets() {
    for secret in "$@"; do
        eval "value=\${$secret:-}"
        if [ -z "$value" ]; then
            echo "release: refusing to publish: $secret is not set" >&2
            exit 3
        fi
    done
}

# Refuses, with exit status 3, when a variable the registry's trusted publishing makes unnecessary is set: a
# stored token that works is how a credential quietly returns, so the script will not publish beside one.
forbid_stored_tokens() {
    for token in "$@"; do
        eval "value=\${$token:-}"
        if [ -n "$value" ]; then
            echo "release: refusing to publish: $token is set, and this registry publishes by trusted publishing: a stored token would take its place" >&2
            exit 3
        fi
    done
}

# Refuses, with exit status 3, when npm would find a credential in its settings: any variable `npm_config_*` that
# names auth or a token, in any case, which npm reads as configuration and would fall back to.
forbid_npm_credential_settings() {
    found=$(env | cut -d= -f1 | grep -iE '^npm_config_.*(auth|token)' | head -n 1 || true)
    if [ -n "$found" ]; then
        echo "release: refusing to publish: $found is set, and this registry publishes by trusted publishing: a stored token would take its place" >&2
        exit 3
    fi
}

# Refuses, with exit status 3, unless the job can ask GitHub for an OIDC token, which only a job with
# `id-token: write` can: the registries of trusted publishing take nothing else.
require_oidc() {
    for variable in ACTIONS_ID_TOKEN_REQUEST_URL ACTIONS_ID_TOKEN_REQUEST_TOKEN; do
        eval "value=\${$variable:-}"
        if [ -z "$value" ]; then
            echo "release: refusing to publish: the job has no OIDC token to exchange ($variable is not set): trusted publishing needs id-token: write" >&2
            exit 3
        fi
    done
}

# Refuses, with exit status 3, unless the npm on the PATH is $1 or later.
require_npm_at_least() {
    found=$(npm --version)
    if ! python3 -I -c '
import sys
def numbers(text):
    return tuple(int(part) for part in text.split("-")[0].split("."))
sys.exit(0 if numbers(sys.argv[1]) >= numbers(sys.argv[2]) else 1)
' "$found" "$1"; then
        echo "release: refusing to publish: npm $found is older than $1, the first with trusted publishing" >&2
        exit 3
    fi
}

# Prints free, same or different for a version of a package in its registry (see registry_state.py), and
# stops the script with status 2 when the registry cannot tell.
registry_state() {
    if [ -n "${OSTREL_REGISTRY_STATE:-}" ]; then
        "$OSTREL_REGISTRY_STATE" "$@" || exit 2
    else
        python3 -I "$release_here/registry_state.py" "$@" || exit 2
    fi
}

# The modes of a publishing script, named after the mode: the modes a script has are the ones it is given to
# check. `plan` reads each registry and prints what `publish` would do, writing nothing; every other mode does
# something, and only on the push of a version tag.
require_mode() {
    mode_given=$1
    shift
    for mode_allowed in "$@"; do
        if [ "$mode_given" = "$mode_allowed" ]; then
            return 0
        fi
    done
    modes=$(printf '%s|' "$@")
    echo "usage: $0 <${modes%|}> ..." >&2
    exit 64
}

# Prints the line of the plan of one package: its registry, its name, its version and its state.
plan_line() {
    case "$4" in
        free) echo "plan: $1 $2 $3 is free: it would be published" ;;
        same) echo "plan: $1 $2 $3 is published with this content: it would be skipped" ;;
        different)
            echo "plan: $1 $2 $3 is published with other content: the release would fail" >&2
            ;;
        *)
            echo "plan: $1 $2 $3: unknown state '$4'" >&2
            exit 2
            ;;
    esac
}

# The SHA-256 of the file $1, in lower-case hexadecimal.
sha256_of() {
    python3 -I -c 'import hashlib, sys; print(hashlib.sha256(open(sys.argv[1], "rb").read()).hexdigest())' "$1"
}
