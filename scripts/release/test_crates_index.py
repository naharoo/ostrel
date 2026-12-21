"""Tests of the read-back of crates_index.py over crafted Cargo.lock files: the lock a consumer would hold if each
rule were broken, without a cargo run, so that each rule is shown to fail on its own.
Run: python3 -I -m unittest discover -s scripts/release -p 'test_*.py'
"""

import hashlib
import io
import tarfile
import tempfile
import unittest
from pathlib import Path

import crates_index

SOURCE = "sparse+https://ostrel-local.invalid/"
CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
NAMES = {"ostrel-gateway-proto", "ostrel-sdk", "ostrel-codegen"}
CHECKSUMS = {name: f"{index:x}" * 64 for index, name in enumerate(sorted(NAMES), start=1)}


def package(name, source=None, version="0.1.0", checksum=None):
    lines = ["[[package]]", f'name = "{name}"', f'version = "{version}"']
    if source is not None:
        lines.append(f'source = "{source}"')
    if checksum is not None:
        lines.append(f'checksum = "{checksum}"')
    return "\n".join(lines)


def lock_of(*packages):
    return "version = 4\n\n" + "\n\n".join(packages) + "\n"


def read_back(text, source=SOURCE, names=NAMES, checksums=CHECKSUMS):
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "Cargo.lock"
        path.write_text(text)
        return crates_index.check_lock(path, source, names, checksums)


def resolved(**overrides):
    """The lock of a consumer whose three crates come from the local index, with `overrides` replacing a name's
    package block."""
    blocks = {
        "consumer": package("consumer", version="0.0.0"),
        "ostrel-gateway-proto": package("ostrel-gateway-proto", SOURCE, checksum=CHECKSUMS["ostrel-gateway-proto"]),
        "ostrel-sdk": package("ostrel-sdk", SOURCE, checksum=CHECKSUMS["ostrel-sdk"]),
        "ostrel-codegen": package("ostrel-codegen", SOURCE, checksum=CHECKSUMS["ostrel-codegen"]),
        "serde": package("serde", CRATES_IO, "1.0.0"),
    }
    blocks.update(overrides)
    return lock_of(*[block for block in blocks.values() if block is not None])


class CheckLockTest(unittest.TestCase):
    def test_a_lock_that_resolves_the_three_from_the_index_has_no_problem(self):
        self.assertEqual(read_back(resolved()), [])

    def test_a_named_crate_from_crates_io_is_refused(self):
        problems = read_back(resolved(**{"ostrel-sdk": package("ostrel-sdk", CRATES_IO)}))
        self.assertEqual(
            problems,
            [f"ostrel-sdk@=0.1.0: resolved from {CRATES_IO}, not from the local index"],
        )

    def test_a_named_crate_from_a_path_is_refused(self):
        problems = read_back(resolved(**{"ostrel-sdk": package("ostrel-sdk")}))
        self.assertEqual(problems, ["ostrel-sdk@=0.1.0: resolved from a path, not from the local index"])

    def test_a_named_crate_from_a_git_source_is_refused(self):
        git = "git+https://example.invalid/ostrel#abc"
        problems = read_back(resolved(**{"ostrel-codegen": package("ostrel-codegen", git)}))
        self.assertEqual(problems, [f"ostrel-codegen@=0.1.0: resolved from {git}, not from the local index"])

    def test_another_crate_from_the_local_index_is_refused(self):
        problems = read_back(resolved(serde=package("serde", SOURCE, "1.0.0")))
        self.assertEqual(
            problems,
            [
                "serde: resolved from the local index, which holds only "
                "ostrel-codegen, ostrel-gateway-proto, ostrel-sdk"
            ],
        )

    def test_a_third_party_crate_from_a_path_is_refused(self):
        problems = read_back(resolved(serde=package("serde", None, "1.0.0")))
        self.assertEqual(problems, ["serde: resolved from a path"])

    def test_a_named_crate_whose_checksum_is_another_crate_is_refused(self):
        other = "f" * 64
        problems = read_back(resolved(**{"ostrel-sdk": package("ostrel-sdk", SOURCE, checksum=other)}))
        self.assertEqual(
            problems,
            [f"ostrel-sdk@=0.1.0: the lock records checksum {other}, the installed crate is {CHECKSUMS['ostrel-sdk']}"],
        )

    def test_a_named_crate_without_a_checksum_is_refused(self):
        problems = read_back(resolved(**{"ostrel-codegen": package("ostrel-codegen", SOURCE)}))
        self.assertEqual(
            problems,
            [f"ostrel-codegen@=0.1.0: the lock records no checksum, the installed crate is {CHECKSUMS['ostrel-codegen']}"],
        )

    def test_a_checksum_is_compared_for_each_name_alone(self):
        wrong = "f" * 64
        problems = read_back(
            resolved(
                **{
                    "ostrel-sdk": package("ostrel-sdk", SOURCE, checksum=wrong),
                    "ostrel-gateway-proto": package("ostrel-gateway-proto", SOURCE, checksum=wrong),
                }
            )
        )
        self.assertEqual(len(problems), 2)

    def test_the_checksums_of_the_installed_crates_are_the_digests_of_their_files(self):
        with tempfile.TemporaryDirectory() as directory:
            for name in NAMES:
                (Path(directory) / f"{name}-0.1.0.crate").write_bytes(name.encode())
            digests = crates_index.crate_checksums(Path(directory), "0.1.0", sorted(NAMES))
        self.assertEqual(
            digests,
            {name: hashlib.sha256(name.encode()).hexdigest() for name in NAMES},
        )

    def test_a_named_crate_missing_from_the_lock_is_refused(self):
        problems = read_back(resolved(**{"ostrel-codegen": None}))
        self.assertEqual(problems, ["ostrel-codegen: not in the resolution"])

    def test_every_missing_name_is_reported_in_order(self):
        problems = read_back(resolved(**{"ostrel-codegen": None, "ostrel-sdk": None}))
        self.assertEqual(
            problems,
            ["ostrel-codegen: not in the resolution", "ostrel-sdk: not in the resolution"],
        )


