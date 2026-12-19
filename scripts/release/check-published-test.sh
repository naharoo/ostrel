#!/usr/bin/env sh
# Tests scripts/release/check-published.sh with stand-ins for every tool that would reach a registry: `cargo`,
# `npm`, `node`, `python3`, `sleep` and the Gradle wrapper are programs of this test that answer what the case
# scripted, each modelling the failure the real tool gives for a version a registry does not serve. What a case
# proves is that a registry which does not serve the version fails the script, loudly and naming the step, and
# that a registry which serves it on a later try passes. No case reaches a network.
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

cat > "$work/bin/gradlew" <<'STANDIN'
#!/usr/bin/env sh
printf 'gradlew %s\n' "$*" >> "$LOG"
if ! countdown gradle-resolved; then
    echo "Could not find io.github.naharoo:ostrel-testkit:0.1.0." >&2
    exit 1
fi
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
            OSTREL_GRADLEW="$work/bin/gradlew" \
            OSTREL_PUBLISHED_TRIES="$tries" OSTREL_PUBLISHED_WAIT=0 \
            sh "$here/check-published.sh" 2>&1
    ) || status=$?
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

if [ "$failures" != 0 ]; then
    echo "check-published-test: $failures of $cases checks failed" >&2
    exit 1
fi
echo "check-published-test: $cases checks passed"
