#!/usr/bin/env sh
# Builds the Maven artefacts of a release (the jars, the sources and javadoc jars, the POMs and their Gradle
# metadata) into a file repository, signed with the key of OSTREL_SIGNING_KEY (an armoured private key, with the
# passphrase of OSTREL_SIGNING_PASSWORD), and checks what is in it. Sends nothing anywhere: the repository is a
# directory. The dry run signs with a key made for the purpose (package-maven.sh); the release, with the real one.
# Usage: scripts/release/build-maven.sh <output directory>
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
case ${1:?usage: build-maven.sh <output directory>} in
    /*) out=$1 ;;
    *) out=$PWD/$1 ;;
esac
version=$(cd "$root" && sh scripts/workspace-version.sh)
: "${OSTREL_SIGNING_KEY:?OSTREL_SIGNING_KEY is not set: a publication is signed or not written}"

rm -rf "$out"
mkdir -p "$out"
(cd "$root/sdks/java" && ./gradlew --warning-mode=fail "-PstagingDirectory=$out" publishAllPublicationsToStagingRepository)
python3 -I "$here/artefacts.py" maven "$out" --version "$version" --names ostrel-sdk,ostrel-testkit
