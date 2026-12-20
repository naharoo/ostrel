#!/usr/bin/env sh
# What `npm publish` would do with the tarballs of a release, run by `npm publish --dry-run` on the very files
# publish-npm.sh would send, with the very arguments it would send them with. npm reads the tarball the way the
# registry will — the manifest, the name, the version, the files, the access and the tag — and reports it. It
# needs no credential and makes no request: nothing is sent anywhere and no name is taken.
# Usage: scripts/release/dry-run-npm.sh <directory of the .tgz files>
set -eu

here=$(cd "$(dirname "$0")" && pwd)
version=$(sh "$here/../workspace-version.sh")
case ${1:?usage: dry-run-npm.sh <directory of the .tgz files>} in
    /*) tarballs=$1 ;;
    *) tarballs=$PWD/$1 ;;
esac

for package in sdk testkit; do
    name="@naharoo/ostrel-$package"
    # npm writes its report to standard error.
    report=$(npm publish "$tarballs/naharoo-ostrel-$package-$version.tgz" --access public --dry-run 2>&1)
    echo "$report"
    for expected in "+ $name@$version" "tag latest and public access"; do
        case "$report" in
            *"$expected"*) ;;
            *)
                echo "dry-run-npm: the dry run of $name does not say '$expected'" >&2
                exit 1
                ;;
        esac
    done
    echo "dry-run-npm: $name@$version would be published, with the tag latest and public access"
done
