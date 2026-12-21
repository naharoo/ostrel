"""Tests of the provenance rule: what a consumer's resolution and its stubs must show before its call counts."""

import json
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


PY_MARKER = provenance.PYTHON_STUB_MARKER
ARTEFACTS = "/art"
REQUIRED = ["ostrel", "consumer.words.v1.words_ostrel"]


def clean_report():
    return {
        "prefix": "/work/consumer/venv",
        "base_prefix": "/usr/local",
        "standard_library": ["/usr/local/lib/python311.zip", "/usr/local/lib/python3.11", "/usr/local/lib/python3.11/lib-dynload"],
        "sys_path": ["/usr/local/lib/python311.zip", "/usr/local/lib/python3.11", "/usr/local/lib/python3.11/lib-dynload", "/work/consumer/venv/lib/python3.11/site-packages"],
        "modules": {
            "ostrel": "/work/consumer/venv/lib/python3.11/site-packages/ostrel/__init__.py",
            "consumer.words.v1.words_ostrel": "/work/consumer/venv/lib/python3.11/site-packages/consumer/words/v1/words_ostrel.py",
            "json": "/usr/local/lib/python3.11/json/__init__.py",
        },
        "dist": {
            "version": "0.1.0",
            "direct_url": {"url": "file:///art/ostrel-0.1.0-py3-none-any.whl", "archive_info": {"hashes": {"sha256": "ab"}}},
        },
        "site_packages": ["ostrel", "ostrel-0.1.0.dist-info", "distutils-precedence.pth"],
        "pth": {"distutils-precedence.pth": ["import os; var = 'SETUPTOOLS_USE_DISTUTILS'"]},
    }


