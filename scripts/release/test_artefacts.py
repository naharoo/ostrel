"""Tests of artefacts.py against artefacts the tests build themselves: each case builds a package that is right,
or right but for one thing, and compares the problems the checker reports with exactly what it must say.
Run: python3 -I -m unittest discover -s scripts/release -p 'test_*.py'
"""

import hashlib
import io
import json
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

import artefacts

VERSION = "0.1.0"
REPOSITORY = "https://github.com/naharoo/ostrel"
CRATES = ["ostrel-gateway-proto", "ostrel-sdk", "ostrel-codegen"]


def add_tar_member(archive, name, content=b"", kind=tarfile.REGTYPE, link=""):
    info = tarfile.TarInfo(name)
    info.type = kind
    info.linkname = link
    if kind == tarfile.REGTYPE:
        info.size = len(content)
        archive.addfile(info, io.BytesIO(content))
    else:
        archive.addfile(info)


def manifest(name, version=VERSION, extra_package="", dependencies=""):
    return (
        f'[package]\nname = "{name}"\nversion = "{version}"\nedition = "2024"\n'
        f'license = "Apache-2.0"\ndescription = "A crate."\nrepository = "{REPOSITORY}"\n'
        f'readme = "README.md"\n{extra_package}\n[dependencies]\n{dependencies}'
    ).encode()


def write_crate(directory, name, version=VERSION, files=None, cargo=None):
    root = f"{name}-{version}"
    members = {
        "Cargo.toml": cargo if cargo is not None else manifest(name, version),
        "README.md": b"# readme\n",
        "LICENSE": b"Apache License\n",
        "src/lib.rs": b"//! A crate.\n",
    }
    if name == "ostrel-gateway-proto":
        members["proto/ostrel/options.proto"] = b'syntax = "proto3";\n'
        members["proto/ostrel/gateway/v1/gateway.proto"] = b'syntax = "proto3";\n'
        members["build.rs"] = b"fn main() {}\n"
    members.update(files or {})
    path = Path(directory) / f"{name}-{version}.crate"
    with tarfile.open(path, "w:gz") as archive:
        for member, content in members.items():
            if content is None:
                continue
            if isinstance(content, tuple):
                add_tar_member(archive, f"{root}/{member}", kind=tarfile.SYMTYPE, link=content[1])
            else:
                add_tar_member(archive, f"{root}/{member}", content)
    return path


def good_crates(directory):
    for name in CRATES:
        write_crate(directory, name)


