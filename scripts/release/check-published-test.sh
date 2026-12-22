#!/usr/bin/env sh
# Tests scripts/release/check-published.sh, and the consumer build it shares with install-maven.sh, with
# stand-ins for every tool that would reach a registry: `cargo`, `npm`, `node`, `python3`, `sleep` and the Gradle
# wrapper are programs of this test that answer what the case scripted, each modelling the failure the real tool
# gives for a version a registry does not serve. What a case proves is that a registry which does not serve the
# version fails the script, loudly and naming the step, that a registry which serves it on a later try passes,
# and what the consumer build the Gradle wrapper is handed actually says. No case reaches a network.
# Usage: scripts/release/check-published-test.sh
set -eu

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

failures=0
cases=0

fail() {
    echo "FAIL: $1" >&2
    failures=$((failures + 1))
}

# How many times each tool still fails before it answers as a published version would. A case writes a count; a
# tool reads it, and counts it down. `cargo new` is not one of them: it models the real command, which refuses a
# destination that exists, so a step that does not clean up before a retry fails on it.
mkdir -p "$work/bin"
cat > "$work/bin/countdown" <<'STANDIN'
#!/usr/bin/env sh
# countdown <name>: succeeds once the name's count of failures is spent, and spends one otherwise.
file="$FAILS/$1"
left=$(cat "$file" 2>/dev/null || echo 0)
if [ "$left" -le 0 ]; then
    exit 0
fi
echo $((left - 1)) > "$file"
exit 1
STANDIN
chmod +x "$work/bin/countdown"

cat > "$work/bin/cargo" <<'STANDIN'
#!/usr/bin/env sh
printf 'cargo %s\n' "$*" >> "$LOG"
case "$1" in
    new)
        for destination; do :; done
        if [ -e "$destination" ] && [ -n "$(ls -A "$destination" 2>/dev/null)" ]; then
            echo "error: destination \`$destination\` already exists" >&2
            exit 101
        fi
        mkdir -p "$destination/src"
        printf '[package]\nname = "consumer"\n' > "$destination/Cargo.toml"
        : > "$destination/src/lib.rs"
        ;;
    add)
        if ! countdown cargo-add; then
            echo "error: the crate \`ostrel-gateway-proto@=0.1.0\` could not be found in registry index" >&2
            exit 101
        fi
        ;;
    check)
        if ! countdown cargo-check; then
            echo "error: could not compile \`consumer\`" >&2
            exit 101
        fi
        ;;
esac
STANDIN

cat > "$work/bin/npm" <<'STANDIN'
#!/usr/bin/env sh
printf 'npm %s\n' "$*" >> "$LOG"
case "$1" in
    install)
        if ! countdown npm-install; then
            echo "npm error 404 '@naharoo/ostrel-sdk@0.1.0' is not in this registry." >&2
            exit 1
        fi
        ;;
esac
STANDIN

cat > "$work/bin/node" <<'STANDIN'
#!/usr/bin/env sh
printf 'node %s\n' "$*" >> "$LOG"
if ! countdown node-import; then
    echo "Error [ERR_MODULE_NOT_FOUND]: Cannot find package '@naharoo/ostrel-sdk'" >&2
    exit 1
fi
STANDIN

# `python3 -m venv <dir>` writes the interpreter the script then calls, which answers the same way.
cat > "$work/bin/python3" <<'STANDIN'
#!/usr/bin/env sh
printf 'python3 %s\n' "$*" >> "$LOG"
if [ "$1" = "-m" ] && [ "$2" = "venv" ]; then
    mkdir -p "$3/bin"
    cat > "$3/bin/python" <<'INNER'
#!/usr/bin/env sh
printf 'python %s\n' "$*" >> "$LOG"
case "$*" in
    *"pip install"*|*pip*install*)
        if ! countdown pip-install; then
            echo "ERROR: No matching distribution found for ostrel[testkit]==0.1.0" >&2
            exit 1
        fi
        ;;
    *"import ostrel"*)
        if ! countdown python-import; then
            echo "ModuleNotFoundError: No module named 'ostrel'" >&2
            exit 1
        fi
        ;;
esac
INNER
    chmod +x "$3/bin/python"
fi
STANDIN

