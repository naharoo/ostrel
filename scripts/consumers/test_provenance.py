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


class BuildScriptTest(unittest.TestCase):
    def test_a_manifest_that_names_a_build_script_is_named(self):
        self.assertEqual(
            provenance.check_manifest({"package": {"build": "mine.rs"}}, NAMES),
            ["the manifest names a build script of its own: the harness writes the build script"],
        )

    def test_a_manifest_that_names_none_has_nothing_to_say(self):
        self.assertEqual(provenance.check_manifest({"package": {"name": "consumer"}}, NAMES), [])


class SourceTreeTest(unittest.TestCase):
    def test_a_source_tree_without_a_generated_stub_has_nothing_to_say(self):
        with tempfile.TemporaryDirectory() as root:
            (Path(root) / "src").mkdir()
            (Path(root) / "src" / "main.rs").write_text("fn main() {}\n")
            self.assertEqual(provenance.check_source_tree(Path(root)), [])

    def test_a_stub_copied_into_the_tree_is_named_with_the_file(self):
        with tempfile.TemporaryDirectory() as root:
            (Path(root) / "src").mkdir()
            (Path(root) / "src" / "stub.rs").write_text(f"const _: () = {MARKER};\n")
            self.assertEqual(
                provenance.check_source_tree(Path(root)),
                ["src/stub.rs: a generated stub lies in the consumer's own tree, so it was not written by the "
                 "installed codegen at build time"],
            )

    def test_what_the_build_wrote_under_target_is_not_the_trees(self):
        with tempfile.TemporaryDirectory() as root:
            (Path(root) / "target" / "out").mkdir(parents=True)
            (Path(root) / "target" / "out" / "words.rs").write_text(f"const _: () = {MARKER};\n")
            self.assertEqual(provenance.check_source_tree(Path(root)), [])


class BuiltStubTest(unittest.TestCase):
    def write(self, root, text):
        (Path(root) / "consumer.words.v1.rs").write_text(text)

    def test_a_stub_the_build_wrote_for_the_released_runtime_has_nothing_to_say(self):
        with tempfile.TemporaryDirectory() as root:
            self.write(root, f'pub const REQUIRED_RUNTIME: &str = "^0.1.0";\nconst _: () = {MARKER};\n')
            self.assertEqual(provenance.check_built_stub(Path(root), "consumer.words.v1", "0.1.0"), [])

    def test_no_stub_in_the_build_output_is_named(self):
        with tempfile.TemporaryDirectory() as root:
            self.assertEqual(
                provenance.check_built_stub(Path(root), "consumer.words.v1", "0.1.0"),
                [f"consumer.words.v1.rs: the build wrote no stub for consumer.words.v1 into {root}"],
            )

    def test_a_stub_written_for_another_runtime_is_named(self):
        with tempfile.TemporaryDirectory() as root:
            self.write(root, f'pub const REQUIRED_RUNTIME: &str = "^0.0.9";\nconst _: () = {MARKER};\n')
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


class CompiledTest(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name) / "consumer"
        self.out_dir = Path(self.directory.name) / "out"
        self.registry = Path(self.directory.name) / "registry"
        for path in (self.root / "src", self.out_dir, self.registry):
            path.mkdir(parents=True)
        (self.out_dir / "consumer.words.v1.rs").write_text(
            f'pub const REQUIRED_RUNTIME: &str = "^0.1.0";\nconst _: () = {MARKER};\n'
        )

    def problems(self, *listed):
        dep_info = f"{self.root}/target/debug/consumer: " + " ".join(str(item) for item in listed) + "\n"
        return provenance.check_compiled(
            dep_info, self.root, self.out_dir, self.registry, "consumer.words.v1", "0.1.0"
        )

    def own(self):
        return [self.root / "src/main.rs", self.out_dir / "consumer.words.v1.rs", self.registry / "tokio/lib.rs"]

    def test_a_consumer_that_compiled_its_source_the_stub_its_build_wrote_and_the_registry_has_nothing_to_say(self):
        self.assertEqual(self.problems(*self.own(), "build.rs", "contract"), [])

    def test_a_relative_path_is_read_from_the_root_of_the_consumer(self):
        self.assertEqual(self.problems("src/main.rs", self.out_dir / "consumer.words.v1.rs"), [])

    def test_a_file_outside_what_the_consumer_may_compile_is_named_whatever_else_it_compiled(self):
        self.assertEqual(
            self.problems(*self.own(), "/elsewhere/words.rs"),
            ["/elsewhere/words.rs: the consumer compiled a file that is neither its own source nor written by its build"],
        )

    def test_a_dot_dot_that_leaves_the_source_directory_is_named(self):
        self.assertEqual(
            self.problems(*self.own(), "src/../../words.rs"),
            ["src/../../words.rs: the consumer compiled a file that is neither its own source nor written by its build"],
        )

    def test_a_consumer_that_did_not_compile_the_stub_its_build_wrote_is_named(self):
        self.assertEqual(
            self.problems(self.root / "src/main.rs", self.root / "src/words.rs"),
            [f"consumer.words.v1.rs: the consumer did not compile the stub its build wrote into {self.out_dir}"],
        )

    def test_a_space_in_a_path_is_read_as_part_of_it(self):
        dep_info = f"target: {self.root}/src/a\\ b.rs {self.out_dir}/consumer.words.v1.rs\n"
        self.assertEqual(
            provenance.dependencies_of(dep_info), [f"{self.root}/src/a b.rs", f"{self.out_dir}/consumer.words.v1.rs"]
        )

    def test_the_stub_it_compiled_is_read_for_the_mark_and_the_runtime(self):
        (self.out_dir / "consumer.words.v1.rs").write_text("pub struct Words;\n")
        self.assertEqual(
            self.problems(*self.own()),
            ["consumer.words.v1.rs: the file does not carry the mark of protoc-gen-ostrel"],
        )


class ContractTest(unittest.TestCase):
    def source(self, root, text):
        source = Path(root) / "contract"
        (source / "a" / "v1").mkdir(parents=True)
        (source / "a" / "v1" / "x.proto").write_text(text)
        return source

    def test_the_run_replaces_the_one_placeholder_and_leaves_the_source_alone(self):
        with tempfile.TemporaryDirectory() as root:
            source = self.source(root, "enum Run { RUN_UNSET = 0; }\n")
            provenance.contract_for_run(source, Path(root) / "target", "RUN_AB12")
            self.assertEqual((Path(root) / "target/a/v1/x.proto").read_text(), "enum Run { RUN_AB12 = 0; }\n")
            self.assertEqual((source / "a/v1/x.proto").read_text(), "enum Run { RUN_UNSET = 0; }\n")

    def test_a_contract_that_names_its_run_twice_or_never_is_refused(self):
        for text, count in (("enum Run { RUN_UNSET = 0; } // RUN_UNSET\n", 2), ("enum Run { RUN_A = 0; }\n", 0)):
            with self.subTest(count=count), tempfile.TemporaryDirectory() as root:
                with self.assertRaises(SystemExit) as raised:
                    provenance.contract_for_run(self.source(root, text), Path(root) / "target", "RUN_AB12")
                self.assertEqual(str(raised.exception), f"consume: the contract names its run {count} times, not once")

    def test_the_repositorys_own_contract_names_its_run_once(self):
        text = next((Path(__file__).parent / "contract").rglob("*.proto")).read_text()
        self.assertEqual(text.count(provenance.RUN_PLACEHOLDER), 1)


if __name__ == "__main__":
    unittest.main()