class CratesTest(unittest.TestCase):
    def setUp(self):
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.directory = Path(self._temporary.name)

    def check(self):
        return artefacts.check_crates(self.directory, VERSION, CRATES)

    def test_the_three_crates_as_they_must_be_have_no_problem(self):
        good_crates(self.directory)

        self.assertEqual(self.check(), [])

    def test_a_missing_crate_is_reported_by_name(self):
        for name in CRATES[:2]:
            write_crate(self.directory, name)

        self.assertEqual(
            self.check(), ["crates: ostrel-codegen-0.1.0.crate is missing"]
        )

    def test_a_crate_nobody_listed_is_reported(self):
        good_crates(self.directory)
        write_crate(self.directory, "ostrel-proto")

        self.assertEqual(
            self.check(),
            ["crates: ostrel-proto-0.1.0.crate is not one of the crates to publish"],
        )

    def test_a_crate_of_another_version_than_the_workspace_is_reported(self):
        good_crates(self.directory)
        (self.directory / "ostrel-sdk-0.1.0.crate").unlink()
        write_crate(self.directory, "ostrel-sdk", "0.2.0")

        self.assertEqual(
            self.check(),
            [
                "crates: ostrel-sdk-0.1.0.crate is missing",
                "crates: ostrel-sdk-0.2.0.crate is not one of the crates to publish",
            ],
        )

    def test_a_manifest_that_declares_another_version_than_its_file_name_is_reported(self):
        good_crates(self.directory)
        write_crate(self.directory, "ostrel-sdk", cargo=manifest("ostrel-sdk", "0.3.0"))

        self.assertEqual(
            self.check(),
            ["ostrel-sdk-0.1.0.crate: Cargo.toml says version 0.3.0, not 0.1.0"],
        )

    def test_a_licence_other_than_apache_2_0_is_reported(self):
        good_crates(self.directory)
        cargo = manifest("ostrel-sdk").replace(b'"Apache-2.0"', b'"MIT"')
        write_crate(self.directory, "ostrel-sdk", cargo=cargo)

        self.assertEqual(
            self.check(),
            ["ostrel-sdk-0.1.0.crate: Cargo.toml says license MIT, not Apache-2.0"],
        )

    def test_a_manifest_without_a_description_a_repository_or_a_readme_names_each_gap(self):
        good_crates(self.directory)
        cargo = (
            b'[package]\nname = "ostrel-sdk"\nversion = "0.1.0"\nedition = "2024"\n'
            b'license = "Apache-2.0"\n[dependencies]\n'
        )
        write_crate(self.directory, "ostrel-sdk", cargo=cargo)

        self.assertEqual(
            self.check(),
            [
                "ostrel-sdk-0.1.0.crate: Cargo.toml has no description",
                f"ostrel-sdk-0.1.0.crate: Cargo.toml says repository None, not {REPOSITORY}",
                "ostrel-sdk-0.1.0.crate: Cargo.toml says readme None, not README.md",
            ],
        )

    def test_a_crate_without_its_licence_or_its_readme_names_each_missing_file(self):
        good_crates(self.directory)
        write_crate(self.directory, "ostrel-codegen", files={"LICENSE": None, "README.md": None})

        self.assertEqual(
            self.check(),
            [
                "ostrel-codegen-0.1.0.crate: LICENSE is not in the package",
                "ostrel-codegen-0.1.0.crate: README.md is not in the package",
            ],
        )

    def test_the_gateway_crate_without_one_of_its_protos_is_reported(self):
        good_crates(self.directory)
        write_crate(
            self.directory,
            "ostrel-gateway-proto",
            files={"proto/ostrel/gateway/v1/gateway.proto": None},
        )

        self.assertEqual(
            self.check(),
            [
                "ostrel-gateway-proto-0.1.0.crate: "
                "proto/ostrel/gateway/v1/gateway.proto is not in the package"
            ],
        )

    def test_a_proto_that_the_package_holds_as_a_link_is_reported(self):
        good_crates(self.directory)
        write_crate(
            self.directory,
            "ostrel-gateway-proto",
            files={"proto/ostrel/options.proto": ("link", "../../../../proto/ostrel/options.proto")},
        )

        self.assertEqual(
            self.check(),
            [
                "ostrel-gateway-proto-0.1.0.crate: "
                "proto/ostrel/options.proto is a link, not a file of the package"
            ],
        )

    def test_a_file_the_package_must_not_carry_is_reported(self):
        good_crates(self.directory)
        write_crate(
            self.directory,
            "ostrel-sdk",
            files={
                "tests/e2e.rs": b"",
                "target/debug/x": b"",
                ".brief/notes.md": b"",
                "proto/ostrel/internal/v1/records.proto": b"",
            },
        )

        self.assertEqual(
            self.check(),
            [
                "ostrel-sdk-0.1.0.crate: .brief/notes.md must not be in the package",
                "ostrel-sdk-0.1.0.crate: proto/ostrel/internal/v1/records.proto must not be in the package",
                "ostrel-sdk-0.1.0.crate: target/debug/x must not be in the package",
                "ostrel-sdk-0.1.0.crate: tests/e2e.rs must not be in the package",
            ],
        )

    def test_a_dependency_on_an_unpublished_crate_of_the_workspace_is_reported(self):
        good_crates(self.directory)
        cargo = manifest(
            "ostrel-sdk", dependencies='ostrel-proto = { version = "0.1.0" }\n'
        )
        write_crate(self.directory, "ostrel-sdk", cargo=cargo)

        self.assertEqual(
            self.check(),
            [
                "ostrel-sdk-0.1.0.crate: depends on ostrel-proto, "
                "which is not one of the crates to publish"
            ],
        )

    def test_a_dependency_on_a_published_crate_that_does_not_match_the_version_is_reported(self):
        good_crates(self.directory)
        cargo = manifest(
            "ostrel-sdk",
            dependencies='ostrel-gateway-proto = { version = "=0.2.0" }\n',
        )
        write_crate(self.directory, "ostrel-sdk", cargo=cargo)

        self.assertEqual(
            self.check(),
            [
                "ostrel-sdk-0.1.0.crate: depends on ostrel-gateway-proto =0.2.0, "
                "which is not the exact requirement =0.1.0"
            ],
        )

    def test_a_dependency_that_is_not_pinned_to_the_exact_version_is_reported(self):
        for requirement in ("0.1.0", "^0.1.0", "~0.1.0", ">=0.1.0", "0.1", "*"):
            with self.subTest(requirement=requirement):
                good_crates(self.directory)
                cargo = manifest(
                    "ostrel-sdk",
                    dependencies=f'ostrel-gateway-proto = {{ version = "{requirement}" }}\n',
                )
                write_crate(self.directory, "ostrel-sdk", cargo=cargo)

                self.assertEqual(
                    self.check(),
                    [
                        f"ostrel-sdk-0.1.0.crate: depends on ostrel-gateway-proto {requirement}, "
                        "which is not the exact requirement =0.1.0"
                    ],
                )

    def test_a_dependency_pinned_to_the_exact_version_has_no_problem(self):
        good_crates(self.directory)
        cargo = manifest(
            "ostrel-sdk",
            dependencies='ostrel-gateway-proto = { version = "=0.1.0" }\n',
        )
        write_crate(self.directory, "ostrel-sdk", cargo=cargo)

        self.assertEqual(self.check(), [])

    def test_a_dependency_that_still_names_a_path_is_reported(self):
        good_crates(self.directory)
        cargo = manifest(
            "ostrel-sdk",
            dependencies='ostrel-gateway-proto = { version = "=0.1.0", path = "../x" }\n',
        )
        write_crate(self.directory, "ostrel-sdk", cargo=cargo)

        self.assertEqual(
            self.check(),
            ["ostrel-sdk-0.1.0.crate: dependency ostrel-gateway-proto names a path"],
        )

    def test_a_file_that_is_not_a_gzip_archive_is_reported(self):
        good_crates(self.directory)
        (self.directory / "ostrel-sdk-0.1.0.crate").write_bytes(b"not an archive")

        self.assertEqual(
            self.check(),
            ["ostrel-sdk-0.1.0.crate: cannot be read as a gzip archive"],
        )


