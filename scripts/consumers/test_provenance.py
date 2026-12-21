"""Tests of the provenance rule: what a consumer's resolution and its stubs must show before its call counts."""

import tempfile
import unittest
from pathlib import Path

import provenance

NAMES = {"ostrel-sdk", "ostrel-codegen", "ostrel-gateway-proto"}
MARKER = provenance.STUB_MARKER


class ManifestTest(unittest.TestCase):
    def problems(self, manifest):
        return provenance.check_manifest(manifest, NAMES)

    def test_a_consumer_that_names_the_crates_from_a_registry_has_nothing_to_say(self):
        manifest = {
            "dependencies": {"ostrel-sdk": {"version": "=0.1.0", "registry": "ostrel-local"}, "prost": "0.14"},
            "build-dependencies": {"ostrel-codegen": {"version": "=0.1.0", "registry": "ostrel-local"}},
            "workspace": {},
        }
        self.assertEqual(self.problems(manifest), [])

    def test_a_path_dependency_on_an_ostrel_crate_is_named(self):
        manifest = {"dependencies": {"ostrel-sdk": {"path": "../crates/ostrel-sdk"}}}
        self.assertEqual(
            self.problems(manifest),
            ["ostrel-sdk: the manifest takes it from a path (../crates/ostrel-sdk), not from the release"],
        )

    def test_a_git_dependency_in_a_build_dependency_table_is_named(self):
        manifest = {"build-dependencies": {"ostrel-codegen": {"git": "https://example.invalid/x"}}}
        self.assertEqual(
            self.problems(manifest),
            ["ostrel-codegen: the manifest takes it from a git repository, not from the release"],
        )

    def test_a_workspace_dependency_in_a_target_table_is_named(self):
        manifest = {"target": {"cfg(unix)": {"dependencies": {"ostrel-gateway-proto": {"workspace": True}}}}}
        self.assertEqual(
            self.problems(manifest),
            ["ostrel-gateway-proto: the manifest takes it from a workspace, not from the release"],
        )

    def test_a_renamed_dependency_is_read_by_the_package_it_names(self):
        manifest = {"dependencies": {"sdk": {"package": "ostrel-sdk", "path": "x"}}}
        self.assertEqual(len(self.problems(manifest)), 1)

    def test_a_patch_or_replace_section_is_named(self):
        self.assertEqual(
            self.problems({"patch": {"crates-io": {}}, "replace": {"x": {}}}),
            ["the manifest has a [patch] section", "the manifest has a [replace] section"],
        )

    def test_a_workspace_with_members_is_named(self):
        self.assertEqual(
            self.problems({"workspace": {"members": ["../crates/ostrel-sdk"]}}),
            ["the manifest is a workspace of members: ../crates/ostrel-sdk"],
        )


class SourceTreeTest(unittest.TestCase):
    def test_a_source_tree_without_a_generated_stub_has_nothing_to_say(self):
        with tempfile.TemporaryDirectory() as root:
            (Path(root) / "src").mkdir()
            (Path(root) / "src" / "main.rs").write_text("fn main() {}\n")
            self.assertEqual(provenance.check_source_tree(Path(root)), [])

    def test_a_stub_copied_into_the_tree_is_named_with_the_file(self):
        with tempfile.TemporaryDirectory() as root:
            (Path(root) / "src").mkdir()
            (Path(root) / "src" / "stub.rs").write_text(f"{MARKER} `acme.billing.v1`. Do not edit.\n")
            self.assertEqual(
                provenance.check_source_tree(Path(root)),
                ["src/stub.rs: a generated stub lies in the consumer's own tree, so it was not written by the "
                 "installed codegen at build time"],
            )

    def test_what_the_build_wrote_under_target_is_not_the_trees(self):
        with tempfile.TemporaryDirectory() as root:
            (Path(root) / "target" / "out").mkdir(parents=True)
            (Path(root) / "target" / "out" / "words.rs").write_text(f"{MARKER} `x`.\n")
            self.assertEqual(provenance.check_source_tree(Path(root)), [])


class BuiltStubTest(unittest.TestCase):
    def write(self, root, text):
        (Path(root) / "consumer.words.v1.rs").write_text(text)

    def test_a_stub_the_build_wrote_for_the_released_runtime_has_nothing_to_say(self):
        with tempfile.TemporaryDirectory() as root:
            self.write(root, f'{MARKER} `consumer.words.v1`. Do not edit.\npub const REQUIRED_RUNTIME: &str = "^0.1.0";\n')
            self.assertEqual(provenance.check_built_stub(Path(root), "consumer.words.v1", "0.1.0"), [])

    def test_no_stub_in_the_build_output_is_named(self):
        with tempfile.TemporaryDirectory() as root:
            self.assertEqual(
                provenance.check_built_stub(Path(root), "consumer.words.v1", "0.1.0"),
                [f"consumer.words.v1.rs: the build wrote no stub for consumer.words.v1 into {root}"],
            )

    def test_a_stub_written_for_another_runtime_is_named(self):
        with tempfile.TemporaryDirectory() as root:
            self.write(root, f'{MARKER} `consumer.words.v1`. Do not edit.\npub const REQUIRED_RUNTIME: &str = "^0.0.9";\n')
            self.assertEqual(
                provenance.check_built_stub(Path(root), "consumer.words.v1", "0.1.0"),
                ["consumer.words.v1.rs: the stub requires runtime ^0.0.9, and the release's codegen writes ^0.1.0"],
            )

    def test_a_file_the_generator_did_not_write_is_named(self):
        with tempfile.TemporaryDirectory() as root:
            self.write(root, "pub struct Words;\n")
            self.assertEqual(
                provenance.check_built_stub(Path(root), "consumer.words.v1", "0.1.0"),
                ["consumer.words.v1.rs: the file does not carry the mark of protoc-gen-ostrel"],
            )


if __name__ == "__main__":
    unittest.main()