# The Gradle stand-in reads the consumer build it is handed — which is the thing under test — and answers with
# the runtime classpath the case scripted, one jar a line in $RESOLVES.
cat > "$work/bin/gradlew" <<'STANDIN'
#!/usr/bin/env sh
printf 'gradlew %s\n' "$*" >> "$LOG"
printf 'gradle-home %s\n' "${GRADLE_USER_HOME-unset}" >> "$LOG"
project=
while [ $# -gt 0 ]; do
    if [ "$1" = "--project-dir" ]; then
        project=$2
    fi
    shift
done
if [ -n "$project" ] && [ -f "$project/build.gradle.kts" ]; then
    cat "$project/build.gradle.kts" >> "$BUILDS"
fi
if ! countdown gradle-resolved; then
    echo "Could not find io.github.naharoo:ostrel-testkit:0.1.0." >&2
    exit 1
fi
while read -r jar; do
    if [ -n "$jar" ]; then
        echo "maven-consumer: resolved $jar"
    fi
done < "$RESOLVES"
STANDIN

cat > "$work/bin/sleep" <<'STANDIN'
#!/usr/bin/env sh
printf 'sleep %s\n' "$*" >> "$LOG"
STANDIN

for tool in cargo npm node python3 gradlew sleep; do
    chmod +x "$work/bin/$tool"
done

# A fresh fixture at the version 0.1.0: an empty log and no tool failing.
fixture() {
    root="$work/$1"
    rm -rf "$root"
    mkdir -p "$root/scripts" "$root/fails"
    printf '[workspace.package]\nversion = "0.1.0"\n' > "$root/Cargo.toml"
    cp "$here/../workspace-version.sh" "$root/scripts/workspace-version.sh"
    : > "$root/log"
    : > "$root/builds"
    printf 'ostrel-sdk-0.1.0.jar\nostrel-testkit-0.1.0.jar\n' > "$root/resolves"
}

# The runtime classpath the Gradle stand-in answers with, one jar a line: resolves <case> <jar>...
resolves() {
    name=$1
    shift
    : > "$work/$name/resolves"
    for jar; do
        echo "$jar" >> "$work/$name/resolves"
    done
}

# The number of times a tool fails before it answers: fails <case> <tool> <count>.
fails() {
    echo "$3" > "$work/$1/fails/$2"
}

# Runs check-published.sh in the fixture $1, with the stand-ins alone answering for the registries.
run() {
    name=$1
    tries=$2
    root="$work/$name"
    status=0
    output=$(
        cd "$root"
        PATH="$work/bin:$PATH" LOG="$root/log" FAILS="$root/fails" \
            BUILDS="$root/builds" RESOLVES="$root/resolves" \
            OSTREL_GRADLEW="$work/bin/gradlew" \
            OSTREL_PUBLISHED_TRIES="$tries" OSTREL_PUBLISHED_WAIT=0 \
            sh "$here/check-published.sh" 2>&1
    ) || status=$?
}

# Runs install-maven.sh, the other user of the shared consumer build, over a staged repository of the fixture $1.
run_install_maven() {
    name=$1
    root="$work/$name"
    mkdir -p "$root/staging"
    status=0
    output=$(
        cd "$root"
        PATH="$work/bin:$PATH" LOG="$root/log" FAILS="$root/fails" \
            BUILDS="$root/builds" RESOLVES="$root/resolves" \
            OSTREL_GRADLEW="$work/bin/gradlew" \
            sh "$here/install-maven.sh" staging 2>&1
    ) || status=$?
}

# What the Gradle wrapper was handed as the consumer's build.
check_build_says() {
    cases=$((cases + 1))
    build=$(cat "$work/$1/builds")
    case "$build" in
        *"$2"*) ;;
        *)
            fail "$1: the consumer build does not say
$2
it was
$build"
            ;;
    esac
}

check_status() {
    cases=$((cases + 1))
    if [ "$status" != "$2" ]; then
        fail "$1: exit status $status, expected $2; output: $output"
    fi
}

check_says() {
    cases=$((cases + 1))
    case "$output" in
        *"$2"*) ;;
        *)
            fail "$1: the output does not say
$2
it was
$output"
            ;;
    esac
}

check_does_not_say() {
    cases=$((cases + 1))
    case "$output" in
        *"$2"*)
            fail "$1: the output says
$2
and it must not; it was
$output"
            ;;
    esac
}

# Every registry serves the version: each step says so, and the script succeeds.
fixture all_served
run all_served 1
check_status all_served 0
check_says all_served "check-published: crates at 0.1.0 installs and loads"
check_says all_served "check-published: npm_packages at 0.1.0 installs and loads"
check_says all_served "check-published: python_package at 0.1.0 installs and loads"
check_says all_served "check-published: maven_artefacts at 0.1.0 installs and loads"