def write_tarball(directory, name, members):
    path = Path(directory) / name
    with tarfile.open(path, "w:gz") as archive:
        for member, content in members.items():
            add_tar_member(archive, f"package/{member}", content)
    return path


def package_json(name, version=VERSION, dependencies=None, extra=None):
    document = {
        "name": name,
        "version": version,
        "license": "Apache-2.0",
        "description": "A package.",
        "repository": {"type": "git", "url": f"git+{REPOSITORY}.git"},
        "engines": {"node": ">=22"},
        "publishConfig": {"access": "public"},
    }
    if dependencies:
        document["dependencies"] = dependencies
    document.update(extra or {})
    return json.dumps(document).encode()


def good_npm_members(name, version=VERSION, dependencies=None, extra=None):
    return {
        "package.json": package_json(name, version, dependencies, extra),
        "README.md": b"# readme\n",
        "LICENSE": b"Apache License\n",
        "dist/index.js": b"export {};\n",
        "dist/index.d.ts": b"export {};\n",
    }


NPM_PACKAGES = ["@naharoo/ostrel-sdk", "@naharoo/ostrel-testkit"]


def good_npm(directory):
    write_tarball(
        directory, "naharoo-ostrel-sdk-0.1.0.tgz", good_npm_members("@naharoo/ostrel-sdk")
    )
    write_tarball(
        directory,
        "naharoo-ostrel-testkit-0.1.0.tgz",
        good_npm_members("@naharoo/ostrel-testkit", dependencies={"@naharoo/ostrel-sdk": VERSION}),
    )


class NpmTest(unittest.TestCase):
    def setUp(self):
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.directory = Path(self._temporary.name)

    def check(self):
        return artefacts.check_npm(self.directory, VERSION, NPM_PACKAGES)

    def test_the_two_packages_as_they_must_be_have_no_problem(self):
        good_npm(self.directory)

        self.assertEqual(self.check(), [])

    def test_a_missing_tarball_is_reported_by_name(self):
        write_tarball(
            self.directory,
            "naharoo-ostrel-sdk-0.1.0.tgz",
            good_npm_members("@naharoo/ostrel-sdk"),
        )

        self.assertEqual(
            self.check(), ["npm: naharoo-ostrel-testkit-0.1.0.tgz is missing"]
        )

    def test_a_package_of_another_name_than_its_file_is_reported(self):
        good_npm(self.directory)
        write_tarball(
            self.directory,
            "naharoo-ostrel-sdk-0.1.0.tgz",
            good_npm_members("ostrel-sdk"),
        )

        self.assertEqual(
            self.check(),
            [
                "naharoo-ostrel-sdk-0.1.0.tgz: package.json says name ostrel-sdk, "
                "not @naharoo/ostrel-sdk"
            ],
        )

    def test_a_version_other_than_the_workspace_is_reported(self):
        good_npm(self.directory)
        write_tarball(
            self.directory,
            "naharoo-ostrel-sdk-0.1.0.tgz",
            good_npm_members("@naharoo/ostrel-sdk", "0.4.0"),
        )

        self.assertEqual(
            self.check(),
            ["naharoo-ostrel-sdk-0.1.0.tgz: package.json says version 0.4.0, not 0.1.0"],
        )

    def test_a_licence_a_scope_access_or_an_engine_that_is_wrong_names_each(self):
        good_npm(self.directory)
        write_tarball(
            self.directory,
            "naharoo-ostrel-sdk-0.1.0.tgz",
            good_npm_members(
                "@naharoo/ostrel-sdk",
                extra={
                    "license": "MIT",
                    "publishConfig": {},
                    "engines": {"node": ">=20"},
                },
            ),
        )

        self.assertEqual(
            self.check(),
            [
                "naharoo-ostrel-sdk-0.1.0.tgz: package.json says license MIT, not Apache-2.0",
                "naharoo-ostrel-sdk-0.1.0.tgz: package.json says engines.node >=20, not >=22",
                "naharoo-ostrel-sdk-0.1.0.tgz: package.json does not publish with access public",
            ],
        )

    def test_a_package_without_its_built_files_or_its_licence_names_each_missing_file(self):
        good_npm(self.directory)
        members = good_npm_members("@naharoo/ostrel-sdk")
        for name in ("dist/index.js", "dist/index.d.ts", "LICENSE", "README.md"):
            del members[name]
        write_tarball(self.directory, "naharoo-ostrel-sdk-0.1.0.tgz", members)

        self.assertEqual(
            self.check(),
            [
                "naharoo-ostrel-sdk-0.1.0.tgz: dist/index.js is not in the package",
                "naharoo-ostrel-sdk-0.1.0.tgz: dist/index.d.ts is not in the package",
                "naharoo-ostrel-sdk-0.1.0.tgz: LICENSE is not in the package",
                "naharoo-ostrel-sdk-0.1.0.tgz: README.md is not in the package",
            ],
        )

    def test_a_source_a_test_or_a_build_cache_in_the_package_is_reported(self):
        good_npm(self.directory)
        members = good_npm_members("@naharoo/ostrel-sdk")
        members.update(
            {
                "src/index.ts": b"",
                "dist/index.test.js": b"",
                "tsconfig.json": b"{}",
                "dist/tsconfig.tsbuildinfo": b"{}",
                "node_modules/x/index.js": b"",
            }
        )
        write_tarball(self.directory, "naharoo-ostrel-sdk-0.1.0.tgz", members)

        self.assertEqual(
            self.check(),
            [
                "naharoo-ostrel-sdk-0.1.0.tgz: dist/index.test.js must not be in the package",
                "naharoo-ostrel-sdk-0.1.0.tgz: dist/tsconfig.tsbuildinfo must not be in the package",
                "naharoo-ostrel-sdk-0.1.0.tgz: node_modules/x/index.js must not be in the package",
                "naharoo-ostrel-sdk-0.1.0.tgz: src/index.ts must not be in the package",
                "naharoo-ostrel-sdk-0.1.0.tgz: tsconfig.json must not be in the package",
            ],
        )

    def test_a_dependency_of_the_test_kit_on_the_sdk_that_is_not_the_exact_version_is_reported(self):
        good_npm(self.directory)
        write_tarball(
            self.directory,
            "naharoo-ostrel-testkit-0.1.0.tgz",
            good_npm_members("@naharoo/ostrel-testkit", dependencies={"@naharoo/ostrel-sdk": "*"}),
        )

        self.assertEqual(
            self.check(),
            [
                "naharoo-ostrel-testkit-0.1.0.tgz: depends on @naharoo/ostrel-sdk *, "
                "not exactly 0.1.0"
            ],
        )

    def test_a_dependency_that_only_a_workspace_resolves_is_reported(self):
        good_npm(self.directory)
        write_tarball(
            self.directory,
            "naharoo-ostrel-testkit-0.1.0.tgz",
            good_npm_members(
                "@naharoo/ostrel-testkit",
                dependencies={"@naharoo/ostrel-sdk": "workspace:*", "left-pad": "file:../x"},
            ),
        )

        self.assertEqual(
            self.check(),
            [
                "naharoo-ostrel-testkit-0.1.0.tgz: depends on @naharoo/ostrel-sdk workspace:*, "
                "not exactly 0.1.0",
                "naharoo-ostrel-testkit-0.1.0.tgz: dependency left-pad is a file: or workspace: reference",
            ],
        )


