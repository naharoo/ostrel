#!/usr/bin/env sh
# The dry run of the Maven publication: builds the artefacts as build-maven.sh does, signed with a key generated
# for this run in a keyring of its own, then checks every signature against the public half of that key. The real
# key never enters a dry run. Sends nothing anywhere.
# Usage: scripts/release/package-maven.sh <output directory>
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
sh "$here/build-maven.sh" "$out"

verifier=$(mktemp -d)
trap 'rm -rf "$keys" "$verifier"' EXIT INT TERM
chmod 700 "$verifier"
gpg --homedir "$keys" --batch --quiet --armor --export | gpg --homedir "$verifier" --batch --quiet --import
signatures=0
for signature in $(find "$out" -name '*.asc' | sort); do
    gpg --homedir "$verifier" --batch --quiet --verify "$signature" "${signature%.asc}"
    signatures=$((signatures + 1))
done
echo "package-maven: $signatures signatures verified against the key of this run"
