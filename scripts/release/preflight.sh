#!/usr/bin/env sh
# Checks every credential and every name before anything is published, so that a wrong credential or a missing
# trusted publisher fails here and not after a version number is burnt: that crates.io and npm each accept the
# OIDC token of this workflow (the exchange publishing makes, without publishing), that the crates and the npm
# packages exist, that the Central Portal accepts the user token, and that the signing key signs with its
# passphrase. It publishes nothing anywhere. Every problem is printed, and never a secret.
# Usage: scripts/release/preflight.sh check
# Runs only on the push of the tag v<version>, in a job with `id-token: write`, and reads CENTRAL_USERNAME,
# CENTRAL_PASSWORD, OSTREL_SIGNING_KEY and OSTREL_SIGNING_PASSWORD.
set -eu

# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

require_mode "${1:-}" check
require_version_tag_push
python3 -I "$release_here/preflight.py" check "$(release_version)"
