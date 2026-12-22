#!/usr/bin/env sh
# Builds a Java consumer from the staged Maven repository of a release and from nowhere else, shows that it was, and has
# it make M1's first call: a caller reaching a responder through three nodes on Redis. The stubs are written by the
# generator of the released image (the SDK ships none) from a Gradle task, the SDK is resolved by Gradle from the staged
# repository, and the exchange is judged by the harness, which does not take the consumer's word for it. What the JVM
# loaded is read back from inside every command the consumer ran.
# The nodes are OSTREL_BIN, else the image OSTREL_IMAGE, else the released image of this version; the generator is
# the image's binary only, and a binary named by OSTREL_BIN is refused for it.
# Reads Maven Central for the third-party dependencies, the Gradle distribution where none is kept, and the
# node's image where it is not local; sends nothing anywhere.
# Usage: scripts/consumers/consume-java.sh <staged Maven repository> [<consumer directory>]
# OSTREL_CONSUMER_WORK names a directory to build in and keep; OSTREL_CONSUMER_EXCHANGE a built harness;
# OSTREL_CONSUMER_RUN the name of the run (RUN_ and sixteen hex digits), which is drawn when it is not named;
# OSTREL_CONSUMER_GRADLE_HOME a Gradle user home to build with instead of an empty one, which only the test of this
# script uses, to show that an init script in it is refused.
set -eu

