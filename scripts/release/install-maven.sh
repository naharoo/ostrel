#!/usr/bin/env sh
# Resolves the test kit of a release, and the SDK it depends on, from the staged file repository by a Gradle
# project of its own that declares no other repository: what a consumer of Maven Central would resolve, from the
# files that would be sent. Sends nothing anywhere.
# Usage: scripts/release/install-maven.sh <staging repository>
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
version=$(sh "$here/../workspace-version.sh")
case ${1:?usage: install-maven.sh <staging repository>} in
    /*) staging=$1 ;;
    *) staging=$PWD/$1 ;;
esac
consumer=$(mktemp -d)
trap 'rm -rf "$consumer"' EXIT INT TERM

printf 'rootProject.name = "consumer"\n' > "$consumer/settings.gradle.kts"
cat > "$consumer/build.gradle.kts" <<BUILD
plugins { java }
repositories { maven { url = uri("file://$staging") } }
dependencies { implementation("io.github.naharoo:ostrel-testkit:$version") }
tasks.register("resolved") {
    val files = configurations.runtimeClasspath.map { configuration -> configuration.files.map { it.name }.sorted() }
    doLast {
        val expected = listOf("ostrel-sdk-$version.jar", "ostrel-testkit-$version.jar")
        if (files.get() != expected) {
            throw GradleException("resolved \${files.get()}, expected \$expected")
        }
        println("install-maven: io.github.naharoo:ostrel-testkit:$version resolves to \${files.get()}")
    }
}
BUILD
"$root/sdks/java/gradlew" --warning-mode=fail --project-dir "$consumer" --quiet resolved
