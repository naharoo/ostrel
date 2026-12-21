"""Tests of central_bundle.py: the zip of a staging repository that the Central Portal takes as a deployment.
Run: python3 -I -m unittest discover -s scripts/release -p 'test_*.py'
"""

import io
import tempfile
import unittest
import zipfile
from pathlib import Path

import central_bundle


class BundleTest(unittest.TestCase):
    def setUp(self):
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.root = Path(self._temporary.name)
        self.staging = self.root / "staging"
        self.bundle = self.root / "bundle.zip"

    def stage(self, relative, content=b"x"):
        path = self.staging / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content)

    def names(self):
        with zipfile.ZipFile(self.bundle) as archive:
            return archive.namelist()

    def test_the_bundle_holds_every_file_of_the_group_under_its_repository_path_in_sorted_order(self):
        self.stage("io/github/naharoo/ostrel-sdk/0.1.0/ostrel-sdk-0.1.0.pom")
        self.stage("io/github/naharoo/ostrel-sdk/0.1.0/ostrel-sdk-0.1.0.jar.asc")
        self.stage("io/github/naharoo/ostrel-testkit/0.1.0/ostrel-testkit-0.1.0.pom")

        central_bundle.build(self.staging, "io.github.naharoo", self.bundle)

        self.assertEqual(
            self.names(),
            [
                "io/github/naharoo/ostrel-sdk/0.1.0/ostrel-sdk-0.1.0.jar.asc",
                "io/github/naharoo/ostrel-sdk/0.1.0/ostrel-sdk-0.1.0.pom",
                "io/github/naharoo/ostrel-testkit/0.1.0/ostrel-testkit-0.1.0.pom",
            ],
        )

    def test_a_file_of_another_group_is_left_out(self):
        self.stage("io/github/naharoo/ostrel-sdk/0.1.0/a.pom")
        self.stage("org/other/thing/1.0/thing-1.0.pom")
        self.stage("maven-metadata.xml")

        central_bundle.build(self.staging, "io.github.naharoo", self.bundle)

        self.assertEqual(self.names(), ["io/github/naharoo/ostrel-sdk/0.1.0/a.pom"])

    def test_gradles_index_of_the_staging_repository_is_not_part_of_the_deployment(self):
        """`maven-metadata.xml` is how we stage, not what a consumer resolves: Central keeps its own metadata
        for the coordinates it serves. Nothing signs it, and Sonatype's own plugin deletes it before bundling.
        """
        self.stage("io/github/naharoo/ostrel-sdk/0.1.0/ostrel-sdk-0.1.0.pom")
        self.stage("io/github/naharoo/ostrel-sdk/maven-metadata.xml")
        self.stage("io/github/naharoo/ostrel-sdk/maven-metadata.xml.sha512")
        self.stage("io/github/naharoo/ostrel-testkit/maven-metadata.xml")

        central_bundle.build(self.staging, "io.github.naharoo", self.bundle)

        self.assertEqual(self.names(), ["io/github/naharoo/ostrel-sdk/0.1.0/ostrel-sdk-0.1.0.pom"])

    def test_a_staging_repository_of_nothing_but_the_index_is_refused(self):
        self.stage("io/github/naharoo/ostrel-sdk/maven-metadata.xml")

        with self.assertRaises(central_bundle.NothingToBundle):
            central_bundle.build(self.staging, "io.github.naharoo", self.bundle)

    def test_what_the_deployment_holds_can_be_listed_without_writing_it(self):
        self.stage("io/github/naharoo/ostrel-sdk/0.1.0/a.pom")
        self.stage("io/github/naharoo/ostrel-sdk/maven-metadata.xml")
        output = io.StringIO()

        status = central_bundle.main(
            ["--list", str(self.staging), "io.github.naharoo"], output, io.StringIO()
        )

        self.assertEqual(
            (status, output.getvalue()), (0, "io/github/naharoo/ostrel-sdk/0.1.0/a.pom\n")
        )
        self.assertFalse(self.bundle.exists())

    def test_the_same_staging_repository_gives_the_same_bytes_whenever_it_is_bundled(self):
        self.stage("io/github/naharoo/ostrel-sdk/0.1.0/a.pom", b"content")
        again = self.root / "again.zip"

        central_bundle.build(self.staging, "io.github.naharoo", self.bundle)
        central_bundle.build(self.staging, "io.github.naharoo", again)

        self.assertEqual(self.bundle.read_bytes(), again.read_bytes())

    def test_a_staging_repository_with_nothing_of_the_group_is_refused(self):
        self.stage("org/other/thing/1.0/thing-1.0.pom")

        with self.assertRaises(central_bundle.NothingToBundle) as raised:
            central_bundle.build(self.staging, "io.github.naharoo", self.bundle)

        self.assertEqual(str(raised.exception), f"{self.staging} holds no file of io.github.naharoo")
        self.assertFalse(self.bundle.exists())

    def test_the_command_line_prints_what_it_wrote(self):
        self.stage("io/github/naharoo/ostrel-sdk/0.1.0/a.pom")
        output = io.StringIO()

        status = central_bundle.main(
            [str(self.staging), "io.github.naharoo", str(self.bundle)], output, io.StringIO()
        )

        self.assertEqual((status, output.getvalue()), (0, f"central_bundle: {self.bundle} holds 1 files\n"))


if __name__ == "__main__":
    unittest.main()
