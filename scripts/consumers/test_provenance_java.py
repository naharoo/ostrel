"""Tests of the provenance rule for a Java consumer: what its build files, its tree and the Gradle home it was built
with may hold, and where the JVM that ran it loaded its classes from, must show before its call counts."""

import hashlib
import json
import tempfile
import unittest
from pathlib import Path

import provenance

VERSION = "0.1.0"
SDK_JAR = f"io/github/naharoo/ostrel-sdk/{VERSION}/ostrel-sdk-{VERSION}.jar"
GUAVA = "caches/modules-2/files-2.1/com.google.guava/guava/33.7.2/abc/guava-33.7.2.jar"
LIMIT = "only the jar of the staged repository carries ostrel"


class Directory(unittest.TestCase):
    def setUp(self):
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.root = Path(self._temporary.name).resolve()
        self.staged = self.root / "staged"
        self.gradle_home = self.root / "gradle-home"
        self.consumer = self.root / "work" / "consumer"
        self.consumer.mkdir(parents=True)

    def write(self, path, text="x"):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path


class SourcesTest(Directory):
    BUILD = (
        'plugins { application }\n'
        'repositories {\n'
        '    exclusiveContent {\n'
        '        forRepository { maven { url = uri("file://$stagedRepository") } }\n'
        '        filter { includeGroup("io.github.naharoo") }\n'
        '    }\n'
        '    mavenCentral()\n'
        '}\n'
        'dependencies {\n'
        '    implementation("io.github.naharoo:ostrel-sdk:$ostrelVersion")\n'
        '}\n'
    )
    SETTINGS = 'rootProject.name = "consumer"\n'

    def problems(self, build=None, settings=None):
        self.write(self.consumer / "build.gradle.kts", self.BUILD if build is None else build)
        self.write(self.consumer / "settings.gradle.kts", self.SETTINGS if settings is None else settings)
        return provenance.check_java_sources(self.consumer)

    def test_the_template_has_nothing_to_say(self):
        self.assertEqual(self.problems(), [])

    def test_maven_local_is_named(self):
        build = self.BUILD.replace("    mavenCentral()", "    mavenLocal()\n    mavenCentral()")
        self.assertIn(
            "build.gradle.kts: mavenLocal(): the Maven repository of the machine, which a build can find an ostrel "
            "module in",
            self.problems(build),
        )

    def test_a_repository_that_is_not_the_staged_one_or_maven_central_is_named(self):
        build = self.BUILD.replace("    mavenCentral()", '    mavenCentral()\n    maven { url = uri("http://x/") }')
        self.assertIn(
            "build.gradle.kts: a repository other than the staged one and Maven Central", "\n".join(self.problems(build))
        )

    def test_a_build_that_does_not_bind_the_staged_repository_exclusively_is_named(self):
        build = self.BUILD.replace("exclusiveContent", "content")
        self.assertIn(
            "build.gradle.kts: the staged repository is not bound exclusively to io.github.naharoo, so another "
            "repository can answer for an ostrel module",
            self.problems(build),
        )

    def test_each_route_names_itself(self):
        routes = {
            'flatDir { dirs("x") }': "flatDir, a directory of jars that answers for any module name",
            'implementation(files("x.jar"))': "a file dependency, which names a jar by its path and not by the module the release published",
            'implementation(fileTree("x"))': "a file dependency, which names a jar by its path and not by the module the release published",
            'implementation(project(":x"))': "a project dependency, which resolves to a project of a build and not to the staged module",
            "resolutionStrategy.dependencySubstitution { }": "dependency substitution, which redirects a module to anything",
            "resolutionStrategy.force(\"a:b:1\")": "a resolution strategy, which forces or redirects a module",
            "resolutionStrategy.eachDependency { }": "a resolution strategy, which forces or redirects a module",
        }
        for route, message in routes.items():
            with self.subTest(route=route):
                self.assertIn(f"build.gradle.kts: {message}", self.problems(self.BUILD + route + "\n"))

    def test_a_composite_build_is_named(self):
        self.assertIn(
            "settings.gradle.kts: a composite build, which substitutes a project of the repository for the module the "
            "release published",
            self.problems(settings=self.SETTINGS + 'includeBuild("../sdks/java")\n'),
        )

    def test_a_settings_file_that_says_more_than_the_name_is_named(self):
        self.assertIn(
            "settings.gradle.kts: holds more than the name of the project: dependencyResolutionManagement { }",
            self.problems(settings=self.SETTINGS + "dependencyResolutionManagement { }\n"),
        )

    def test_comments_and_blank_lines_of_the_settings_file_say_nothing(self):
        self.assertEqual(self.problems(settings="// the project\n\n" + self.SETTINGS), [])

    def test_the_files_that_change_what_a_build_reads_are_named(self):
        files = {
            "gradle.properties": "gradle.properties: properties of the build can move where modules come from and how the JVM starts",
            "init.gradle": "init.gradle: an init script changes every build that reads it",
            "init.gradle.kts": "init.gradle.kts: an init script changes every build that reads it",
            "init.d/redirect.gradle": "init.d/redirect.gradle: an init script changes every build that reads it",
            "buildSrc/build.gradle.kts": "buildSrc: a build of its own that runs before the consumer's and can change it",
            "gradle/libs.versions.toml": "gradle/libs.versions.toml: a catalog of the consumer's own, which can name any module",
            "gradle/wrapper/gradle-wrapper.properties": "gradle/wrapper/gradle-wrapper.properties: a wrapper of the consumer's own, which downloads any Gradle",
            "libs/shaded.jar": "libs/shaded.jar: a jar in the consumer's own tree, which can carry ostrel classes under their own names",
        }
        for name, message in files.items():
            with self.subTest(name=name):
                self.write(self.consumer / name)
                self.assertIn(message, provenance.check_java_sources(self.consumer))

    def test_a_generated_stub_in_the_tree_is_named(self):
        self.write(self.consumer / "src/main/java/consumer/words/v1/Words.java", "// Generated by protoc-gen-ostrel from the contract `x`.\n")
        self.assertIn(
            "src/main/java/consumer/words/v1/Words.java: a generated stub lies in the consumer's own tree, so it was not "
            "written by the installed codegen at build time",
            provenance.check_source_tree(self.consumer),
        )


