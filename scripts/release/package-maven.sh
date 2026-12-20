#!/usr/bin/env sh
# The dry run of the Maven publication: builds the artefacts as build-maven.sh does, signed with a key generated
# for this run in a keyring of its own, then checks every signature against the public half of that key. The real
# key never enters a dry run. Sends nothing anywhere.
#
# The count of signatures verified is compared with the count of files that must be signed, because a check that
# verifies every signature it finds passes a tree it finds none in: a build that signed nothing, or a layout the
# `find` no longer matches, printed a reassuring line and exited 0.
#
# Usage: scripts/release/package-maven.sh <output directory>
# OSTREL_MAVEN_BUILD names the command that builds the artefacts, so that the test of the counting reaches no
# Gradle.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
out=${1:?usage: package-maven.sh <output directory>}
keys=$(mktemp -d)
trap 'rm -rf "$keys"' EXIT INT TERM
chmod 700 "$keys"

# The key has a passphrase, as the key of the release has, so that the dry run signs the way the release does.
passphrase='a passphrase of the dry run'
gpg --homedir "$keys" --batch --quiet --pinentry-mode loopback --passphrase "$passphrase" \
    --quick-generate-key 'Ostrel dry run <dry-run@ostrel.invalid>' rsa3072 sign never
OSTREL_SIGNING_KEY=$(gpg --homedir "$keys" --batch --quiet --pinentry-mode loopback --passphrase "$passphrase" \
    --armor --export-secret-keys)
OSTREL_SIGNING_PASSWORD=$passphrase
export OSTREL_SIGNING_KEY OSTREL_SIGNING_PASSWORD
if [ -n "${OSTREL_MAVEN_BUILD:-}" ]; then
    "$OSTREL_MAVEN_BUILD" "$out"
else
    sh "$here/build-maven.sh" "$out"
fi

verifier=$(mktemp -d)
trap 'rm -rf "$keys" "$verifier"' EXIT INT TERM
chmod 700 "$verifier"
gpg --homedir "$keys" --batch --quiet --armor --export | gpg --homedir "$verifier" --batch --quiet --import
signatures=0
for signature in $(find "$out" -name '*.asc' | sort); do
    gpg --homedir "$verifier" --batch --quiet --verify "$signature" "${signature%.asc}"
    signatures=$((signatures + 1))
done
# Every file of the deployment is signed, the signatures and the checksums themselves aside. The files counted
# are the ones central_bundle.py would send and not the ones the directory holds, so that a file staged but
# never deployed is not asked for a signature, and no file that is deployed can escape the count.
signable=$(python3 -I "$here/central_bundle.py" --list "$out" io.github.naharoo \
    | grep -cvE '\.(asc|md5|sha1|sha256|sha512)$' || true)
counted="$signatures of $signable files that must be signed have a signature verified against the key of this run"
if [ "$signable" -eq 0 ] || [ "$signatures" != "$signable" ]; then
    echo "package-maven: $counted" >&2
    exit 1
fi
echo "package-maven: $counted"