class PythonResolutionTest(unittest.TestCase):
    def problems(self, report):
        return provenance.check_python_resolution(report, "0.1.0", ARTEFACTS, REQUIRED)

    def test_a_wheel_of_the_artefacts_imported_from_the_environment_has_nothing_to_say(self):
        self.assertEqual(self.problems(clean_report()), [])

    def test_an_editable_install_is_named(self):
        report = clean_report()
        report["dist"]["direct_url"] = {"url": "file:///work/sdks/python", "dir_info": {"editable": True}}
        self.assertEqual(
            self.problems(report),
            ["ostrel is an editable install: it is imported from the directory it was installed from"],
        )

    def test_an_editable_shim_in_site_packages_is_named_whatever_the_metadata_says(self):
        report = clean_report()
        report["site_packages"] += ["__editable___ostrel_0_1_0_finder.py"]
        self.assertEqual(
            self.problems(report),
            ["site-packages holds __editable___ostrel_0_1_0_finder.py: an editable install"],
        )

    def test_the_editable_shim_hatchling_writes_is_named_by_its_name_alone(self):
        report = clean_report()
        report["site_packages"] += ["_editable_impl_ostrel.pth"]
        report["pth"]["_editable_impl_ostrel.pth"] = ["import _editable_impl_ostrel"]
        self.assertEqual(
            self.problems(report),
            ["site-packages holds _editable_impl_ostrel.pth: an editable install"],
        )

    def test_a_pth_file_that_adds_a_path_is_named_with_the_path(self):
        report = clean_report()
        report["site_packages"] += ["mine.pth"]
        report["pth"]["mine.pth"] = ["/work/sdks/python/src"]
        self.assertEqual(self.problems(report), ["mine.pth adds /work/sdks/python/src to sys.path"])

    def test_a_directory_requirement_is_named(self):
        report = clean_report()
        report["dist"]["direct_url"] = {"url": "file:///work/sdks/python", "dir_info": {}}
        self.assertEqual(
            self.problems(report),
            ["ostrel was installed from a directory (file:///work/sdks/python), not from the staged artefacts"],
        )

    def test_a_version_control_requirement_is_named(self):
        report = clean_report()
        report["dist"]["direct_url"] = {"url": "https://example.invalid/ostrel.git", "vcs_info": {"vcs": "git"}}
        self.assertEqual(
            self.problems(report),
            ["ostrel was installed from a version control repository (https://example.invalid/ostrel.git), "
             "not from the staged artefacts"],
        )

    def test_an_archive_that_is_not_in_the_staged_artefacts_is_named(self):
        report = clean_report()
        report["dist"]["direct_url"]["url"] = "file:///elsewhere/ostrel-0.1.0-py3-none-any.whl"
        self.assertEqual(
            self.problems(report),
            ["ostrel was installed from file:///elsewhere/ostrel-0.1.0-py3-none-any.whl, "
             "not from the staged artefacts in /art"],
        )

    def test_a_distribution_that_names_no_source_was_installed_from_an_index_and_is_named(self):
        report = clean_report()
        report["dist"]["direct_url"] = None
        self.assertEqual(
            self.problems(report),
            ["ostrel was not installed from a file of the staged artefacts: its metadata names no source"],
        )

    def test_another_version_than_the_release_is_named(self):
        report = clean_report()
        report["dist"]["version"] = "0.0.9"
        self.assertEqual(self.problems(report), ["ostrel 0.0.9 is installed, and the release is 0.1.0"])

    def test_a_sys_path_entry_outside_the_environment_is_named(self):
        report = clean_report()
        report["sys_path"].insert(0, "/work/sdks/python/src")
        self.assertEqual(
            self.problems(report),
            ["sys.path holds /work/sdks/python/src, which is outside the environment of the consumer"],
        )

    def test_a_module_imported_from_outside_the_environment_is_named_though_sys_path_is_clean(self):
        report = clean_report()
        report["modules"]["ostrel"] = "/work/sdks/python/src/ostrel/__init__.py"
        self.assertEqual(
            self.problems(report),
            ["ostrel is imported from /work/sdks/python/src/ostrel/__init__.py, "
             "outside the environment of the consumer"],
        )

    def test_a_module_that_was_never_imported_is_named_so_that_a_consumer_that_imports_nothing_cannot_pass(self):
        report = clean_report()
        del report["modules"]["consumer.words.v1.words_ostrel"]
        self.assertEqual(self.problems(report), ["the consumer imported no module named consumer.words.v1.words_ostrel"])

    def test_a_path_that_leaves_the_environment_by_dot_dot_is_named_whatever_it_starts_with(self):
        report = clean_report()
        leaving = "/work/consumer/venv/../../../repo/sdks/python/src"
        report["sys_path"].insert(0, leaving)
        report["modules"]["ostrel"] = leaving + "/ostrel/__init__.py"
        self.assertEqual(
            self.problems(report),
            [
                f"sys.path holds {leaving}, which is outside the environment of the consumer",
                f"ostrel is imported from {leaving}/ostrel/__init__.py, outside the environment of the consumer",
            ],
        )

    def test_a_standard_library_path_with_dot_dot_that_stays_in_the_standard_library_is_not_named(self):
        report = clean_report()
        report["sys_path"][1] = "/usr/local/lib/python3.11/json/.."
        self.assertEqual(self.problems(report), [])

    def test_a_symlink_inside_the_environment_that_points_into_the_repository_is_named_by_where_it_leads(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            site = root / "venv" / "lib" / "site-packages"
            source = root / "repository" / "sdks" / "python" / "src" / "ostrel"
            source.mkdir(parents=True)
            site.mkdir(parents=True)
            (source / "__init__.py").write_text("")
            (site / "ostrel").symlink_to(source)
            (site / "src").symlink_to(source.parent)
            report = json.loads(json.dumps(clean_report()).replace("/work/consumer/venv", str(root / "venv")))
            report["sys_path"].append(str(site / "src"))
            report["modules"]["ostrel"] = str(site / "ostrel" / "__init__.py")
            self.assertEqual(
                self.problems(report),
                [
                    f"sys.path holds {site / 'src'}, which is outside the environment of the consumer",
                    f"ostrel is imported from {site / 'ostrel' / '__init__.py'}, "
                    "outside the environment of the consumer",
                ],
            )

    def test_a_file_of_the_standard_library_that_the_system_links_elsewhere_is_the_interpreters_own(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            (root / "etc").mkdir()
            (root / "etc" / "sitecustomize.py").write_text("")
            (root / "lib" / "python3.11").mkdir(parents=True)
            (root / "lib" / "python3.11" / "sitecustomize.py").symlink_to(root / "etc" / "sitecustomize.py")
            report = clean_report()
            report["standard_library"].append(str(root / "lib" / "python3.11"))
            report["modules"]["sitecustomize"] = str(root / "lib" / "python3.11" / "sitecustomize.py")
            self.assertEqual(self.problems(report), [])

    def test_a_dot_dot_that_leaves_the_standard_library_is_named_though_it_starts_inside_it(self):
        report = clean_report()
        report["modules"]["json"] = "/usr/local/lib/python3.11/../../../src/repository/json.py"
        self.assertEqual(
            self.problems(report),
            ["json is imported from /usr/local/lib/python3.11/../../../src/repository/json.py, "
             "outside the environment of the consumer"],
        )

    def test_a_path_under_the_prefix_of_the_interpreter_that_is_not_its_standard_library_is_named(self):
        report = clean_report()
        report["sys_path"].append("/usr/local/src/repository/sdks/python/src")
        report["modules"]["json"] = "/usr/local/src/repository/json.py"
        self.assertEqual(
            self.problems(report),
            [
                "sys.path holds /usr/local/src/repository/sdks/python/src, "
                "which is outside the environment of the consumer",
                "json is imported from /usr/local/src/repository/json.py, outside the environment of the consumer",
            ],
        )

    def test_a_wheel_whose_path_has_a_space_in_it_is_the_correct_consumer_though_pip_writes_it_percent_encoded(self):
        report = clean_report()
        report["dist"]["direct_url"]["url"] = "file:///the%20art/ostrel-0.1.0-py3-none-any.whl"
        self.assertEqual(provenance.check_python_resolution(report, "0.1.0", "/the art", REQUIRED), [])

    def test_a_wheel_named_through_a_dot_dot_is_the_correct_consumer_though_pip_writes_the_path_without_it(self):
        report = clean_report()
        report["dist"]["direct_url"]["url"] = "file:///work/art/ostrel-0.1.0-py3-none-any.whl"
        self.assertEqual(provenance.check_python_resolution(report, "0.1.0", "/work/rev/../art", REQUIRED), [])

    def test_a_wheel_in_a_directory_named_through_a_link_is_the_correct_consumer(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            (root / "real art").mkdir()
            (root / "link").symlink_to(root / "real art")
            report = clean_report()
            for url_root in (root / "link", root / "real art"):
                report["dist"]["direct_url"]["url"] = f"file://{str(url_root).replace(' ', '%20')}/ostrel-0.1.0-py3-none-any.whl"
                self.assertEqual(
                    provenance.check_python_resolution(report, "0.1.0", str(root / "link"), REQUIRED), [],
                    str(url_root),
                )

    def test_a_wheel_that_leaves_the_artefacts_by_dot_dot_is_named(self):
        report = clean_report()
        report["dist"]["direct_url"]["url"] = "file:///art/../elsewhere/ostrel-0.1.0-py3-none-any.whl"
        self.assertEqual(
            self.problems(report),
            ["ostrel was installed from file:///art/../elsewhere/ostrel-0.1.0-py3-none-any.whl, "
             "not from the staged artefacts in /art"],
        )

    def test_a_wheel_that_is_a_link_in_the_artefacts_to_a_file_elsewhere_is_named(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            (root / "art").mkdir()
            (root / "elsewhere").mkdir()
            (root / "elsewhere" / "ostrel-0.1.0-py3-none-any.whl").write_bytes(b"")
            (root / "art" / "ostrel-0.1.0-py3-none-any.whl").symlink_to(root / "elsewhere" / "ostrel-0.1.0-py3-none-any.whl")
            report = clean_report()
            report["dist"]["direct_url"]["url"] = f"file://{root}/art/ostrel-0.1.0-py3-none-any.whl"
            self.assertEqual(
                provenance.check_python_resolution(report, "0.1.0", str(root / "art"), REQUIRED),
                [f"ostrel was installed from file://{root}/art/ostrel-0.1.0-py3-none-any.whl, "
                 f"not from the staged artefacts in {root / 'art'}"],
            )

class PythonReportsTest(unittest.TestCase):
    def reports(self, **by_command):
        return [{**clean_report(), "command": command, **extra} for command, extra in by_command.items()]

    def problems(self, reports, commands=("describe", "respond", "call")):
        return provenance.check_python_reports(reports, list(commands), "0.1.0", ARTEFACTS, REQUIRED)

    def test_every_command_of_the_consumer_read_back_clean_has_nothing_to_say(self):
        self.assertEqual(self.problems(self.reports(describe={}, respond={}, call={})), [])

    def test_a_command_that_left_no_report_is_named_so_that_a_responder_killed_without_ending_cannot_pass(self):
        self.assertEqual(
            self.problems(self.reports(describe={}, call={})),
            ["respond: no report for the command: the probe saw no run of it"],
        )

    def test_a_repository_path_added_by_the_call_alone_is_named_with_the_command(self):
        leaking = clean_report()["sys_path"] + ["/work/sdks/python/src"]
        self.assertEqual(
            self.problems(self.reports(describe={}, respond={}, call={"sys_path": leaking})),
            ["call: sys.path holds /work/sdks/python/src, which is outside the environment of the consumer"],
        )

    def test_a_module_imported_from_the_repository_by_the_responder_alone_is_named_with_the_command(self):
        modules = {**clean_report()["modules"], "ostrel": "/work/sdks/python/src/ostrel/__init__.py"}
        self.assertEqual(
            self.problems(self.reports(describe={}, respond={"modules": modules}, call={})),
            ["respond: ostrel is imported from /work/sdks/python/src/ostrel/__init__.py, "
             "outside the environment of the consumer"],
        )

    def test_the_reports_a_probe_wrote_are_read_in_the_order_of_their_files(self):
        with tempfile.TemporaryDirectory() as temporary:
            for name, command in (("20.json", "call"), ("3.json", "describe")):
                Path(temporary, name).write_text(json.dumps({"command": command}))
            Path(temporary, "ignored.txt").write_text("not a report")
            self.assertEqual(
                provenance.read_python_reports(temporary), [{"command": "call"}, {"command": "describe"}]
            )



class PythonStubTest(unittest.TestCase):
    def write(self, text):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        path = Path(directory.name) / "words_ostrel.py"
        path.write_text(text)
        return path

    def test_a_stub_the_installed_generator_wrote_for_the_released_runtime_has_nothing_to_say(self):
        stub = self.write(f'REQUIRED_RUNTIME: _Final = "^0.1.0"\n{PY_MARKER}\n')
        self.assertEqual(provenance.check_python_stub(stub, "0.1.0"), [])

    def test_a_file_that_does_not_carry_the_mark_of_the_generator_is_named(self):
        stub = self.write('REQUIRED_RUNTIME: _Final = "^0.1.0"\n')
        self.assertEqual(
            provenance.check_python_stub(stub, "0.1.0"),
            [f"{stub.name}: the file does not carry the mark of protoc-gen-ostrel"],
        )

    def test_a_stub_for_another_runtime_is_named(self):
        stub = self.write(f'REQUIRED_RUNTIME: _Final = "^0.0.9"\n{PY_MARKER}\n')
        self.assertEqual(
            provenance.check_python_stub(stub, "0.1.0"),
            [f"{stub.name}: the stub requires runtime ^0.0.9, and the release's generator writes ^0.1.0"],
        )

    def test_a_missing_stub_is_named(self):
        self.assertEqual(
            provenance.check_python_stub(Path("/nonexistent/words_ostrel.py"), "0.1.0"),
            ["words_ostrel.py: the generator wrote no stub at /nonexistent/words_ostrel.py"],
        )

    def test_a_python_stub_in_the_consumers_tree_is_named_with_the_file(self):
        with tempfile.TemporaryDirectory() as root:
            (Path(root) / "words_ostrel.py").write_text(f"{PY_MARKER}\n")
            self.assertEqual(
                provenance.check_source_tree(Path(root)),
                ["words_ostrel.py: a generated stub lies in the consumer's own tree, so it was not written by the "
                 "installed codegen at build time"],
            )


class RequirementsTest(unittest.TestCase):
    def test_requirements_of_third_party_packages_have_nothing_to_say(self):
        self.assertEqual(provenance.check_requirements("# the consumer needs none\nrequests==2.32.0\n"), [])

    def test_an_editable_requirement_is_named(self):
        self.assertEqual(
            provenance.check_requirements("-e /work/sdks/python\n"),
            ["-e /work/sdks/python: an editable install; the harness installs ostrel from the staged artefacts"],
        )

    def test_a_requirement_that_names_ostrel_by_path_is_named(self):
        self.assertEqual(
            provenance.check_requirements("ostrel @ file:///work/sdks/python\n"),
            ["ostrel @ file:///work/sdks/python: a requirement for ostrel; the harness installs it from the staged artefacts"],
        )

    def test_a_requirement_for_ostrel_by_version_is_named(self):
        self.assertEqual(
            provenance.check_requirements("ostrel==0.1.0\n"),
            ["ostrel==0.1.0: a requirement for ostrel; the harness installs it from the staged artefacts"],
        )

    def test_a_version_control_requirement_is_named(self):
        self.assertEqual(
            provenance.check_requirements("git+https://example.invalid/ostrel.git#subdirectory=sdks/python\n"),
            ["git+https://example.invalid/ostrel.git#subdirectory=sdks/python: a version control requirement"],
        )

    def test_a_path_requirement_is_named(self):
        self.assertEqual(
            provenance.check_requirements("/work/sdks/python\n"),
            ["/work/sdks/python: a path requirement"],
        )

    def test_an_option_that_changes_where_packages_come_from_is_named(self):
        self.assertEqual(
            provenance.check_requirements("--find-links /work\n"),
            ["--find-links /work: an option that changes where packages come from"],
        )

    def test_a_direct_reference_to_a_repository_is_named_whatever_the_package_is_called(self):
        self.assertEqual(
            provenance.check_requirements("foo @ git+https://example.invalid/foo.git\n"),
            ["foo @ git+https://example.invalid/foo.git: a direct reference, which names where the package comes from"],
        )

    def test_a_direct_reference_to_a_path_is_named_whatever_the_package_is_called(self):
        self.assertEqual(
            provenance.check_requirements("foo @ file:///work/sdks/python\n"),
            ["foo @ file:///work/sdks/python: a direct reference, which names where the package comes from"],
        )

    def test_a_direct_reference_to_an_archive_without_spaces_or_with_extras_is_named(self):
        self.assertEqual(
            provenance.check_requirements("foo@https://example.invalid/foo.zip\nbar[extra] @ https://example.invalid/bar.zip ; python_version >= '3'\n"),
            [
                "foo@https://example.invalid/foo.zip: a direct reference, which names where the package comes from",
                "bar[extra] @ https://example.invalid/bar.zip ; python_version >= '3': a direct reference, "
                "which names where the package comes from",
            ],
        )

    def test_a_pinned_requirement_with_a_marker_has_nothing_to_say(self):
        self.assertEqual(provenance.check_requirements("foo[extra]==1.2 ; python_version >= '3.11'\n"), [])