class AncestorsTest(Directory):
    def test_a_settings_file_above_the_consumer_is_named(self):
        above = self.write(self.root / "settings.gradle.kts")
        self.assertEqual(
            provenance.check_java_ancestors(self.consumer),
            [f"{above}: a settings.gradle.kts above the consumer, which Gradle reads when the consumer's own is absent"],
        )

    def test_a_groovy_settings_file_above_the_consumer_is_named(self):
        above = self.write(self.root / "work" / "settings.gradle")
        self.assertEqual(
            provenance.check_java_ancestors(self.consumer),
            [f"{above}: a settings.gradle above the consumer, which Gradle reads when the consumer's own is absent"],
        )

    def test_a_properties_file_above_the_consumer_is_named(self):
        above = self.write(self.root / "gradle.properties")
        self.assertEqual(
            provenance.check_java_ancestors(self.consumer),
            [f"{above}: a gradle.properties above the consumer, which a build that has no settings file of its own reads"],
        )

    def test_nothing_above_is_nothing_to_say(self):
        self.assertEqual(provenance.check_java_ancestors(self.consumer), [])


class GradleHomeTest(Directory):
    def test_an_empty_home_has_nothing_to_say(self):
        self.gradle_home.mkdir()
        self.assertEqual(provenance.check_java_gradle_home(self.gradle_home), [])

    def test_what_the_build_wrote_has_nothing_to_say(self):
        self.write(self.gradle_home / "caches/modules-2/x")
        self.write(self.gradle_home / "wrapper/dists/gradle/x")
        self.write(self.gradle_home / "daemon/9/registry.bin")
        self.assertEqual(provenance.check_java_gradle_home(self.gradle_home), [])

    def test_an_init_script_is_named(self):
        self.write(self.gradle_home / "init.d/redirect.gradle")
        self.assertEqual(
            provenance.check_java_gradle_home(self.gradle_home),
            ["init.d/redirect.gradle: an init script in the Gradle user home changes every build that reads it"],
        )

    def test_an_init_script_beside_the_home_is_named(self):
        self.write(self.gradle_home / "init.gradle.kts")
        self.assertEqual(
            provenance.check_java_gradle_home(self.gradle_home),
            ["init.gradle.kts: an init script in the Gradle user home changes every build that reads it"],
        )

    def test_an_init_script_in_an_unpacked_distribution_is_named_and_its_readme_is_not(self):
        distribution = "wrapper/dists/gradle-9.9.4-bin/hash/gradle-9.9.4"
        self.write(self.gradle_home / distribution / "init.d/readme.txt")
        self.write(self.gradle_home / distribution / "lib/gradle-core.jar")
        self.assertEqual(provenance.check_java_gradle_home(self.gradle_home), [])
        self.write(self.gradle_home / distribution / "init.d/redirect.gradle")
        self.assertEqual(
            provenance.check_java_gradle_home(self.gradle_home),
            [
                f"{distribution}/init.d/redirect.gradle: an init script in the Gradle distribution "
                "changes every build that runs it"
            ],
        )

    def test_properties_of_the_home_are_named(self):
        self.write(self.gradle_home / "gradle.properties")
        self.assertEqual(
            provenance.check_java_gradle_home(self.gradle_home),
            ["gradle.properties: properties in the Gradle user home change every build that reads them"],
        )