MAVEN_GROUP_PATH = "io/github/naharoo"
ARTIFACTS = ["ostrel-sdk", "ostrel-testkit"]


def pom(artifact, version=VERSION, omit=(), dependency=None, group="io.github.naharoo"):
    parts = {
        "name": f"<name>{group}:{artifact}</name>",
        "description": "<description>A library.</description>",
        "url": f"<url>{REPOSITORY}</url>",
        "licenses": (
            "<licenses><license><name>The Apache License, Version 2.0</name>"
            "<url>https://www.apache.org/licenses/LICENSE-2.0.txt</url></license></licenses>"
        ),
        "developers": (
            "<developers><developer><id>naharoo</id><name>naharoo</name>"
            "<url>https://github.com/naharoo</url></developer></developers>"
        ),
        "scm": (
            "<scm><connection>scm:git:git://github.com/naharoo/ostrel.git</connection>"
            "<developerConnection>scm:git:ssh://github.com:naharoo/ostrel.git</developerConnection>"
            f"<url>{REPOSITORY}</url></scm>"
        ),
    }
    body = "".join(value for key, value in parts.items() if key not in omit)
    dependencies = ""
    if dependency:
        dependencies = (
            "<dependencies><dependency><groupId>io.github.naharoo</groupId>"
            f"<artifactId>{dependency[0]}</artifactId><version>{dependency[1]}</version>"
            "<scope>compile</scope></dependency></dependencies>"
        )
    return (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<project xmlns="http://maven.apache.org/POM/4.0.0">'
        f"<modelVersion>4.0.0</modelVersion><groupId>{group}</groupId>"
        f"<artifactId>{artifact}</artifactId><version>{version}</version>"
        f"{body}{dependencies}</project>"
    ).encode()


def zip_bytes(members):
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w") as archive:
        for name, content in members.items():
            archive.writestr(name, content)
    return buffer.getvalue()


def write_maven_artifact(root, artifact, version=VERSION, **options):
    directory = Path(root) / MAVEN_GROUP_PATH / artifact / version
    directory.mkdir(parents=True, exist_ok=True)
    files = {
        f"{artifact}-{version}.jar": zip_bytes(
            {
                "META-INF/MANIFEST.MF": f"Implementation-Version: {version}\n".encode(),
                "META-INF/LICENSE": b"Apache License\n",
                "io/github/naharoo/ostrel/Thing.class": b"\xca\xfe\xba\xbe",
            }
        ),
        f"{artifact}-{version}-sources.jar": zip_bytes(
            {"io/github/naharoo/ostrel/Thing.java": b"class Thing {}"}
        ),
        f"{artifact}-{version}-javadoc.jar": zip_bytes({"index.html": b"<html/>"}),
        f"{artifact}-{version}.pom": pom(artifact, version, **options.pop("pom", {})),
    }
    files.update(options.pop("extra", {}))
    for name, content in files.items():
        if content is None:
            continue
        (directory / name).write_bytes(content)
        (directory / f"{name}.asc").write_bytes(
            b"-----BEGIN PGP SIGNATURE-----\n\nAAAA\n-----END PGP SIGNATURE-----\n"
        )
        (directory / f"{name}.md5").write_text(hashlib.md5(content).hexdigest())
        (directory / f"{name}.sha1").write_text(hashlib.sha1(content).hexdigest())
        (directory / f"{name}.sha256").write_text(hashlib.sha256(content).hexdigest())
        (directory / f"{name}.sha512").write_text(hashlib.sha512(content).hexdigest())
    return directory