here=$(cd "$(dirname "$0")/../release" && pwd)
consumers=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
case ${1:-} in
    "") echo "usage: consume-java.sh <staged Maven repository> [<consumer directory>]" >&2; exit 2 ;;
    /*) staged=$1 ;;
    *) staged=$PWD/$1 ;;
esac
template=${2:-$consumers/java}
version=$(cd "$root" && sh scripts/workspace-version.sh)
package="consumer.words.v1"
gradlew=${OSTREL_GRADLEW:-$root/sdks/java/gradlew}

# shellcheck source=environment.sh
. "$consumers/environment.sh"

# The JVM and Gradle read these from the machine and the consumer cannot tell: a machine that names one is refused, so
# that nobody believes it was ignored.
for name in CLASSPATH JAVA_TOOL_OPTIONS _JAVA_OPTIONS JDK_JAVA_OPTIONS GRADLE_OPTS; do
    value=$(printenv "$name" || true)
    if [ -n "$value" ]; then
        echo "consume-java: $name is set ($value): the consumer is built and run without it; unset it" >&2
        exit 1
    fi
done

exchange=${OSTREL_CONSUMER_EXCHANGE:-}
if [ -z "$exchange" ]; then
    (cd "$root" && cargo build --locked --quiet -p ostrel-e2e --bin ostrel-e2e-consumer-exchange)
    exchange=$(cd "$root" && cargo metadata --format-version 1 --no-deps | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/debug/ostrel-e2e-consumer-exchange
fi

if [ -n "${OSTREL_CONSUMER_WORK:-}" ]; then
    work=$OSTREL_CONSUMER_WORK
    rm -rf "$work"
    mkdir -p "$work"
else
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT INT TERM
fi
work=$(cd "$work" && pwd -P)

consumer=$work/consumer
mkdir -p "$consumer"
cp -R "$template"/. "$consumer/"
# The contract of this run names the run, so that only a stub generated from it can print the name.
run=${OSTREL_CONSUMER_RUN:-$(python3 -I "$consumers/provenance.py" run-name)}
python3 -I "$consumers/provenance.py" contract "$consumers/contract" "$consumer/contract" --run "$run"

# The staged repository is the release's: its checksums say so, and what the JVM loads is compared with them.
if ! python3 -I "$here/artefacts.py" maven "$staged" --version "$version" --names ostrel-sdk,ostrel-testkit; then
    echo "consume-java: the consumer does not build from the staged repository of the release" >&2
    exit 1
fi

python3 -I "$consumers/provenance.py" java-ancestors "$consumer" || exit 1
python3 -I "$consumers/provenance.py" java-sources "$consumer" || exit 1
python3 -I "$consumers/provenance.py" tree "$consumer" || exit 1

# The stub generator is the binary of the released image, linked under the name protoc looks for.
binary=$("$exchange" generator "$work/generator") || exit 1
mkdir -p "$work/plugins"
ln -s "$binary" "$work/plugins/protoc-gen-ostrel"

# Gradle reads an empty user home of its own, so that no init script, property or cache of the machine applies, and no
# daemon outlives the build or serves another.
gradle_home=${OSTREL_CONSUMER_GRADLE_HOME:-$work/gradle-home}
mkdir -p "$gradle_home"
python3 -I "$consumers/provenance.py" java-gradle-home "$gradle_home" || exit 1

# The Gradle distribution is the build tool and not an artefact of the release, and the wrapper gives its download ten
# seconds, so the zip is downloaded once from the URL the wrapper pins, with retries, and kept between runs. What is
# kept is the zip alone, named for the version the wrapper asks for, and only while its bytes are the ones the wrapper
# pins: every run checks it again and puts it where the wrapper looks into its own new home, where the wrapper checks
# it a second time and unpacks it, so no unpacked tree and no init script of an earlier run is ever a run's. A download
# is made in a directory of its own and moved in whole; nothing of another run's is removed.
properties=$root/sdks/java/gradle/wrapper/gradle-wrapper.properties
distribution=$(python3 -I "$consumers/provenance.py" gradle-distribution-name "$properties") || exit 1
url=$(python3 -I "$consumers/provenance.py" gradle-distribution-url "$properties") || exit 1
store=$(python3 -I "$consumers/provenance.py" gradle-distribution-store "$properties") || exit 1
distributions=${OSTREL_CONSUMER_GRADLE_DISTRIBUTIONS:-${CARGO_TARGET_DIR:-$root/target}/consumers/gradle-distributions}
mkdir -p "$distributions"
cached=$distributions/$distribution
kept() { python3 -I "$consumers/provenance.py" gradle-distribution "$cached" --properties "$properties" 2>/dev/null; }
tries=0
until kept; do
    if [ "$tries" -ge 3 ]; then
        cat "$work/distribution.log" >&2
        echo "consume-java: the Gradle distribution of the wrapper cannot be fetched" >&2
        exit 1
    fi
    tries=$((tries + 1))
    download=$(mktemp -d "$distributions/fetch.XXXXXX")
    curl --fail --silent --show-error --location --max-time 300 --output "$download/$distribution" "$url" > "$work/distribution.log" 2>&1 || true
    if [ -f "$download/$distribution" ] \
        && python3 -I "$consumers/provenance.py" gradle-distribution "$download/$distribution" --properties "$properties" 2>> "$work/distribution.log"; then
        mv -f "$download/$distribution" "$cached"
    fi
    rm -rf "$download"
done
mkdir -p "$gradle_home/$store"
cp "$cached" "$gradle_home/$store/$distribution"
if ! (cd "$consumer" && scrubbed env "GRADLE_USER_HOME=$gradle_home" "$gradlew" --project-dir "$consumer" --no-daemon \
    --console=plain --warning-mode=fail "-Postrel.version=$version" "-Postrel.staged=$staged" \
    "-Postrel.generator=$work/plugins/protoc-gen-ostrel" consumerClasspath > "$work/gradle.log" 2>&1); then
    cat "$work/gradle.log" >&2
    echo "consume-java: the consumer does not build from the staged repository of the release" >&2
    exit 1
fi

if [ ! -f "$gradle_home/$store/$distribution.ok" ]; then
    echo "consume-java: the wrapper did not unpack the distribution put in the Gradle home: it fetched its own" >&2
    exit 1
fi
python3 -I "$consumers/provenance.py" java-gradle-home "$gradle_home" || exit 1
python3 -I "$consumers/provenance.py" java-stub "$consumer/build/generated/stubs" --version "$version" || exit 1

# The program the harness runs: the JVM, without the settings of the machine, with the agent that writes down what it
# loaded, whichever command it runs. Arguments are decoded by the locale, so the locale is a UTF-8 one.
mkdir -p "$work/probe-classes" "$work/probe"
javac -d "$work/probe-classes" "$consumers/java_probe/Probe.java"
printf 'Premain-Class: probe.Probe\n' > "$work/probe.manifest"
jar --create --file "$work/probe.jar" --manifest "$work/probe.manifest" -C "$work/probe-classes" .
locale=
for candidate in C.UTF-8 C.utf8 en_US.UTF-8 en_US.utf8; do
    if locale -a | grep -qxF "$candidate"; then
        locale=$candidate
        break
    fi
done
if [ -z "$locale" ]; then
    echo "consume-java: the machine has no UTF-8 locale, so the JVM cannot read the consumer's arguments" >&2
    exit 1
fi
cat > "$work/run" <<LAUNCHER
#!/bin/sh
exec env -u CLASSPATH -u JAVA_TOOL_OPTIONS -u _JAVA_OPTIONS -u JDK_JAVA_OPTIONS -u GRADLE_OPTS LC_ALL=$locale OSTREL_PROBE_DIR="$work/probe" java -javaagent:"$work/probe.jar" -Dfile.encoding=UTF-8 -Dstdout.encoding=UTF-8 -cp "\$(cat "$consumer/build/consumer.classpath")" consumer.App "\$@"
LAUNCHER
chmod +x "$work/run"

# `describe` runs here and loads what every command loads, so that the consumer that loads the SDK from the wrong
# place is refused before any node is started; the commands the exchange runs are judged after it.
if ! scrubbed "$work/run" describe "$work/probe.descriptor"; then
    echo "consume-java: the consumer does not run" >&2
    exit 1
fi
judge() {
    python3 -I "$consumers/provenance.py" java-resolution "$work/probe" --consumer "$consumer" --staged "$staged" \
        --version "$version" --gradle-home "$gradle_home" --commands "$1" --require ostrel-sdk
}
judge describe || exit 1
echo "consume-java: ostrel@$version is resolved from the staged repository and the stubs of $package were written by the generator of the image"

"$exchange" "$work/run" ostrel-java "$run" || exit 1
judge describe,respond,call || exit 1
echo "consume-java: every command the consumer ran loaded only what it was built from"