WRAPPER_PROPERTIES = (
    "distributionBase=GRADLE_USER_HOME\n"
    "distributionSha256Sum=%s\n"
    "distributionUrl=https\\://services.gradle.org/distributions/gradle-9.9.4-bin.zip\n"
)


class GradleDistributionTest(Directory):
    def setUp(self):
        super().setUp()
        self.zip = self.write(self.root / "gradle-9.9.4-bin.zip", "the distribution")
        self.sum = hashlib.sha256(b"the distribution").hexdigest()

    def test_a_distribution_whose_bytes_are_the_pinned_ones_has_nothing_to_say(self):
        self.assertEqual(provenance.check_java_gradle_distribution(self.zip, WRAPPER_PROPERTIES % self.sum), [])

    def test_a_distribution_of_other_bytes_is_named_with_both_sums(self):
        self.zip.write_text("another distribution")
        other = hashlib.sha256(b"another distribution").hexdigest()
        self.assertEqual(
            provenance.check_java_gradle_distribution(self.zip, WRAPPER_PROPERTIES % self.sum),
            [f"gradle-9.9.4-bin.zip: the sha256 of the distribution is {other}, and the wrapper pins {self.sum}"],
        )

    def test_a_wrapper_that_pins_no_checksum_is_named_since_nothing_would_say_what_a_cache_holds(self):
        self.assertEqual(
            provenance.check_java_gradle_distribution(self.zip, "distributionUrl=https\\://x/gradle-9.9.4-bin.zip\n"),
            ["the wrapper pins no distributionSha256Sum: a cached distribution cannot be told from another"],
        )

    def test_a_missing_distribution_is_named(self):
        self.zip.unlink()
        self.assertEqual(
            provenance.check_java_gradle_distribution(self.zip, WRAPPER_PROPERTIES % self.sum),
            [f"{self.zip}: no such distribution"],
        )

    def test_the_distribution_is_named_by_the_file_its_url_ends_with(self):
        self.assertEqual(provenance.gradle_distribution_name(WRAPPER_PROPERTIES % self.sum), "gradle-9.9.4-bin.zip")

    def test_the_url_is_read_without_the_escapes_of_a_properties_file(self):
        self.assertEqual(
            provenance.gradle_distribution_url(WRAPPER_PROPERTIES % self.sum),
            "https://services.gradle.org/distributions/gradle-9.9.4-bin.zip",
        )

    def test_the_directory_the_wrapper_unpacks_a_distribution_in_is_the_name_and_the_hash_of_its_url(self):
        self.assertEqual(
            provenance.gradle_distribution_store(WRAPPER_PROPERTIES % self.sum),
            "wrapper/dists/gradle-9.9.4-bin/cz5288b31tb0e8cpplasp7z5l",
        )

    def test_a_wrapper_without_a_distribution_url_is_refused(self):
        with self.assertRaises(ValueError):
            provenance.gradle_distribution_name("distributionBase=GRADLE_USER_HOME\n")


