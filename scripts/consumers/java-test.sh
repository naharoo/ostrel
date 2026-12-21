#!/usr/bin/env sh
# Tests that consume-java.sh cannot pass on code the repository built, and cannot pass without a call. Each case
# is a consumer that looks like the real one and is wrong in one way; each must fail, naming that way. The
# consumer that is not wrong is `just consume-java`, which runs the same script without a mutation.
# Needs the staged Maven repository, a node (OSTREL_BIN or OSTREL_IMAGE) and Docker, as consume-java.sh does.
# Usage: scripts/consumers/java-test.sh <staged Maven repository>
set -eu

here=$(cd "$(dirname "$0")" && pwd)
repository=$(cd "$here/../.." && pwd)
case ${1:-} in
    "") echo "usage: java-test.sh <staged Maven repository>" >&2; exit 2 ;;
    /*) staged=$1 ;;
    *) staged=$PWD/$1 ;;
esac
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM
failures=0
version=$(cd "$repository" && sh scripts/workspace-version.sh)
sdk_directory=io/github/naharoo/ostrel-sdk/$version

fail() {
    echo "FAIL: $1" >&2
    failures=$((failures + 1))
}

# Replaces the one text $2 of the file $1 by $3, and says so if the file does not hold it exactly once.
replace() {
    python3 -I -c '
import sys
path, old, new = sys.argv[1:4]
text = open(path, encoding="utf-8").read()
if text.count(old) != 1:
    raise SystemExit(f"{path} holds {text.count(old)} of {old!r}, not one")
open(path, "w", encoding="utf-8").write(text.replace(old, new))
' "$1" "$2" "$3"
}

# The consumer as the release holds it, built once, so that the cases that need a stub the build wrote have one.
OSTREL_CONSUMER_WORK=$work/clean sh "$here/consume-java.sh" "$staged" > "$work/clean.log" 2>&1 || {
    cat "$work/clean.log" >&2
    fail "the consumer as the release holds it does not pass"
}

# The name of a run is drawn, and what a generator makes of a name may depend on what it begins with: the first
# character of its hex digits is a digit or a letter, and a consumer must print the name either way.
for run in RUN_0123456789ABCDEF RUN_ABCDEF0123456789; do
    if OSTREL_CONSUMER_RUN=$run sh "$here/consume-java.sh" "$staged" > "$work/$run.log" 2>&1; then
        echo "ok: a-run-named-$run"
    else
        sed 's/^/    /' "$work/$run.log" >&2
        fail "a-run-named-$run: the consumer does not print the name of its run"
    fi
done

# The consumer made of the template with one mutation, run against the staged repository: it must fail with $2 in what
# it said.
refuses() {
    name=$1
    expected=$2
    consumer=$work/$name
    cp -R "$here/java" "$consumer"
    mutate "$consumer"
    if sh "$here/consume-java.sh" "$staged" "$consumer" > "$work/$name.log" 2>&1; then
        fail "$name: passed"
    elif ! grep -qF -- "$expected" "$work/$name.log"; then
        fail "$name: failed without saying: $expected"
        sed 's/^/    /' "$work/$name.log" >&2
    else
        echo "ok: $name refused: $expected"
    fi
}

app=src/main/java/consumer/App.java
build=build.gradle.kts

# What a consumer must do: call. One that reaches the end of its caller without a call prints no reply.
mutate() { replace "$1/$app" 'case "call" -> call(flags(rest));' 'case "call" -> { }'; }
refuses silent-consumer "the consumer made no call: its caller printed no \`reply\` line"

mutate() {
    mkdir -p "$1/src/main/java/consumer/words/v1"
    cp "$work/clean/consumer/build/generated/stubs/consumer/words/v1/Words.java" "$1/src/main/java/consumer/words/v1/Words.java"
}
refuses stubs-from-the-repository "Words.java: a generated stub lies in the consumer's own tree"

# A caller whose stub was generated for another run names that run, whatever its text says.
mutate() { replace "$1/$app" '+ runName());' '+ "RUN_UNSET");'; }
refuses a-stub-of-another-run "run=RUN_UNSET"

# The second execution of the operation is the one that surfaces only once the responder is asked to end, after the
# caller has its reply: a harness that reads the responder before ending it never sees it.
mutate() { replace "$1/$app" "      responder.ended().join();
    }
  }" "      responder.ended().join();
      say(\"handled Grüße ✓ 你好\");
    }
  }"; }
refuses a-responder-that-handles-twice "the responder handled 2 calls, not exactly one"

# A consumer whose two sides print what the harness waits for and never reach a node: the reply and the one `handled`
# line are right, so only the record of the call in Redis shows that it did not go through the Backend.
mutate() {
    replace "$1/$app" 'case "respond" -> respond(flags(rest));' 'case "respond" -> pretendToRespond();'
    replace "$1/$app" 'case "call" -> call(flags(rest));' 'case "call" -> pretendToCall();'
    replace "$1/$app" "private static void command(String[] args) throws IOException {" "private static void command(String[] args) throws Exception {"
    replace "$1/$app" "  public static void main(String[] args) {" "  private static void pretendToRespond() throws InterruptedException {
    say(\"ready\");
    say(\"handled Grüße ✓ 你好\");
    Thread.currentThread().join();
  }

  private static void pretendToCall() throws IOException {
    say(\"reply reversed=好你 ✓ eßürG sum=42 blob=7f8010ff00 by=ostrel-java run=\" + runName());
  }

  public static void main(String[] args) {"
}
refuses a-consumer-that-never-reaches-a-node "Redis holds no record of the call"

# What Gradle is asked to resolve is the template's own, third-party ones; ostrel is the staged repository's.
# shellcheck disable=SC2016 # Kotlin build source: $stagedRepository is a variable of the build script and must reach the file unexpanded.
exclusive='    exclusiveContent {
        forRepository { maven { url = uri("file://$stagedRepository") } }
        filter { includeGroup("io.github.naharoo") }
    }'
# shellcheck disable=SC2016 # Kotlin build source: $ostrelVersion is a variable of the build script, so the shell must leave it literal.
sdk_dependency='implementation("io.github.naharoo:ostrel-sdk:$ostrelVersion")'
printf 'decoy\n' > "$work/decoy.txt"
# A jar of the SDK with one more entry: it loads like the release's and is not its bytes.
python3 -I -c '
import shutil, sys, zipfile
shutil.copy(sys.argv[1], sys.argv[2])
with zipfile.ZipFile(sys.argv[2], "a") as jar:
    jar.writestr("decoy.txt", "decoy")
' "$staged/$sdk_directory/ostrel-sdk-$version.jar" "$work/decoy.jar"

mutate() { replace "$1/$build" "$exclusive" "    mavenLocal()"; }
refuses a-module-from-maven-local "mavenLocal(): the Maven repository of the machine, which a build can find an ostrel module in"

mutate() { replace "$1/$build" "    mavenCentral()" "    mavenCentral()
    maven { url = uri(\"http://127.0.0.1:9/\") }"; }
refuses a-module-from-another-repository "a repository other than the staged one and Maven Central"

mutate() { replace "$1/$build" "    mavenCentral()" "    mavenCentral()
    flatDir { dirs(\"$work\") }"; }
refuses a-flat-directory-of-jars "flatDir, a directory of jars that answers for any module name"

mutate() { replace "$1/$build" "$sdk_dependency" "$sdk_dependency
    implementation(files(\"$work/decoy.jar\"))"; }
refuses a-file-dependency "a file dependency, which names a jar by its path and not by the module the release published"

mutate() { replace "$1/$build" "$sdk_dependency" "$sdk_dependency
    implementation(fileTree(\"$work\") { include(\"*.jar\") })"; }
refuses a-file-tree-dependency "a file dependency, which names a jar by its path and not by the module the release published"

mutate() { replace "$1/$build" "$sdk_dependency" "implementation(project(\":ostrel-sdk\"))"; }
refuses a-project-dependency "a project dependency, which resolves to a project of a build and not to the staged module"

mutate() { replace "$1/$build" "application {" "configurations.all {
    resolutionStrategy.dependencySubstitution {
        substitute(module(\"io.github.naharoo:ostrel-sdk\")).using(module(\"com.google.guava:guava:33.0.0-jre\"))
    }
}

application {"; }
refuses a-dependency-substitution "dependency substitution, which redirects a module to anything"

mutate() { replace "$1/$build" "application {" "configurations.all {
    resolutionStrategy.eachDependency {
        if (requested.group == \"io.github.naharoo\") useVersion(\"0.0.1\")
    }
}

application {"; }
refuses an-each-dependency-redirect "a resolution strategy, which forces or redirects a module"

mutate() { replace "$1/$build" "application {" "configurations.all {
    resolutionStrategy.force(\"io.github.naharoo:ostrel-sdk:0.0.1\")
}

application {"; }
refuses a-forced-version "a resolution strategy, which forces or redirects a module"

mutate() { printf 'rootProject.name = "consumer"\nincludeBuild("%s/sdks/java")\n' "$repository" > "$1/settings.gradle.kts"; }
refuses a-composite-build "a composite build, which substitutes a project of the repository for the module the release published"

mutate() { printf 'rootProject.name = "consumer"\ndependencyResolutionManagement { repositories { mavenLocal() } }\n' > "$1/settings.gradle.kts"; }
refuses a-settings-file-that-configures-repositories "settings.gradle.kts: holds more than the name of the project"

mutate() { printf 'org.gradle.jvmargs=-javaagent:/nonexistent.jar\n' > "$1/gradle.properties"; }
refuses gradle-properties-of-the-consumer "gradle.properties: properties of the build can move where modules come from and how the JVM starts"

mutate() { printf 'allprojects { }\n' > "$1/init.gradle.kts"; }
refuses an-init-script-of-the-consumer "init.gradle.kts: an init script changes every build that reads it"

mutate() { mkdir -p "$1/init.d"; printf 'allprojects { }\n' > "$1/init.d/redirect.gradle"; }
refuses an-init-directory-of-the-consumer "redirect.gradle: an init script changes every build that reads it"

# shellcheck disable=SC2016 # The backticks are Kotlin DSL syntax written to the file, not a command substitution.
mutate() { mkdir -p "$1/buildSrc"; printf 'plugins { `kotlin-dsl` }\n' > "$1/buildSrc/build.gradle.kts"; }
refuses a-build-src-of-the-consumer "buildSrc: a build of its own that runs before the consumer's and can change it"

mutate() { mkdir -p "$1/gradle"; printf '[versions]\n' > "$1/gradle/libs.versions.toml"; }
refuses a-version-catalog-of-the-consumer "libs.versions.toml: a catalog of the consumer's own, which can name any module"

mutate() { mkdir -p "$1/libs"; cp "$work/decoy.jar" "$1/libs/shaded.jar"; }
refuses a-shaded-jar-in-the-consumer "libs/shaded.jar: a jar in the consumer's own tree, which can carry ostrel classes under their own names"

# What the JVM loaded is what counts, whatever Gradle was told: a consumer whose own build code puts a jar in front of
# the class path says nothing a file read can see, and the JVM loads the SDK from it.
mutate() { replace "$1/$build" "doLast { target.get().asFile.writeText(classpath.get()) }" "doLast { target.get().asFile.writeText(\"$work/decoy.\" + \"ja\" + \"r:\" + classpath.get()) }"; }
refuses a-class-path-that-puts-a-jar-in-front "loaded from $work/decoy.jar, and only the jar of the staged repository carries ostrel"

# A class a consumer defines under its own name from bytes, with no code source, and lets go of at once: the JVM no
# longer holds it when it ends and no location says where it came from, so only a record made at its definition shows it.
mutate() {
    replace "$1/$app" 'case "call" -> call(flags(rest));' 'case "call" -> { forge(); call(flags(rest)); }'
    replace "$1/$app" "private static void command(String[] args) throws IOException {" "private static void command(String[] args) throws Exception {"
    replace "$1/$app" "  public static void main(String[] args) {" "  public static final class Forger extends ClassLoader {
    Forger() {
      super(null);
    }

    void make(String name, byte[] bytes) {
      defineClass(name, bytes, 0, bytes.length);
    }
  }

  private static void forge() throws Exception {
    byte[] bytes;
    try (java.io.InputStream in = App.class.getResourceAsStream(\"/consumer/App.class\")) {
      bytes = in.readAllBytes();
    }
    new Forger().make(\"consumer.App\", bytes);
    System.gc();
  }

  public static void main(String[] args) {"
}
refuses a-class-defined-with-no-location-and-let-go-of "call: consumer.App was loaded from <none>, not from the consumer's own build"

# A staged jar whose bytes are not the release's: its checksum says so.
cp -R "$staged" "$work/altered"
python3 -I -c '
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], "a") as jar:
    jar.writestr("decoy.txt", "decoy")
' "$work/altered/$sdk_directory/ostrel-sdk-$version.jar"
if sh "$here/consume-java.sh" "$work/altered" > "$work/altered.log" 2>&1; then
    fail "a-staged-jar-whose-bytes-differ: passed"
elif grep -qF -- "ostrel-sdk-$version.jar.sha256 is not the sha256 of the file" "$work/altered.log"; then
    echo "ok: a-staged-jar-whose-bytes-differ refused"
else
    fail "a-staged-jar-whose-bytes-differ: failed without saying so"
    sed 's/^/    /' "$work/altered.log" >&2
fi

# The correct way to name the staged repository, through a link, must pass: what the JVM loaded is compared by the real
# path of its jar.
ln -s "$staged" "$work/staged-link"
if sh "$here/consume-java.sh" "$work/staged-link" > "$work/link.log" 2>&1; then
    echo "ok: a-staged-repository-named-through-a-link passed"
else
    sed 's/^/    /' "$work/link.log" >&2
    fail "a-staged-repository-named-through-a-link: the correct staged repository was refused"
fi

# A settings file above the consumer is where Gradle looks when the consumer's own is absent.
mkdir -p "$work/above"
printf 'rootProject.name = "above"\n' > "$work/above/settings.gradle.kts"
if OSTREL_CONSUMER_WORK=$work/above/work sh "$here/consume-java.sh" "$staged" > "$work/above.log" 2>&1; then
    fail "a-settings-file-above-the-consumer: passed"
elif grep -qF -- "a settings.gradle.kts above the consumer, which Gradle reads when the consumer's own is absent" "$work/above.log"; then
    echo "ok: a-settings-file-above-the-consumer refused"
else
    fail "a-settings-file-above-the-consumer: failed without saying so"
    sed 's/^/    /' "$work/above.log" >&2
fi

rm -rf "$work/above"
mkdir -p "$work/above"
printf 'org.gradle.jvmargs=-Xmx1g\n' > "$work/above/gradle.properties"
if OSTREL_CONSUMER_WORK=$work/above/work sh "$here/consume-java.sh" "$staged" > "$work/above.log" 2>&1; then
    fail "a-properties-file-above-the-consumer: passed"
elif grep -qF -- "a gradle.properties above the consumer" "$work/above.log"; then
    echo "ok: a-properties-file-above-the-consumer refused"
else
    fail "a-properties-file-above-the-consumer: failed without saying so"
    sed 's/^/    /' "$work/above.log" >&2
fi

# Gradle reads init scripts from its user home: the consumer is built with an empty home of its own, so those of the
# machine do not apply and the build passes unread; one in the home it is built with is refused before it is read.
mkdir -p "$work/machine-home/.gradle" "$work/machine-gradle/init.d"
printf 'allprojects { afterEvaluate { dependencies { add("implementation", files("%s/decoy.jar")) } } }\n' "$work" > "$work/machine-home/.gradle/init.gradle"
cp "$work/machine-home/.gradle/init.gradle" "$work/machine-gradle/init.d/redirect.gradle"
if HOME=$work/machine-home GRADLE_USER_HOME=$work/machine-gradle sh "$here/consume-java.sh" "$staged" > "$work/machine.log" 2>&1; then
    echo "ok: a-machine-with-init-scripts built the consumer without reading them"
else
    sed 's/^/    /' "$work/machine.log" >&2
    fail "a-machine-with-init-scripts: its scripts reached the build"
fi
if OSTREL_CONSUMER_GRADLE_HOME=$work/machine-gradle sh "$here/consume-java.sh" "$staged" > "$work/home.log" 2>&1; then
    fail "an-init-script-in-the-gradle-home-of-the-build: passed"
elif grep -qF -- "init.d/redirect.gradle: an init script in the Gradle user home changes every build that reads it" "$work/home.log"; then
    echo "ok: an-init-script-in-the-gradle-home-of-the-build refused"
else
    fail "an-init-script-in-the-gradle-home-of-the-build: failed without saying so"
    sed 's/^/    /' "$work/home.log" >&2
fi

# The Gradle distribution is the build tool, kept between runs in a directory the runs share, and shared state is where a
# case learns what another left. Only a zip whose bytes are the ones the wrapper pins is kept, every run checks it again
# and unpacks it into its own new home, and nothing of another run's is ever removed.
distributions=$work/distributions
properties=$repository/sdks/java/gradle/wrapper/gradle-wrapper.properties
if OSTREL_CONSUMER_GRADLE_DISTRIBUTIONS=$distributions sh "$here/consume-java.sh" "$staged" > "$work/fetch.log" 2>&1; then
    echo "ok: a-distribution-fetched-into-an-empty-directory built the consumer"
else
    sed 's/^/    /' "$work/fetch.log" >&2
    fail "a-distribution-fetched-into-an-empty-directory: the build failed"
fi

find "$distributions" -type d -name init.d | while read -r planted; do
    printf 'throw new GradleException("planted in the cache")\n' > "$planted/planted.gradle"
done
if OSTREL_CONSUMER_GRADLE_DISTRIBUTIONS=$distributions sh "$here/consume-java.sh" "$staged" > "$work/planted.log" 2>&1; then
    echo "ok: an-init-script-planted-in-the-cache built the consumer without running it"
else
    sed 's/^/    /' "$work/planted.log" >&2
    fail "an-init-script-planted-in-the-cache: a file of the cache other than the verified zip reached the build"
fi

find "$distributions" -name '*.zip' | while read -r cached; do printf 'x' >> "$cached"; done
if OSTREL_CONSUMER_GRADLE_DISTRIBUTIONS=$distributions sh "$here/consume-java.sh" "$staged" > "$work/corrupt.log" 2>&1; then
    kept=0
    for cached in "$distributions"/*.zip; do
        [ -f "$cached" ] || continue
        if python3 -I "$here/provenance.py" gradle-distribution "$cached" --properties "$properties"; then
            kept=$((kept + 1))
        else
            fail "a-cached-distribution-of-other-bytes: $cached still holds other bytes than the pinned ones"
        fi
    done
    if [ "$kept" -eq 1 ]; then
        echo "ok: a-cached-distribution-of-other-bytes was replaced by the pinned bytes"
    else
        fail "a-cached-distribution-of-other-bytes: $kept verified distributions are kept, not one"
    fi
else
    sed 's/^/    /' "$work/corrupt.log" >&2
    fail "a-cached-distribution-of-other-bytes: the build failed"
fi

mkdir -p "$work/shared/fetch.of-another-run"
printf 'in flight\n' > "$work/shared/fetch.of-another-run/partial.zip"
if OSTREL_CONSUMER_GRADLE_DISTRIBUTIONS=$work/shared sh "$here/consume-java.sh" "$staged" > "$work/shared.log" 2>&1 \
    && [ -f "$work/shared/fetch.of-another-run/partial.zip" ]; then
    echo "ok: a-fetch-of-another-run-in-the-same-directory was left alone"
else
    sed 's/^/    /' "$work/shared.log" >&2
    fail "a-fetch-of-another-run-in-the-same-directory: the build failed or removed what the other run was writing"
fi

# An unpacked distribution is read by Gradle with its own `init.d`: one in the home it is built with is refused too.
mkdir -p "$work/planted-home/wrapper/dists/gradle-9.9.4-bin/hash/gradle-9.9.4/init.d"
printf 'allprojects { }\n' > "$work/planted-home/wrapper/dists/gradle-9.9.4-bin/hash/gradle-9.9.4/init.d/redirect.gradle"
if OSTREL_CONSUMER_GRADLE_HOME=$work/planted-home sh "$here/consume-java.sh" "$staged" > "$work/planted-home.log" 2>&1; then
    fail "an-init-script-in-a-distribution-of-the-gradle-home: passed"
elif grep -qF -- "init.d/redirect.gradle: an init script in the Gradle distribution changes every build that runs it" "$work/planted-home.log"; then
    echo "ok: an-init-script-in-a-distribution-of-the-gradle-home refused"
else
    fail "an-init-script-in-a-distribution-of-the-gradle-home: failed without saying so"
    sed 's/^/    /' "$work/planted-home.log" >&2
fi

# Options of the JVM and of Gradle in the environment are not the consumer's: a machine that names one is refused.
for variable in CLASSPATH JAVA_TOOL_OPTIONS _JAVA_OPTIONS JDK_JAVA_OPTIONS GRADLE_OPTS; do
    if env "$variable=-Dnothing=1" sh "$here/consume-java.sh" "$staged" > "$work/environment.log" 2>&1; then
        fail "a-machine-that-sets-$variable: passed"
    elif grep -qF -- "$variable is set" "$work/environment.log"; then
        echo "ok: a-machine-that-sets-$variable refused"
    else
        fail "a-machine-that-sets-$variable: failed without saying so"
        sed 's/^/    /' "$work/environment.log" >&2
    fi
done

# Arguments are decoded by the locale of the machine: a machine without a UTF-8 locale still builds the consumer.
if LANG=C LC_ALL=C sh "$here/consume-java.sh" "$staged" > "$work/locale.log" 2>&1; then
    echo "ok: a-machine-with-the-posix-locale built the consumer without reading it"
else
    sed 's/^/    /' "$work/locale.log" >&2
    fail "a-machine-with-the-posix-locale: its locale reached the consumer"
fi

# The generator is the binary of the released image: a binary the repository built is refused for that step.
if OSTREL_BIN=/bin/true sh "$here/consume-java.sh" "$staged" > "$work/binary.log" 2>&1; then
    fail "a-generator-the-repository-built: passed"
elif grep -qF -- "is not the released artefact: a stub generator is taken from an image" "$work/binary.log"; then
    echo "ok: a-generator-the-repository-built refused"
else
    fail "a-generator-the-repository-built: failed without saying so"
    sed 's/^/    /' "$work/binary.log" >&2
fi

# Nothing to resolve is a consumer that does not build, and says so.
mkdir "$work/no-repository"
if sh "$here/consume-java.sh" "$work/no-repository" > "$work/no-repository.log" 2>&1; then
    fail "a-repository-without-the-modules: passed"
elif grep -qF -- "the consumer does not build from the staged repository of the release" "$work/no-repository.log"; then
    echo "ok: a-repository-without-the-modules refused"
else
    fail "a-repository-without-the-modules: failed without saying so"
    sed 's/^/    /' "$work/no-repository.log" >&2
fi

[ "$failures" -eq 0 ] || exit 1
echo "java-test: every case of a consumer that cannot count was refused"
