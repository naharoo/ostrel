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

# Prints free, same or different for a version of a package in its registry (see registry_state.py), and
# stops the script with status 2 when the registry cannot tell.
registry_state() {
    if [ -n "${OSTREL_REGISTRY_STATE:-}" ]; then
        "$OSTREL_REGISTRY_STATE" "$@" || exit 2
    else
        python3 -I "$release_here/registry_state.py" "$@" || exit 2
    fi
}

# The modes of a publishing script. `plan` reads each registry and prints what `publish` would do, writing
# nothing; `publish` does it, and only on the push of a version tag.
require_mode() {
    case "$1" in
        plan | publish) ;;
        *)
            echo "usage: $0 <plan|publish> ..." >&2
            exit 64
            ;;
    esac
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