class StubTest(Directory):
    def stubs(self, runtime=f"^{VERSION}", marked=True):
        directory = self.root / "stubs" / "consumer" / "words" / "v1"
        header = "// Generated by protoc-gen-ostrel from the contract `consumer.words.v1`. Do not edit.\n" if marked else ""
        self.write(directory / "Words.java", header + "public final class Words {}\n")
        self.write(
            directory / "ConsumerWordsV1Descriptor.java",
            header + f'public final class D {{\n    public static final String REQUIRED_RUNTIME = "{runtime}";\n'
            "    static void requireRuntime() {\n        Runtime.require(REQUIRED_RUNTIME);\n    }\n}\n",
        )
        return self.root / "stubs"

    def test_the_stub_of_the_release_has_nothing_to_say(self):
        self.assertEqual(provenance.check_java_stub(self.stubs(), VERSION), [])

    def test_no_stub_is_named(self):
        empty = self.root / "none"
        empty.mkdir()
        self.assertEqual(
            provenance.check_java_stub(empty, VERSION), [f"{empty}: the generator wrote no stub of the contract there"]
        )

    def test_a_stub_without_the_mark_of_the_generator_is_named(self):
        self.assertEqual(
            provenance.check_java_stub(self.stubs(marked=False), VERSION),
            [
                "ConsumerWordsV1Descriptor.java: the file does not carry the mark of protoc-gen-ostrel",
                "Words.java: the file does not carry the mark of protoc-gen-ostrel",
            ],
        )

    def test_a_stub_of_another_runtime_is_named(self):
        self.assertEqual(
            provenance.check_java_stub(self.stubs(runtime="^0.0.9"), VERSION),
            [
                "ConsumerWordsV1Descriptor.java: the stub requires runtime ^0.0.9, and the release's generator "
                f"writes ^{VERSION}"
            ],
        )