def good_maven(root):
    write_maven_artifact(root, "ostrel-sdk")
    write_maven_artifact(root, "ostrel-testkit", pom={"dependency": ("ostrel-sdk", VERSION)})


class MavenTest(unittest.TestCase):
    def setUp(self):
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.root = Path(self._temporary.name)

    def check(self):
        return artefacts.check_maven(self.root, VERSION, "io.github.naharoo", ARTIFACTS)

    def test_the_two_artefacts_as_they_must_be_have_no_problem(self):
        good_maven(self.root)

        self.assertEqual(self.check(), [])

    def test_an_artefact_that_was_not_staged_is_reported(self):
        write_maven_artifact(self.root, "ostrel-sdk")

        self.assertEqual(
            self.check(),
            ["maven: io/github/naharoo/ostrel-testkit/0.1.0 is not in the repository"],
        )

    def test_an_artefact_of_another_group_is_reported_as_missing_and_as_unlisted(self):
        write_maven_artifact(self.root, "ostrel-sdk")
        write_maven_artifact(self.root, "ostrel-testkit", pom={"dependency": ("ostrel-sdk", VERSION)})
        other = self.root / "io" / "ostrel" / "ostrel-sdk" / VERSION
        other.mkdir(parents=True)
        (other / "ostrel-sdk-0.1.0.pom").write_text("<project/>")

        self.assertEqual(
            self.check(),
            ["maven: io/ostrel/ostrel-sdk/0.1.0 is not a group, artefact and version to publish"],
        )

    def test_a_missing_sources_or_javadoc_jar_is_reported(self):
        good_maven(self.root)
        directory = self.root / MAVEN_GROUP_PATH / "ostrel-sdk" / VERSION
        for suffix in ("-sources.jar", "-javadoc.jar"):
            for extension in ("", ".asc", ".md5", ".sha1", ".sha256", ".sha512"):
                (directory / f"ostrel-sdk-0.1.0{suffix}{extension}").unlink()

        self.assertEqual(
            self.check(),
            [
                "ostrel-sdk-0.1.0: ostrel-sdk-0.1.0-sources.jar is missing",
                "ostrel-sdk-0.1.0: ostrel-sdk-0.1.0-javadoc.jar is missing",
            ],
        )

    def test_a_file_without_its_signature_or_its_mandatory_checksums_is_reported(self):
        good_maven(self.root)
        directory = self.root / MAVEN_GROUP_PATH / "ostrel-sdk" / VERSION
        (directory / "ostrel-sdk-0.1.0.jar.asc").unlink()
        (directory / "ostrel-sdk-0.1.0.pom.md5").unlink()
        (directory / "ostrel-sdk-0.1.0.pom.sha1").unlink()

        self.assertEqual(
            self.check(),
            [
                "ostrel-sdk-0.1.0: ostrel-sdk-0.1.0.jar.asc is missing",
                "ostrel-sdk-0.1.0: ostrel-sdk-0.1.0.pom.md5 is missing",
                "ostrel-sdk-0.1.0: ostrel-sdk-0.1.0.pom.sha1 is missing",
            ],
        )

    def test_a_checksum_that_is_not_the_digest_of_its_file_is_reported(self):
        good_maven(self.root)
        directory = self.root / MAVEN_GROUP_PATH / "ostrel-sdk" / VERSION
        (directory / "ostrel-sdk-0.1.0.jar.sha1").write_text("0" * 40)

        self.assertEqual(
            self.check(),
            ["ostrel-sdk-0.1.0: ostrel-sdk-0.1.0.jar.sha1 is not the sha1 of the file"],
        )

    def test_a_signature_that_is_not_an_armoured_pgp_signature_is_reported(self):
        good_maven(self.root)
        directory = self.root / MAVEN_GROUP_PATH / "ostrel-sdk" / VERSION
        (directory / "ostrel-sdk-0.1.0.pom.asc").write_text("not a signature")

        self.assertEqual(
            self.check(),
            ["ostrel-sdk-0.1.0: ostrel-sdk-0.1.0.pom.asc is not an armoured PGP signature"],
        )

    def test_a_pom_without_the_metadata_central_requires_names_each_gap(self):
        write_maven_artifact(self.root, "ostrel-sdk")
        write_maven_artifact(
            self.root,
            "ostrel-testkit",
            pom={
                "omit": ("description", "url", "licenses", "developers", "scm"),
                "dependency": ("ostrel-sdk", VERSION),
            },
        )

        self.assertEqual(
            self.check(),
            [
                "ostrel-testkit-0.1.0: pom has no description",
                "ostrel-testkit-0.1.0: pom has no url",
                "ostrel-testkit-0.1.0: pom declares no license",
                "ostrel-testkit-0.1.0: pom declares no developer",
                "ostrel-testkit-0.1.0: pom has no scm connection, developerConnection and url",
            ],
        )

    def test_a_pom_of_another_version_than_its_directory_is_reported(self):
        write_maven_artifact(self.root, "ostrel-sdk")
        write_maven_artifact(self.root, "ostrel-testkit", pom={"dependency": ("ostrel-sdk", VERSION)})
        directory = self.root / MAVEN_GROUP_PATH / "ostrel-sdk" / VERSION
        content = pom("ostrel-sdk", "0.9.0")
        (directory / "ostrel-sdk-0.1.0.pom").write_bytes(content)
        for algorithm in ("md5", "sha1", "sha256", "sha512"):
            (directory / f"ostrel-sdk-0.1.0.pom.{algorithm}").write_text(
                hashlib.new(algorithm, content).hexdigest()
            )

        self.assertEqual(
            self.check(),
            ["ostrel-sdk-0.1.0: pom says version 0.9.0, not 0.1.0"],
        )

    def test_the_test_kit_that_depends_on_another_version_of_the_sdk_is_reported(self):
        write_maven_artifact(self.root, "ostrel-sdk")
        write_maven_artifact(self.root, "ostrel-testkit", pom={"dependency": ("ostrel-sdk", "0.0.1")})

        self.assertEqual(
            self.check(),
            [
                "ostrel-testkit-0.1.0: pom depends on io.github.naharoo:ostrel-sdk 0.0.1, "
                "not 0.1.0"
            ],
        )

    def test_a_jar_without_the_licence_or_the_version_in_its_manifest_is_reported(self):
        jar = zip_bytes({"META-INF/MANIFEST.MF": b"Manifest-Version: 1.0\n", "A.class": b""})
        write_maven_artifact(self.root, "ostrel-sdk", extra={"ostrel-sdk-0.1.0.jar": jar})
        write_maven_artifact(self.root, "ostrel-testkit", pom={"dependency": ("ostrel-sdk", VERSION)})

        self.assertEqual(
            self.check(),
            [
                "ostrel-sdk-0.1.0: ostrel-sdk-0.1.0.jar has no META-INF/LICENSE",
                "ostrel-sdk-0.1.0: ostrel-sdk-0.1.0.jar manifest has no Implementation-Version 0.1.0",
            ],
        )

    def test_a_sources_jar_without_sources_and_a_javadoc_jar_without_a_page_are_reported(self):
        write_maven_artifact(
            self.root,
            "ostrel-sdk",
            extra={
                "ostrel-sdk-0.1.0-sources.jar": zip_bytes({"META-INF/MANIFEST.MF": b""}),
                "ostrel-sdk-0.1.0-javadoc.jar": zip_bytes({"META-INF/MANIFEST.MF": b""}),
            },
        )
        write_maven_artifact(self.root, "ostrel-testkit", pom={"dependency": ("ostrel-sdk", VERSION)})

        self.assertEqual(
            self.check(),
            [
                "ostrel-sdk-0.1.0: ostrel-sdk-0.1.0-sources.jar holds no .java file",
                "ostrel-sdk-0.1.0: ostrel-sdk-0.1.0-javadoc.jar holds no index.html",
            ],
        )


