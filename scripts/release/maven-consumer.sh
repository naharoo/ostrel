#!/usr/bin/env sh
# Resolves the test kit of a release, and the SDK it depends on, as a consumer would: a Gradle project of its own
# that declares `io.github.naharoo:ostrel-testkit:<version>` and nothing else, whose runtime classpath must hold
# both Ostrel jars. It must hold more than those two — the Java SDK declares protobuf-java, gRPC, Netty and
# opentelemetry-api, and a consumer resolves all of them — so the check is that the two are present, never that
# nothing else is. Sends nothing anywhere; the resolution itself reads Maven Central.
#
# With a staging repository, the Ostrel artefacts are bound to it and come from nowhere else, so what is checked
# is the files that would be sent; everything they depend on comes from Maven Central, which a consumer declaring
# the staged files alone could not resolve at all. Without one, everything comes from Maven Central.
#
# Resolving may be eventual — a registry serves a version it accepted minutes later — so a caller may run this
# again. What resolved is not eventual: a classpath missing an Ostrel jar exits 4, which says that waiting will
# not change the answer, where any other failure may.
#
# Usage: scripts/release/maven-consumer.sh <what is being resolved> [<staging repository>]
# OSTREL_GRADLEW names the Gradle wrapper, so that the test of this script reaches no network.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
version=$(sh "$here/../workspace-version.sh")
what=${1:?usage: maven-consumer.sh <what is being resolved> [<staging repository>]}
staging=${2:-}
gradlew=${OSTREL_GRADLEW:-$root/sdks/java/gradlew}
consumer=$(mktemp -d)
trap 'rm -rf "$consumer"' EXIT INT TERM

if [ -n "$staging" ]; then
    case $staging in
        /*) ;;
        *) staging=$PWD/$staging ;;
    esac
    repositories="    exclusiveContent {
        forRepository { maven { url = uri(\"file://$staging\") } }
        filter { includeGroup(\"io.github.naharoo\") }
    }
    mavenCentral()"
else
    repositories="    mavenCentral()"
fi

printf 'rootProject.name = "consumer"\n' > "$consumer/settings.gradle.kts"
cat > "$consumer/build.gradle.kts" <<BUILD
plugins { java }
repositories {
$repositories
}
dependencies { implementation("io.github.naharoo:ostrel-testkit:$version") }
tasks.register("resolved") {
    val files = configurations.runtimeClasspath.map { configuration -> configuration.files.map { it.name }.sorted() }
    doLast {
        files.get().forEach { println("maven-consumer: resolved \$it") }
    }
}
BUILD

resolved=$("$gradlew" --warning-mode=fail --project-dir "$consumer" --quiet resolved)
echo "$resolved"
missing=
for jar in "ostrel-sdk-$version.jar" "ostrel-testkit-$version.jar"; do
    if ! echo "$resolved" | grep -qxF "maven-consumer: resolved $jar"; then
        missing="$missing $jar"
    fi
done
if [ -n "$missing" ]; then
    # Status 4: resolution succeeded, and what it resolved is wrong. Waiting cannot change that, where a
    # failure to resolve at all may be a registry that has not served the version yet.
    echo "maven-consumer: $what: the runtime classpath of io.github.naharoo:ostrel-testkit:$version does not hold$missing" >&2
    exit 4
fi
jars=$(echo "$resolved" | grep -c '^maven-consumer: resolved ')
echo "maven-consumer: $what: io.github.naharoo:ostrel-testkit:$version resolves, both Ostrel jars among $jars"