class ResolutionTest(Directory):
    def setUp(self):
        super().setUp()
        self.jar = self.write(self.staged / SDK_JAR, "the jar of the release")
        self.write(Path(f"{self.jar}.sha256"), hashlib.sha256(self.jar.read_bytes()).hexdigest())
        self.guava = self.write(self.gradle_home / GUAVA)
        self.classes = self.consumer / "build" / "classes" / "java" / "main"
        self.classes.mkdir(parents=True)
        self.reports = self.root / "reports"
        self.reports.mkdir()
        self.number = 0

    def report(self, command="call", **changes):
        report = {
            "command": command,
            "class_path": f"{self.classes}:{self.jar}:{self.guava}",
            "module_path": "",
            "jnu_encoding": "UTF-8",
            "environment": {name: None for name in provenance.JAVA_ENVIRONMENT},
            "locations": sorted([str(self.classes), str(self.jar), str(self.guava)]),
            "classes": {
                "consumer.App": str(self.classes),
                "io.github.naharoo.ostrel.sdk.Ostrel": str(self.jar),
            },
            "unnamed": [],
        }
        report.update(changes)
        report["classes"] = {
            name: [where] if isinstance(where, str) else where for name, where in report["classes"].items()
        }
        self.number += 1
        (self.reports / f"{self.number}.json").write_text(json.dumps(report))

    def problems(self, commands=("call",), require=("ostrel-sdk",)):
        return provenance.check_java_resolution(
            provenance.read_java_reports(self.reports),
            self.consumer,
            self.staged,
            VERSION,
            self.gradle_home,
            list(commands),
            list(require),
        )

    def test_a_run_that_loaded_the_staged_jar_has_nothing_to_say(self):
        self.report()
        self.assertEqual(self.problems(), [])

    def test_the_classes_of_the_jdk_have_nothing_to_say(self):
        self.report(locations=[str(self.jar), "jrt:/java.xml.crypto", "jrt:/jdk.localedata"])
        self.assertEqual(self.problems(), [])

    def test_a_url_that_is_not_the_jdk_is_named(self):
        self.report(locations=[str(self.jar), "http://example.invalid/x.jar"])
        self.assertIn(
            "call: classes were loaded from http://example.invalid/x.jar, which is not what the build resolved",
            self.problems(),
        )

    def test_a_staged_repository_named_through_a_link_has_nothing_to_say(self):
        link = self.root / "link"
        link.symlink_to(self.staged)
        self.report()
        self.assertEqual(
            provenance.check_java_resolution(
                provenance.read_java_reports(self.reports),
                self.consumer,
                link,
                VERSION,
                self.gradle_home,
                ["call"],
                ["ostrel-sdk"],
            ),
            [],
        )

    def test_a_command_the_probe_never_saw_is_named(self):
        self.report("describe")
        self.assertEqual(self.problems(("describe", "call")), ["no report for the command call: the probe saw no run of it"])

    def test_an_ostrel_class_from_another_jar_is_named(self):
        decoy = self.write(self.root / "decoy.jar")
        self.report(classes={"io.github.naharoo.ostrel.sdk.Ostrel": str(decoy)}, locations=[str(decoy)])
        self.assertIn(
            f"call: io.github.naharoo.ostrel.sdk.Ostrel was loaded from {decoy}, and {LIMIT}", self.problems()
        )

    def test_an_ostrel_class_from_a_directory_of_the_repository_is_named(self):
        built = self.root / "sdks" / "java" / "ostrel-sdk" / "build" / "classes"
        built.mkdir(parents=True)
        self.report(classes={"io.github.naharoo.ostrel.sdk.Ostrel": str(built)}, locations=[str(built)])
        self.assertIn(f"call: io.github.naharoo.ostrel.sdk.Ostrel was loaded from {built}, and {LIMIT}", self.problems())

    def test_a_staged_jar_whose_bytes_are_not_those_of_its_checksum_is_named(self):
        self.jar.write_text("not the jar of the release")
        self.report()
        self.assertIn(
            f"call: {self.jar}: the jar that was loaded is not the one its checksum names, "
            "the sha256 of the release's bytes",
            self.problems(),
        )

    def test_a_class_path_entry_that_nothing_resolved_is_named(self):
        decoy = self.write(self.root / "decoy.jar")
        self.report(class_path=f"{decoy}:{self.jar}")
        self.assertIn(
            f"call: the class path holds {decoy}, which is not what the build resolved from the staged repository "
            "or Maven Central",
            self.problems(),
        )

    def test_a_class_loaded_from_a_place_that_nothing_resolved_is_named(self):
        decoy = self.write(self.root / "decoy.jar")
        self.report(locations=[str(self.jar), str(decoy)])
        self.assertIn(f"call: classes were loaded from {decoy}, which is not what the build resolved", self.problems())

    def test_an_ostrel_module_in_the_cache_of_the_gradle_home_is_named(self):
        cached = self.write(self.gradle_home / "caches/modules-2/files-2.1/io.github.naharoo/ostrel-sdk/0.1.0/x/ostrel-sdk-0.1.0.jar")
        self.report(class_path=f"{cached}")
        self.assertIn(
            f"call: the class path holds {cached}, which is not what the build resolved from the staged repository or Maven Central",
            self.problems(),
        )

    def test_a_class_defined_from_bytes_with_no_location_is_named_whatever_its_name(self):
        self.report(
            classes={
                "consumer.App": str(self.classes),
                "consumer.Forged": "<none>",
                "io.github.naharoo.ostrel.sdk.Forged": "<none>",
                "io.github.naharoo.ostrel.sdk.Ostrel": str(self.jar),
            }
        )
        self.assertEqual(
            self.problems(),
            [
                "call: consumer.Forged was loaded from <none>, not from the consumer's own build",
                f"call: io.github.naharoo.ostrel.sdk.Forged was loaded from <none>, and {LIMIT}",
            ],
        )

    def test_a_name_defined_from_the_build_and_again_from_nowhere_is_named_for_the_second(self):
        self.report(
            classes={
                "consumer.App": [str(self.classes), "<none>"],
                "io.github.naharoo.ostrel.sdk.Ostrel": [str(self.jar)],
            }
        )
        self.assertEqual(
            self.problems(), ["call: consumer.App was loaded from <none>, not from the consumer's own build"]
        )

    def test_a_class_with_no_name_defined_from_no_location_is_named(self):
        self.report(unnamed=["<none>"])
        self.assertEqual(
            self.problems(),
            ["call: a class with no name was defined from <none>, which is not what the build resolved"],
        )

    def test_a_class_with_no_name_defined_from_what_the_build_resolved_has_nothing_to_say(self):
        self.report(unnamed=[str(self.guava)])
        self.assertEqual(self.problems(), [])

    def test_a_class_of_the_consumer_from_elsewhere_is_named(self):
        elsewhere = self.root / "elsewhere"
        elsewhere.mkdir()
        self.report(classes={"consumer.App": str(elsewhere), "io.github.naharoo.ostrel.sdk.Ostrel": str(self.jar)})
        self.assertIn(f"call: consumer.App was loaded from {elsewhere}, not from the consumer's own build", self.problems())

    def test_a_run_that_loaded_nothing_of_a_required_artefact_is_named(self):
        self.report(classes={"consumer.App": str(self.classes)})
        self.assertEqual(self.problems(), ["call: the consumer loaded nothing from ostrel-sdk"])

    def test_a_variable_of_the_environment_is_named(self):
        environment = {name: None for name in provenance.JAVA_ENVIRONMENT} | {"JAVA_TOOL_OPTIONS": "-javaagent:x.jar"}
        self.report(environment=environment)
        self.assertEqual(self.problems(), ["call: JAVA_TOOL_OPTIONS was -javaagent:x.jar in the consumer's process"])

    def test_a_module_path_is_named(self):
        self.report(module_path="/x/modules")
        self.assertEqual(
            self.problems(), ["call: the module path was /x/modules, which adds code the class path does not name"]
        )

    def test_a_jvm_that_decodes_its_arguments_as_ascii_is_named(self):
        self.report(jnu_encoding="ANSI_X3.4-1968")
        self.assertEqual(self.problems(), ["call: the JVM decoded its arguments as ANSI_X3.4-1968, not UTF-8"])

    def test_every_command_is_judged_on_its_own(self):
        self.report("describe")
        decoy = self.write(self.root / "decoy.jar")
        self.report("respond", classes={"io.github.naharoo.ostrel.sdk.Ostrel": str(decoy)}, locations=[str(decoy)])
        self.report("call")
        problems = self.problems(("describe", "respond", "call"))
        self.assertTrue(problems)
        self.assertTrue(all(problem.startswith("respond: ") for problem in problems), problems)


if __name__ == "__main__":
    unittest.main()
