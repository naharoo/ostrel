#!/usr/bin/env sh
# Resolves the test kit of a release, and the SDK it depends on, from the staged file repository: what a consumer
# of Maven Central would resolve, from the files that would be sent. The consumer build is maven-consumer.sh's,
# the one the post-publish check uses against the real Maven Central. Sends nothing anywhere.
# Usage: scripts/release/install-maven.sh <staging repository>
set -eu

here=$(cd "$(dirname "$0")" && pwd)
exec sh "$here/maven-consumer.sh" "the staged files" \
    "${1:?usage: install-maven.sh <staging repository>}"