def crate_file(directory, name, version, manifest, folder=None):
    """A `.crate` of `directory` whose Cargo.toml is `manifest`, in the folder `folder` (default <name>-<version>)."""
    data = manifest.encode()
    with tarfile.open(Path(directory) / f"{name}-{version}.crate", "w:gz") as archive:
        member = tarfile.TarInfo(f"{folder or f'{name}-{version}'}/Cargo.toml")
        member.size = len(data)
        archive.addfile(member, io.BytesIO(data))


def manifest_of(name, version="0.1.0", tail=""):
    return f'[package]\nname = "{name}"\nversion = "{version}"\n{tail}'


class ConsumerDependenciesTest(unittest.TestCase):
    def dependencies(self, **tails):
        with tempfile.TemporaryDirectory() as directory:
            for name, tail in tails.items():
                crate_file(directory, name, "0.1.0", manifest_of(name, tail=tail))
            return crates_index.consumer_dependencies(Path(directory), "0.1.0", list(tails))

    def test_a_crate_without_features_is_pinned_from_the_local_registry(self):
        self.assertEqual(
            self.dependencies(**{"ostrel-sdk": ""}),
            ['ostrel-sdk = { version = "=0.1.0", registry = "ostrel-local", features = [] }'],
        )

    def test_every_feature_but_default_is_on(self):
        lines = self.dependencies(
            **{"ostrel-sdk": '[features]\ndefault = ["a"]\na = []\nz-last = ["a"]\ntest-hooks = []\n'}
        )
        self.assertEqual(
            lines,
            ['ostrel-sdk = { version = "=0.1.0", registry = "ostrel-local", features = ["a", "test-hooks", "z-last"] }'],
        )

    def test_an_optional_dependency_behind_a_dep_feature_is_that_feature_alone(self):
        lines = self.dependencies(
            **{
                "ostrel-codegen": '[features]\nprost-build = ["dep:prost-build"]\n'
                '[dependencies]\nprost-build = { version = "1", optional = true }\n'
            }
        )
        self.assertEqual(
            lines,
            ['ostrel-codegen = { version = "=0.1.0", registry = "ostrel-local", features = ["prost-build"] }'],
        )

    def test_an_optional_dependency_no_feature_names_is_an_implicit_feature(self):
        lines = self.dependencies(
            **{"ostrel-codegen": '[dependencies]\nfast = { version = "1", optional = true }\n'}
        )
        self.assertEqual(
            lines,
            ['ostrel-codegen = { version = "=0.1.0", registry = "ostrel-local", features = ["fast"] }'],
        )

    def test_an_optional_dependency_of_a_target_is_an_implicit_feature(self):
        lines = self.dependencies(
            **{
                "ostrel-codegen": "[target.'cfg(unix)'.dependencies]\n"
                'fast = { version = "1", optional = true }\n'
            }
        )
        self.assertEqual(
            lines,
            ['ostrel-codegen = { version = "=0.1.0", registry = "ostrel-local", features = ["fast"] }'],
        )

    def test_a_crate_that_cannot_be_read_stops_with_its_pin(self):
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaises(SystemExit) as stopped:
                crates_index.consumer_dependencies(Path(directory), "0.1.0", ["ostrel-sdk"])
        self.assertRegex(
            stopped.exception.code,
            r"^install-crates: ostrel-sdk@=0\.1\.0: ostrel-sdk-0\.1\.0\.crate cannot be read as a crate \(",
        )

HOME_SRC = "/work-home/registry/src"


def metadata_of(**manifests):
    """`cargo metadata` of a consumer: the manifest path of each package, by name."""
    return {
        "packages": [
            {"name": name, "version": "0.1.0", "manifest_path": path} for name, path in manifests.items()
        ]
    }


def sources_of(**manifests):
    return crates_index.check_sources(metadata_of(**manifests), NAMES, HOME_SRC)


def compiled_from_the_index():
    return {name: f"{HOME_SRC}/ostrel-local-0123/{name}-0.1.0/Cargo.toml" for name in NAMES}


class CheckSourcesTest(unittest.TestCase):
    def test_crates_compiled_from_the_source_directory_of_the_cargo_home_have_no_problem(self):
        self.assertEqual(sources_of(**compiled_from_the_index()), [])

    def test_a_crate_compiled_from_another_directory_is_refused(self):
        manifests = compiled_from_the_index() | {"ostrel-sdk": "/elsewhere/decoy/Cargo.toml"}
        self.assertEqual(
            sources_of(**manifests),
            [f"ostrel-sdk@=0.1.0: compiled from /elsewhere/decoy, not from the local index under {HOME_SRC}"],
        )

    def test_a_directory_that_only_starts_like_the_source_directory_is_refused(self):
        manifests = compiled_from_the_index() | {"ostrel-sdk": f"{HOME_SRC}-decoy/ostrel-sdk-0.1.0/Cargo.toml"}
        self.assertEqual(len(sources_of(**manifests)), 1)

    def test_a_named_crate_that_was_not_compiled_is_refused(self):
        manifests = compiled_from_the_index()
        del manifests["ostrel-codegen"]
        self.assertEqual(sources_of(**manifests), ["ostrel-codegen: not in the metadata"])


if __name__ == "__main__":
    unittest.main()