def wheel_metadata(name="ostrel", version=VERSION, omit=(), requires_python=">=3.11"):
    lines = {
        "Metadata-Version": "2.4",
        "Name": name,
        "Version": version,
        "License-Expression": "Apache-2.0",
        "License-File": "LICENSE",
        "Requires-Python": requires_python,
        "Project-URL": f"Source, {REPOSITORY}",
    }
    text = "".join(f"{key}: {value}\n" for key, value in lines.items() if key not in omit)
    text += "Provides-Extra: testkit\nRequires-Dist: testcontainers>=4.9; extra == 'testkit'\n"
    return text.encode()


def write_wheel(directory, version=VERSION, files=None, metadata=None):
    path = Path(directory) / f"ostrel-{version}-py3-none-any.whl"
    members = {
        "ostrel/__init__.py": b"",
        "ostrel/py.typed": b"",
        "ostrel/testkit/__init__.py": b"",
        f"ostrel-{version}.dist-info/METADATA": metadata if metadata is not None else wheel_metadata(version=version),
        f"ostrel-{version}.dist-info/WHEEL": b"Wheel-Version: 1.0\n",
        f"ostrel-{version}.dist-info/RECORD": b"",
        f"ostrel-{version}.dist-info/licenses/LICENSE": b"Apache License\n",
    }
    members.update(files or {})
    with zipfile.ZipFile(path, "w") as archive:
        for name, content in members.items():
            if content is not None:
                archive.writestr(name, content)
    return path


def write_sdist(directory, version=VERSION, files=None):
    path = Path(directory) / f"ostrel-{version}.tar.gz"
    root = f"ostrel-{version}"
    members = {
        "PKG-INFO": wheel_metadata(version=version),
        "pyproject.toml": b"[project]\n",
        "README.md": b"# ostrel\n",
        "LICENSE": b"Apache License\n",
        "src/ostrel/__init__.py": b"",
        "src/ostrel/py.typed": b"",
    }
    members.update(files or {})
    with tarfile.open(path, "w:gz") as archive:
        for name, content in members.items():
            if content is not None:
                add_tar_member(archive, f"{root}/{name}", content)
    return path


