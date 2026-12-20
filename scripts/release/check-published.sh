#!/usr/bin/env sh
# Installs every package of this version from the registry it was published to, into a consumer of its own, and
# loads it: the crates are added to a crate and checked, the npm packages and the Python package are installed and
# imported, the Maven artefacts are resolved from Maven Central. A registry may take minutes to serve a version it
# accepted, so each registry is asked a bounded number of times (OSTREL_PUBLISHED_TRIES, 30, OSTREL_PUBLISHED_WAIT
# seconds apart, 30). This is the first read of the real registries; it runs after the tag, and nothing proves it
# before.
# Usage: scripts/release/check-published.sh
# OSTREL_GRADLEW names the Gradle wrapper, so that the test of this script reaches no network.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
version=$(sh "$here/../workspace-version.sh")
tries=${OSTREL_PUBLISHED_TRIES:-30}
wait=${OSTREL_PUBLISHED_WAIT:-30}
gradlew=${OSTREL_GRADLEW:-$here/../../sdks/java/gradlew}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

# Runs the command until it succeeds, at most $tries times. The command runs as the condition of a loop, which
# suspends `set -e` inside it: every step below therefore ends each of its commands with an explicit `|| return`
# or `|| exit`, and a step must be able to run again after it failed.
patiently() {
    attempt=1
    until "$@"; do
        if [ "$attempt" -ge "$tries" ]; then
            echo "check-published: gave up after $attempt tries: $*" >&2
            return 1
        fi
        attempt=$((attempt + 1))
        sleep "$wait"
    done
}

crates() {
    rm -rf "$work/crates"
    cargo new --quiet --lib "$work/crates" || return 1
    (
        cd "$work/crates" || exit 1
        cargo add --quiet "ostrel-gateway-proto@=$version" "ostrel-sdk@=$version" "ostrel-codegen@=$version" || exit 1
        cargo check --quiet || exit 1
    )
}

npm_packages() {
    rm -rf "$work/npm"
    mkdir "$work/npm"
    (
        cd "$work/npm" || exit 1
        printf '{"name":"consumer","private":true,"type":"module"}\n' > package.json
        npm install --no-audit --no-fund --ignore-scripts "@naharoo/ostrel-sdk@$version" "@naharoo/ostrel-testkit@$version" || exit 1
        for name in sdk testkit; do
            node --input-type=module -e "
const loaded = await import('@naharoo/ostrel-$name');
if (Object.keys(loaded).length === 0) throw new Error('@naharoo/ostrel-$name exports nothing');
" || exit 1
        done
    )
}

python_package() {
    rm -rf "$work/python"
    python3 -m venv "$work/python" || return 1
    "$work/python/bin/python" -m pip install --quiet --disable-pip-version-check "ostrel[testkit]==$version" || return 1
    "$work/python/bin/python" -I -c "import ostrel, ostrel.testkit" || return 1
}

maven_artefacts() {
    rm -rf "$work/maven"
    mkdir "$work/maven" || return 1
    printf 'rootProject.name = "consumer"\n' > "$work/maven/settings.gradle.kts"
    cat > "$work/maven/build.gradle.kts" <<BUILD
plugins { java }
repositories { mavenCentral() }
dependencies { implementation("io.github.naharoo:ostrel-testkit:$version") }
tasks.register("resolved") {
    val files = configurations.runtimeClasspath.map { configuration -> configuration.files.map { it.name }.sorted() }
    doLast {
        val expected = listOf("ostrel-sdk-$version.jar", "ostrel-testkit-$version.jar")
        if (files.get() != expected) {
            throw GradleException("resolved \${files.get()}, expected \$expected")
        }
    }
}
BUILD
    "$gradlew" --warning-mode=fail --project-dir "$work/maven" --quiet resolved || return 1
}

for registry in crates npm_packages python_package maven_artefacts; do
    patiently "$registry"
    echo "check-published: $registry at $version installs and loads"
done