# A crate the registry does not have: the step fails, and no step after it claims anything.
fixture crate_absent
fails crate_absent cargo-add 1
run crate_absent 1
check_status crate_absent 1
check_says crate_absent "could not be found in registry index"
check_says crate_absent "check-published: gave up after 1 tries: crates"
check_does_not_say crate_absent "check-published: crates at 0.1.0 installs and loads"
check_does_not_say crate_absent "check-published: npm_packages at 0.1.0 installs and loads"

# A crate that is served but does not build: the failure of the last command of the step is the step's.
fixture crate_does_not_build
fails crate_does_not_build cargo-check 1
run crate_does_not_build 1
check_status crate_does_not_build 1
check_says crate_does_not_build "check-published: gave up after 1 tries: crates"
check_does_not_say crate_does_not_build "check-published: crates at 0.1.0 installs and loads"

# A registry that serves the version only on the second try: the step is run again and passes, which needs the
# step to be able to run twice.
fixture crate_on_the_second_try
fails crate_on_the_second_try cargo-add 1
run crate_on_the_second_try 2
check_status crate_on_the_second_try 0
check_says crate_on_the_second_try "check-published: crates at 0.1.0 installs and loads"
check_says crate_on_the_second_try "check-published: maven_artefacts at 0.1.0 installs and loads"

# Each of the other three registries, absent in its own way.
fixture npm_absent
fails npm_absent npm-install 1
run npm_absent 1
check_status npm_absent 1
check_says npm_absent "check-published: gave up after 1 tries: npm_packages"
check_does_not_say npm_absent "check-published: npm_packages at 0.1.0 installs and loads"

fixture npm_installed_but_empty
fails npm_installed_but_empty node-import 1
run npm_installed_but_empty 1
check_status npm_installed_but_empty 1
check_says npm_installed_but_empty "check-published: gave up after 1 tries: npm_packages"

fixture python_absent
fails python_absent pip-install 1
run python_absent 1
check_status python_absent 1
check_says python_absent "check-published: gave up after 1 tries: python_package"
check_does_not_say python_absent "check-published: python_package at 0.1.0 installs and loads"

fixture python_installed_but_not_importable
fails python_installed_but_not_importable python-import 1
run python_installed_but_not_importable 1
check_status python_installed_but_not_importable 1
check_says python_installed_but_not_importable "check-published: gave up after 1 tries: python_package"

fixture maven_absent
fails maven_absent gradle-resolved 1
run maven_absent 1
check_status maven_absent 1
check_says maven_absent "check-published: gave up after 1 tries: maven_artefacts"
check_does_not_say maven_absent "check-published: maven_artefacts at 0.1.0 installs and loads"

# --- the consumer build both scripts share: what it asserts, and what it can resolve
#
# The Java SDK declares protobuf-java, three gRPC modules, three Netty modules and opentelemetry-api, so a
# runtime classpath of the test kit holds far more than the two Ostrel jars. A check that it holds nothing else
# fails the moment the Java SDK lands — after Maven Central, crates.io, npm and PyPI are all public, where
# nothing can be withdrawn.
fixture maven_with_its_dependencies
resolves maven_with_its_dependencies \
    grpc-api-1.68.1.jar grpc-netty-shaded-1.68.1.jar grpc-protobuf-1.68.1.jar grpc-stub-1.68.1.jar \
    netty-common-4.1.115.Final.jar opentelemetry-api-1.45.0.jar ostrel-sdk-0.1.0.jar ostrel-testkit-0.1.0.jar \
    protobuf-java-4.28.3.jar
run maven_with_its_dependencies 1
check_status maven_with_its_dependencies 0
check_says maven_with_its_dependencies "check-published: maven_artefacts at 0.1.0 installs and loads"

# Gradle resolves a version it has cached without asking the repository, so a machine whose Gradle home already holds
# the version would pass for a registry that never had it: the resolution runs in a Gradle home of its own, empty,
# whatever home the machine names.
fixture maven_in_a_home_of_its_own
resolves maven_in_a_home_of_its_own ostrel-sdk-0.1.0.jar ostrel-testkit-0.1.0.jar
GRADLE_USER_HOME="$work/a-warm-home" run maven_in_a_home_of_its_own 1
check_status maven_in_a_home_of_its_own 0
cases=$((cases + 1))
home=$(sed -n 's/^gradle-home //p' "$work/maven_in_a_home_of_its_own/log" | head -n 1)
if [ -z "$home" ] || [ "$home" = unset ] || [ "$home" = "$work/a-warm-home" ]; then
    fail "maven_in_a_home_of_its_own: Gradle ran in the home '$home', not one of its own"
fi

