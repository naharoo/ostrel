#!/usr/bin/env sh
# Resolves the Java test kit of a version from Maven Central into a Gradle project of its own, starts a node through it
# from the image OSTREL_IMAGE names, and connects a client to it. Gradle answers a version its home has cached without
# asking Maven Central, so the home is a new one.
# Usage: OSTREL_IMAGE=<image> scripts/release/probe-kit-java.sh <version>
# OSTREL_GRADLEW names the Gradle wrapper.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
version=${1:?usage: probe-kit-java.sh <version>}
: "${OSTREL_IMAGE:?OSTREL_IMAGE names the image the node is started from}"
unset OSTREL_BIN
gradlew=${OSTREL_GRADLEW:-$root/sdks/java/gradlew}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

mkdir -p "$work/src/main/java"
printf 'rootProject.name = "probe"\n' > "$work/settings.gradle.kts"
cat > "$work/build.gradle.kts" <<BUILD
plugins {
    java
    application
}
repositories { mavenCentral() }
dependencies { implementation("io.github.naharoo:ostrel-testkit:$version") }
java { toolchain { languageVersion = JavaLanguageVersion.of(21) } }
application { mainClass = "Probe" }
BUILD
cat > "$work/src/main/java/Probe.java" <<'PROBE'
import io.github.naharoo.ostrel.testkit.NodeSource;
import io.github.naharoo.ostrel.testkit.OstrelNode;

public final class Probe {
  public static void main(String[] arguments) {
    String version = arguments[0];
    String image = System.getenv("OSTREL_IMAGE");
    try (OstrelNode node = OstrelNode.start()) {
      if (!(node.source() instanceof NodeSource.Image source) || !source.reference().equals(image)) {
        throw new IllegalStateException(
            "probe-kit-java: the node came from " + node.source() + ", not from the image " + image);
      }
      node.connect().close();
    }
    System.out.println(
        "probe-kit-java: ostrel-testkit " + version + " from Maven Central started a node from "
            + image + " and connected");
  }
}
PROBE
GRADLE_USER_HOME="$work/gradle-home" "$gradlew" --project-dir "$work" --quiet run --args="$version"