class PythonTest(unittest.TestCase):
    def setUp(self):
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.directory = Path(self._temporary.name)

    def check(self):
        return artefacts.check_python(self.directory, VERSION, "ostrel")

    def good(self):
        write_wheel(self.directory)
        write_sdist(self.directory)

    def test_the_wheel_and_the_sdist_as_they_must_be_have_no_problem(self):
        self.good()

        self.assertEqual(self.check(), [])

    def test_a_missing_wheel_or_sdist_is_reported_by_name(self):
        self.assertEqual(
            self.check(),
            [
                "python: ostrel-0.1.0-py3-none-any.whl is missing",
                "python: ostrel-0.1.0.tar.gz is missing",
            ],
        )

    def test_a_wheel_whose_metadata_says_another_name_version_or_floor_names_each(self):
        write_sdist(self.directory)
        write_wheel(
            self.directory,
            metadata=wheel_metadata(name="other", version="0.2.0", requires_python=">=3.10"),
        )

        self.assertEqual(
            self.check(),
            [
                "ostrel-0.1.0-py3-none-any.whl: METADATA says Name other, not ostrel",
                "ostrel-0.1.0-py3-none-any.whl: METADATA says Version 0.2.0, not 0.1.0",
                "ostrel-0.1.0-py3-none-any.whl: METADATA says Requires-Python >=3.10, not >=3.11",
            ],
        )

    def test_a_wheel_without_a_licence_expression_is_reported(self):
        write_sdist(self.directory)
        write_wheel(self.directory, metadata=wheel_metadata(omit=("License-Expression",)))

        self.assertEqual(
            self.check(),
            ["ostrel-0.1.0-py3-none-any.whl: METADATA says License-Expression None, not Apache-2.0"],
        )

    def test_a_wheel_without_the_test_kit_extra_is_reported(self):
        write_sdist(self.directory)
        metadata = wheel_metadata().replace(b"Provides-Extra: testkit\n", b"")
        write_wheel(self.directory, metadata=metadata)

        self.assertEqual(
            self.check(),
            ["ostrel-0.1.0-py3-none-any.whl: METADATA does not provide the extra testkit"],
        )

    def test_a_wheel_without_its_files_names_each_missing_file(self):
        write_sdist(self.directory)
        write_wheel(
            self.directory,
            files={
                "ostrel/__init__.py": None,
                "ostrel/py.typed": None,
                "ostrel-0.1.0.dist-info/licenses/LICENSE": None,
            },
        )

        self.assertEqual(
            self.check(),
            [
                "ostrel-0.1.0-py3-none-any.whl: ostrel/__init__.py is not in the package",
                "ostrel-0.1.0-py3-none-any.whl: ostrel/py.typed is not in the package",
                "ostrel-0.1.0-py3-none-any.whl: ostrel-0.1.0.dist-info/licenses/LICENSE is not in the package",
            ],
        )

    def test_a_test_a_script_or_a_cache_in_either_distribution_is_reported(self):
        write_wheel(self.directory, files={"tests/test_identity.py": b"", "ostrel/__pycache__/x.pyc": b""})
        write_sdist(self.directory, files={".venv/bin/python": b"", "coverage.xml": b"", ".mypy_cache/x": b""})

        self.assertEqual(
            self.check(),
            [
                "ostrel-0.1.0-py3-none-any.whl: ostrel/__pycache__/x.pyc must not be in the package",
                "ostrel-0.1.0-py3-none-any.whl: tests/test_identity.py must not be in the package",
                "ostrel-0.1.0.tar.gz: .mypy_cache/x must not be in the package",
                "ostrel-0.1.0.tar.gz: .venv/bin/python must not be in the package",
                "ostrel-0.1.0.tar.gz: coverage.xml must not be in the package",
            ],
        )

    def test_an_sdist_without_its_licence_its_sources_or_its_readme_names_each_gap(self):
        write_wheel(self.directory)
        write_sdist(self.directory, files={"LICENSE": None, "README.md": None, "src/ostrel/__init__.py": None})

        self.assertEqual(
            self.check(),
            [
                "ostrel-0.1.0.tar.gz: LICENSE is not in the package",
                "ostrel-0.1.0.tar.gz: README.md is not in the package",
                "ostrel-0.1.0.tar.gz: src/ostrel/__init__.py is not in the package",
            ],
        )


REVISION = "0123456789abcdef0123456789abcdef01234567"


def blob(digests, content):
    digest = hashlib.sha256(content).hexdigest()
    digests[f"blobs/sha256/{digest}"] = content
    return digest


def image_config(architecture, version=VERSION, revision=REVISION, user="65532:65532", labels=None):
    labels = {
        "org.opencontainers.image.version": version,
        "org.opencontainers.image.revision": revision,
        "org.opencontainers.image.licenses": "Apache-2.0",
        "org.opencontainers.image.source": REPOSITORY,
    } if labels is None else labels
    return json.dumps(
        {
            "architecture": architecture,
            "os": "linux",
            "config": {
                "User": user,
                "Entrypoint": ["/usr/local/bin/ostrel"],
                "Cmd": ["serve"],
                "Labels": labels,
            },
        }
    ).encode()