# An Ostrel jar that is not on the classpath fails, and says which one. Resolution is eventual and is retried;
# what resolved is not, so it is asserted once: Gradle is asked exactly once however many tries are allowed,
# because thirty more cannot change the answer and would only buy fifteen minutes of silence.
fixture maven_without_the_sdk_jar
resolves maven_without_the_sdk_jar ostrel-testkit-0.1.0.jar protobuf-java-4.28.3.jar
run maven_without_the_sdk_jar 30
check_status maven_without_the_sdk_jar 1
check_says maven_without_the_sdk_jar "does not hold ostrel-sdk-0.1.0.jar"
check_says maven_without_the_sdk_jar "check-published: maven_artefacts will not come right by waiting"
check_does_not_say maven_without_the_sdk_jar "check-published: maven_artefacts at 0.1.0 installs and loads"
cases=$((cases + 1))
asked=$(grep -c '^gradlew ' "$work/maven_without_the_sdk_jar/log" || true)
if [ "$asked" != 1 ]; then
    fail "maven_without_the_sdk_jar: Gradle was asked $asked times for an answer that cannot change"
fi

# Resolution itself is eventual: a Maven Central that does not serve the version yet is waited for, and the
# waiting says so rather than being silent.
fixture maven_on_the_second_try
fails maven_on_the_second_try gradle-resolved 1
run maven_on_the_second_try 2
check_status maven_on_the_second_try 0
check_says maven_on_the_second_try "check-published: maven_artefacts: try 1 of 2 did not succeed; waiting 0s"
check_says maven_on_the_second_try "check-published: maven_artefacts at 0.1.0 installs and loads"

# Every step's waiting is audible, not only Maven's.
fixture crates_waiting_is_audible
fails crates_waiting_is_audible cargo-add 1
run crates_waiting_is_audible 2
check_status crates_waiting_is_audible 0
check_says crates_waiting_is_audible "check-published: crates: try 1 of 2 did not succeed; waiting 0s"

fixture maven_without_the_testkit_jar
resolves maven_without_the_testkit_jar ostrel-sdk-0.1.0.jar
run maven_without_the_testkit_jar 1
check_status maven_without_the_testkit_jar 1
check_says maven_without_the_testkit_jar "does not hold ostrel-testkit-0.1.0.jar"

# A Gradle that resolves nothing and exits 0 does not pass: the check reads what was resolved, and an empty
# classpath is not two jars.
fixture maven_resolves_nothing
resolves maven_resolves_nothing
run maven_resolves_nothing 1
check_status maven_resolves_nothing 1
check_says maven_resolves_nothing "does not hold ostrel-sdk-0.1.0.jar ostrel-testkit-0.1.0.jar"

# The consumer of the published artefacts resolves them, and their dependencies, from Maven Central.
fixture maven_consumer_of_central
run maven_consumer_of_central 1
check_status maven_consumer_of_central 0
check_build_says maven_consumer_of_central "mavenCentral()"
check_build_says maven_consumer_of_central 'implementation("io.github.naharoo:ostrel-testkit:0.1.0")'

# install-maven.sh resolves the same consumer from the files that would be sent: the Ostrel artefacts come from
# the staged repository and nowhere else, and everything they depend on from Maven Central — which a consumer
# declaring the staged repository alone cannot resolve at all.
fixture maven_consumer_of_the_staged_files
resolves maven_consumer_of_the_staged_files \
    ostrel-sdk-0.1.0.jar ostrel-testkit-0.1.0.jar protobuf-java-4.28.3.jar
run_install_maven maven_consumer_of_the_staged_files
check_status maven_consumer_of_the_staged_files 0
check_build_says maven_consumer_of_the_staged_files "mavenCentral()"
check_build_says maven_consumer_of_the_staged_files 'includeGroup("io.github.naharoo")'
check_build_says maven_consumer_of_the_staged_files "file://$work/maven_consumer_of_the_staged_files/staging"

# And it makes the same assertion: an Ostrel jar missing from the staged files fails before anything is sent.
fixture maven_staged_without_the_sdk_jar
resolves maven_staged_without_the_sdk_jar ostrel-testkit-0.1.0.jar
run_install_maven maven_staged_without_the_sdk_jar
check_status maven_staged_without_the_sdk_jar 4
check_says maven_staged_without_the_sdk_jar "does not hold ostrel-sdk-0.1.0.jar"

if [ "$failures" != 0 ]; then
    echo "check-published-test: $failures of $cases checks failed" >&2
    exit 1
fi
echo "check-published-test: $cases checks passed"