def write_image(directory, platforms=("amd64", "arm64"), configs=None, extra_manifests=()):
    members = {"oci-layout": b'{"imageLayoutVersion":"1.0.0"}'}
    manifests = []
    for architecture in platforms:
        config = (configs or {}).get(architecture, image_config(architecture))
        config_digest = blob(members, config)
        manifest = json.dumps({"config": {"digest": f"sha256:{config_digest}"}}).encode()
        manifests.append(
            {
                "digest": f"sha256:{blob(members, manifest)}",
                "platform": {"os": "linux", "architecture": architecture},
            }
        )
    manifests += list(extra_manifests)
    index = json.dumps({"manifests": manifests}).encode()
    members["index.json"] = json.dumps(
        {"manifests": [{"digest": f"sha256:{blob(members, index)}"}]}
    ).encode()
    path = Path(directory) / f"ostrel-{VERSION}.oci.tar"
    with tarfile.open(path, "w") as archive:
        for name, content in members.items():
            add_tar_member(archive, name, content)
    return path


class ImageTest(unittest.TestCase):
    def setUp(self):
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.directory = Path(self._temporary.name)

    def check(self):
        return artefacts.check_image(self.directory, VERSION, REVISION)

    def test_an_image_for_both_architectures_as_it_must_be_has_no_problem(self):
        write_image(self.directory)

        self.assertEqual(self.check(), [])

    def test_a_missing_archive_is_reported(self):
        self.assertEqual(self.check(), ["image: ostrel-0.1.0.oci.tar is missing"])

    def test_an_image_that_lacks_an_architecture_is_reported(self):
        write_image(self.directory, platforms=("amd64",))

        self.assertEqual(
            self.check(),
            ["ostrel-0.1.0.oci.tar: holds the platforms linux/amd64, not linux/amd64 and linux/arm64"],
        )

    def test_an_attestation_manifest_is_not_a_platform(self):
        attestation = {"digest": "sha256:" + "0" * 64, "platform": {"os": "unknown", "architecture": "unknown"}}
        write_image(self.directory, extra_manifests=[attestation])

        self.assertEqual(self.check(), [])

    def test_a_label_that_is_not_what_the_release_says_names_each_architecture(self):
        write_image(
            self.directory,
            configs={"arm64": image_config("arm64", version="0.9.0", revision="f" * 40)},
        )

        self.assertEqual(
            self.check(),
            [
                "ostrel-0.1.0.oci.tar: linux/arm64 label org.opencontainers.image.version says 0.9.0, not 0.1.0",
                f"ostrel-0.1.0.oci.tar: linux/arm64 label org.opencontainers.image.revision says {'f' * 40}, not {REVISION}",
            ],
        )

    def test_an_image_that_runs_as_root_is_reported(self):
        write_image(self.directory, configs={"amd64": image_config("amd64", user="")})

        self.assertEqual(
            self.check(),
            ["ostrel-0.1.0.oci.tar: linux/amd64 runs as user , not 65532:65532"],
        )

    def test_an_image_without_a_licence_or_a_source_label_is_reported(self):
        labels = {
            "org.opencontainers.image.version": VERSION,
            "org.opencontainers.image.revision": REVISION,
        }
        write_image(self.directory, configs={"amd64": image_config("amd64", labels=labels)})

        self.assertEqual(
            self.check(),
            [
                "ostrel-0.1.0.oci.tar: linux/amd64 label org.opencontainers.image.licenses says None, not Apache-2.0",
                f"ostrel-0.1.0.oci.tar: linux/amd64 label org.opencontainers.image.source says None, not {REPOSITORY}",
            ],
        )


class TheVersionOfThePackagesTest(unittest.TestCase):
    def test_a_version_that_is_not_semver_is_refused(self):
        self.assertEqual(
            artefacts.check_version("1.0"), ["version: 1.0 is not a semantic version"]
        )

    def test_a_release_and_a_pre_release_version_are_accepted(self):
        self.assertEqual(artefacts.check_version("0.1.0"), [])
        self.assertEqual(artefacts.check_version("1.2.3-rc.1"), [])


class TheCommandLineTest(unittest.TestCase):
    def setUp(self):
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.directory = Path(self._temporary.name)

    def test_it_exits_zero_and_says_what_it_checked_when_there_is_no_problem(self):
        good_crates(self.directory)
        output = io.StringIO()

        status = artefacts.main(
            ["crates", str(self.directory), "--version", VERSION, "--names", ",".join(CRATES)],
            output,
        )

        self.assertEqual(status, 0)
        self.assertEqual(
            output.getvalue(),
            "artefacts: crates in " + str(self.directory) + " are right (3 files)\n",
        )

    def test_it_exits_one_and_prints_every_problem_when_there_is_one(self):
        output = io.StringIO()

        status = artefacts.main(
            ["crates", str(self.directory), "--version", VERSION, "--names", ",".join(CRATES)],
            output,
        )

        self.assertEqual(status, 1)
        self.assertEqual(
            output.getvalue(),
            "crates: ostrel-gateway-proto-0.1.0.crate is missing\n"
            "crates: ostrel-sdk-0.1.0.crate is missing\n"
            "crates: ostrel-codegen-0.1.0.crate is missing\n",
        )


if __name__ == "__main__":
    unittest.main()
