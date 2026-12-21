"""Tests of the provenance rule for a TypeScript consumer: what its manifest, its tsconfig, its install and the
modules Node actually loaded must show before its call counts."""

import hashlib
import json
import os
import tempfile
import unittest
from pathlib import Path

import provenance

SDK = "@naharoo/ostrel-sdk"
TARBALL = "naharoo-ostrel-sdk-0.1.0.tgz"
INSTALLED_AS = "file:../artefacts/" + TARBALL


class Directory(unittest.TestCase):
    def setUp(self):
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.root = Path(self._temporary.name).resolve()
        self.artefacts = self.root / "artefacts"
        self.consumer = self.root / "work" / "consumer"
        self.artefacts.mkdir()
        self.consumer.mkdir(parents=True)

    def write(self, path, text):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path


class PackageTest(Directory):
    def problems(self, dependencies=None, **sections):
        package = {"name": "words-consumer", "dependencies": dependencies or {}, **sections}
        return provenance.check_ts_package(package, self.consumer, self.artefacts)

    def test_third_party_dependencies_have_nothing_to_say(self):
        self.assertEqual(self.problems({"@bufbuild/protobuf": "2.17.0"}), [])

    def test_the_tarball_npm_install_writes_for_a_staged_tarball_is_the_correct_consumer(self):
        self.assertEqual(self.problems({SDK: "file:../../artefacts/" + TARBALL}), [])

    def test_a_bare_path_is_named_whether_absolute_relative_or_from_the_home_directory(self):
        for spec in ("/repository/sdks/ts/packages/sdk", "../../repository/sdks/ts/packages/sdk", "./sdk", "~/sdk"):
            self.assertEqual(
                self.problems({"words": spec}),
                [f"words: {spec}: a path, which npm links or copies from where it lies and not from the staged artefacts"],
            )

    def test_a_github_shorthand_is_named_with_or_without_the_host(self):
        for spec in ("naharoo/ostrel", "github.com/naharoo/ostrel", "naharoo/ostrel#main"):
            self.assertEqual(
                self.problems({"words": spec}),
                [f"words: {spec}: a repository shorthand, which npm fetches from a repository and not from the staged artefacts"],
            )

    def test_versions_ranges_and_tags_have_nothing_to_say(self):
        self.assertEqual(
            self.problems({"a": "^2.17.0", "b": ">=1.0.0 <2", "c": "latest", "d": "1.x || 2.x", "e": "npm:other@1.2.3", "f": "npm:@scope/other@1.2.3"}),
            [],
        )

    def test_a_tarball_in_a_directory_with_a_space_or_a_link_in_its_name_is_the_correct_consumer(self):
        spaced = self.root / "the artefacts"
        spaced.mkdir()
        (self.root / "link").symlink_to(spaced)
        for artefacts, spec in (
            (spaced, "file:../../the artefacts/" + TARBALL),
            (self.root / "link", "file:../../link/" + TARBALL),
            (self.root / "the artefacts" / ".." / "the artefacts", "file:../../the artefacts/" + TARBALL),
        ):
            package = {"name": "words-consumer", "dependencies": {SDK: spec}}
            self.assertEqual(provenance.check_ts_package(package, self.consumer, artefacts), [], spec)

    def test_a_directory_is_named_since_npm_links_it_into_node_modules(self):
        self.assertEqual(
            self.problems({SDK: "file:../../repository/sdks/ts/packages/sdk"}),
            [
                f"{SDK}: file:../../repository/sdks/ts/packages/sdk: a directory, which npm links into "
                "node_modules; only a packed tarball of the staged artefacts may be a file: dependency"
            ],
        )

    def test_a_tarball_that_is_not_of_the_staged_artefacts_is_named(self):
        self.assertEqual(
            self.problems({SDK: "file:../../elsewhere/" + TARBALL}),
            [f"{SDK}: file:../../elsewhere/{TARBALL}: a tarball that is not in the staged artefacts {self.artefacts}"],
        )

    def test_a_link_dependency_is_named(self):
        self.assertEqual(
            self.problems({SDK: "link:../../repository/sdks/ts/packages/sdk"}),
            [f"{SDK}: link:../../repository/sdks/ts/packages/sdk: a link: dependency, which resolves to the directory it names"],
        )

    def test_the_workspace_protocol_is_named(self):
        self.assertEqual(
            self.problems({SDK: "workspace:*"}),
            [f"{SDK}: workspace:*: the workspace: protocol, which resolves to a workspace of the repository"],
        )

    def test_a_repository_or_a_url_is_named_whatever_package_it_is_for(self):
        for spec in ("git+https://example.invalid/ostrel.git", "github:naharoo/ostrel", "https://example.invalid/x.tgz"):
            with self.subTest(spec=spec):
                self.assertEqual(
                    self.problems({"words": spec}),
                    [f"words: {spec}: a dependency from a repository or a URL, not from the staged artefacts"],
                )

    def test_an_ostrel_package_from_the_registry_is_named(self):
        self.assertEqual(
            self.problems({SDK: "0.1.0"}),
            [f"{SDK}: 0.1.0: ostrel packages come from the tarballs of the staged artefacts, which the harness installs"],
        )

    def test_an_alias_of_an_ostrel_package_is_named(self):
        self.assertEqual(
            self.problems({"words": "npm:@naharoo/ostrel-sdk@0.1.0"}),
            ["words: npm:@naharoo/ostrel-sdk@0.1.0: an alias of an ostrel package, which comes from the staged artefacts"],
        )

    def test_every_table_of_dependencies_is_read(self):
        for table in ("devDependencies", "optionalDependencies", "peerDependencies"):
            with self.subTest(table=table):
                self.assertEqual(
                    self.problems(**{table: {SDK: "link:../x"}}),
                    [f"{SDK}: link:../x: a link: dependency, which resolves to the directory it names"],
                )

    def test_overrides_and_resolutions_are_named_whatever_they_redirect(self):
        for section in ("overrides", "resolutions"):
            with self.subTest(section=section):
                self.assertEqual(
                    self.problems(**{section: {SDK: "file:../../repository/sdks/ts/packages/sdk"}}),
                    [f"{section}: the manifest redirects packages, and a redirect can send an ostrel package anywhere"],
                )

    def test_a_pnpm_section_and_workspaces_are_named(self):
        self.assertEqual(
            self.problems(pnpm={"overrides": {SDK: "link:x"}}),
            ["pnpm: the manifest redirects packages, and a redirect can send an ostrel package anywhere"],
        )
        self.assertEqual(
            self.problems(workspaces=["packages/*"]),
            ["workspaces: the manifest is a workspace of the repository's layout, not a consumer"],
        )


class TreeTest(Directory):
    def test_a_template_of_sources_has_nothing_to_say(self):
        self.write(self.consumer / "package.json", "{}")
        self.write(self.consumer / "src" / "app.ts", "")
        self.assertEqual(provenance.check_ts_tree(self.consumer), [])

    def test_an_npm_configuration_is_named(self):
        self.write(self.consumer / ".npmrc", "registry=http://example.invalid/")
        self.assertEqual(
            provenance.check_ts_tree(self.consumer),
            [".npmrc: a configuration of a package manager can move where packages come from"],
        )

    def test_a_lock_the_harness_did_not_write_is_named(self):
        self.write(self.consumer / "package-lock.json", "{}")
        self.assertEqual(
            provenance.check_ts_tree(self.consumer),
            ["package-lock.json: a lock the harness did not write can pin any package to any source"],
        )

    def test_a_node_modules_in_the_template_is_named_even_where_it_holds_a_symlink_into_the_repository(self):
        (self.consumer / "node_modules" / "@naharoo").mkdir(parents=True)
        os.symlink(self.root, self.consumer / "node_modules" / "@naharoo" / "ostrel-sdk")
        self.assertEqual(
            provenance.check_ts_tree(self.consumer),
            ["node_modules: the harness installs it; a template that brings one brings what it holds, symlinks included"],
        )

    def test_another_package_managers_files_are_named(self):
        for name in (".yarnrc.yml", ".pnpmfile.cjs", "pnpm-workspace.yaml", ".pnp.cjs"):
            with self.subTest(name=name):
                self.write(self.consumer / name, "")
                self.assertEqual(
                    provenance.check_ts_tree(self.consumer),
                    [f"{name}: a configuration of a package manager can move where packages come from"],
                )
                (self.consumer / name).unlink()


class TsconfigTest(unittest.TestCase):
    def test_a_config_that_compiles_its_own_sources_has_nothing_to_say(self):
        self.assertEqual(provenance.check_tsconfig({"compilerOptions": {"module": "NodeNext"}, "include": ["src"]}), [])

    def test_a_mapping_of_an_import_is_named_whatever_it_maps_to(self):
        self.assertEqual(
            provenance.check_tsconfig({"compilerOptions": {"paths": {"@naharoo/ostrel-sdk": ["/repo/sdks/ts/packages/sdk/src"]}}}),
            ["tsconfig.json: compilerOptions.paths maps an import to a path of the repository's source, not to what npm installed"],
        )

    def test_a_base_url_a_root_dirs_and_type_roots_are_named(self):
        for option in ("baseUrl", "rootDirs", "typeRoots"):
            with self.subTest(option=option):
                self.assertEqual(
                    provenance.check_tsconfig({"compilerOptions": {option: "x"}}),
                    [f"tsconfig.json: compilerOptions.{option} maps an import to a path of the repository's source, not to what npm installed"],
                )

    def test_an_extended_config_and_references_are_named_since_they_can_bring_any_of_them(self):
        self.assertEqual(
            provenance.check_tsconfig({"extends": "../../sdks/ts/tsconfig.base.json", "references": [{"path": "x"}]}),
            [
                "tsconfig.json: extends brings the settings of another file, which can map an import to the repository",
                "tsconfig.json: references brings the settings of another file, which can map an import to the repository",
            ],
        )


class AncestorsTest(Directory):
    def test_no_node_modules_above_the_consumer_has_nothing_to_say(self):
        self.assertEqual(provenance.check_ancestors(self.consumer), [])

    def test_a_node_modules_above_the_consumer_is_named_since_node_resolves_from_every_ancestor(self):
        (self.root / "work" / "node_modules").mkdir()
        self.assertEqual(
            provenance.check_ancestors(self.consumer),
            [f"{self.root / 'work' / 'node_modules'}: a node_modules above the consumer, which Node resolves from after its own"],
        )


class InstallTest(Directory):
    def setUp(self):
        super().setUp()
        self.tarball = self.artefacts / TARBALL
        self.tarball.write_bytes(b"the packed sdk")
        digest = hashlib.sha512(b"the packed sdk").digest()
        import base64

        self.integrity = "sha512-" + base64.b64encode(digest).decode()
        self.package_directory = self.consumer / "node_modules" / "@naharoo" / "ostrel-sdk"
        self.write(self.package_directory / "package.json", json.dumps({"name": SDK, "version": "0.1.0"}))
        self.lock = {"packages": {"node_modules/" + SDK: {"version": "0.1.0", "resolved": "file:../../artefacts/" + TARBALL, "integrity": self.integrity}}}
        self.write_lock()

    def write_lock(self):
        self.write(self.consumer / "package-lock.json", json.dumps(self.lock))

    def problems(self):
        return provenance.check_ts_install(self.consumer, self.artefacts, "0.1.0", [SDK])

    def test_a_package_installed_from_the_staged_tarball_has_nothing_to_say(self):
        self.assertEqual(self.problems(), [])

    def test_a_lock_that_names_the_artefacts_through_a_link_a_space_or_a_dot_dot_is_the_correct_consumer(self):
        spaced = self.root / "the artefacts"
        spaced.mkdir()
        (spaced / TARBALL).write_bytes(b"the packed sdk")
        (self.root / "link").symlink_to(spaced)
        for artefacts, resolved in (
            (spaced, "file:../../the artefacts/" + TARBALL),
            (self.root / "link", "file:../../link/" + TARBALL),
            (self.root / "the artefacts" / ".." / "the artefacts", "file:../../the artefacts/" + TARBALL),
        ):
            self.lock["packages"]["node_modules/" + SDK]["resolved"] = resolved
            self.write_lock()
            self.assertEqual(provenance.check_ts_install(self.consumer, artefacts, "0.1.0", [SDK]), [], resolved)

    def test_a_package_that_is_not_installed_is_named(self):
        (self.package_directory / "package.json").unlink()
        self.package_directory.rmdir()
        self.assertEqual(self.problems(), [f"{SDK} is not installed in node_modules"])

    def test_another_version_than_the_release_is_named(self):
        self.write(self.package_directory / "package.json", json.dumps({"name": SDK, "version": "0.0.9"}))
        self.assertEqual(self.problems(), [f"{SDK} 0.0.9 is installed, and the release is 0.1.0"])

    def test_a_symlink_in_node_modules_is_named_with_the_directory_it_points_to(self):
        elsewhere = self.root / "repository"
        elsewhere.mkdir()
        (self.consumer / "node_modules" / "words").symlink_to(elsewhere)
        self.assertEqual(
            self.problems(),
            [f"node_modules/words is a symlink to {elsewhere}, not a copy of a staged tarball"],
        )

    def test_the_symlinks_of_the_bin_directory_are_the_tools_own(self):
        (self.consumer / "node_modules" / ".bin").mkdir()
        (self.consumer / "node_modules" / ".bin" / "tsc").symlink_to("../typescript/bin/tsc")
        self.assertEqual(self.problems(), [])

    def test_a_lock_that_records_another_source_is_named(self):
        self.lock["packages"]["node_modules/" + SDK]["resolved"] = "file:../../repository/sdks/ts/packages/sdk"
        self.write_lock()
        self.assertEqual(
            self.problems(),
            [f"{SDK}: the lock records file:../../repository/sdks/ts/packages/sdk, not a tarball of the staged artefacts"],
        )

    def test_a_lock_that_records_a_registry_source_is_named(self):
        self.lock["packages"]["node_modules/" + SDK]["resolved"] = "https://registry.npmjs.org/@naharoo/ostrel-sdk/-/ostrel-sdk-0.1.0.tgz"
        self.write_lock()
        self.assertEqual(
            self.problems(),
            [f"{SDK}: the lock records https://registry.npmjs.org/@naharoo/ostrel-sdk/-/ostrel-sdk-0.1.0.tgz, not a tarball of the staged artefacts"],
        )

    def test_an_integrity_that_is_not_the_staged_tarballs_is_named(self):
        self.lock["packages"]["node_modules/" + SDK]["integrity"] = "sha512-AAAA"
        self.write_lock()
        self.assertEqual(
            self.problems(),
            [f"{SDK}: the lock records the integrity sha512-AAAA, and the staged tarball's is {self.integrity}"],
        )

    def test_a_linked_package_in_the_lock_is_named(self):
        self.lock["packages"]["node_modules/words"] = {"resolved": "../../repository/x", "link": True}
        self.write_lock()
        self.assertEqual(
            self.problems(),
            ["node_modules/words: the lock links it to ../../repository/x"],
        )

    def test_a_package_the_lock_does_not_hold_is_named(self):
        self.lock["packages"].pop("node_modules/" + SDK)
        self.write_lock()
        self.assertEqual(self.problems(), [f"{SDK}: the lock records no source for it"])


class StubTest(Directory):
    def stub(self, text):
        return self.write(self.consumer / "generated" / "words_ostrel.ts", text)

    def test_a_stub_the_installed_generator_wrote_for_the_released_runtime_has_nothing_to_say(self):
        stub = self.stub('export const REQUIRED_RUNTIME = "^0.1.0";\n\nsdk.requireRuntime(REQUIRED_RUNTIME);\n')
        self.assertEqual(provenance.check_ts_stub(stub, "0.1.0"), [])

    def test_a_file_that_does_not_carry_the_mark_of_the_generator_is_named(self):
        stub = self.stub('export const REQUIRED_RUNTIME = "^0.1.0";\n')
        self.assertEqual(
            provenance.check_ts_stub(stub, "0.1.0"),
            ["words_ostrel.ts: the file does not carry the mark of protoc-gen-ostrel"],
        )

    def test_a_stub_for_another_runtime_is_named(self):
        stub = self.stub('export const REQUIRED_RUNTIME = "^0.2.0";\nsdk.requireRuntime(REQUIRED_RUNTIME);\n')
        self.assertEqual(
            provenance.check_ts_stub(stub, "0.1.0"),
            ["words_ostrel.ts: the stub requires runtime ^0.2.0, and the release's generator writes ^0.1.0"],
        )

    def test_a_missing_stub_is_named(self):
        missing = self.consumer / "generated" / "words_ostrel.ts"
        self.assertEqual(
            provenance.check_ts_stub(missing, "0.1.0"),
            [f"words_ostrel.ts: the generator wrote no stub at {missing}"],
        )

    def test_a_typescript_stub_in_the_consumers_tree_is_named_with_the_file(self):
        self.write(self.consumer / "src" / "words_ostrel.ts", "sdk.requireRuntime(REQUIRED_RUNTIME);\n")
        self.assertEqual(
            provenance.check_source_tree(self.consumer),
            [
                "src/words_ostrel.ts: a generated stub lies in the consumer's own tree, so it was not written by the "
                "installed codegen at build time"
            ],
        )


class TscFilesTest(Directory):
    def listing(self, *files):
        return "\n".join(str(file) for file in files) + "\n"

    def problems(self, *files):
        return provenance.check_tsc_files(self.listing(*files), self.consumer, [SDK])

    def test_files_of_the_consumer_and_its_node_modules_have_nothing_to_say(self):
        self.assertEqual(
            self.problems(
                self.consumer / "src" / "app.ts",
                self.consumer / "node_modules" / "typescript" / "lib" / "lib.es2023.d.ts",
                self.consumer / "node_modules" / "@naharoo" / "ostrel-sdk" / "dist" / "index.d.ts",
            ),
            [],
        )

    def test_a_file_outside_the_consumer_is_named_though_the_config_says_nothing_of_it(self):
        outside = self.root / "repository" / "sdks" / "ts" / "packages" / "sdk" / "src" / "index.ts"
        self.assertEqual(
            self.problems(
                self.consumer / "src" / "app.ts",
                outside,
                self.consumer / "node_modules" / "@naharoo" / "ostrel-sdk" / "dist" / "index.d.ts",
            ),
            [f"tsc compiled {outside}, which is outside the consumer"],
        )

    def test_a_compile_that_read_no_types_of_the_package_is_named(self):
        self.assertEqual(
            self.problems(self.consumer / "src" / "app.ts"),
            [f"tsc read no types of {SDK} from the consumer's node_modules"],
        )

    def test_lines_that_are_not_files_are_not_read_as_files(self):
        listing = "error TS2307: nothing\n" + self.listing(
            self.consumer / "node_modules" / "@naharoo" / "ostrel-sdk" / "dist" / "index.d.ts"
        )
        self.assertEqual(provenance.check_tsc_files(listing, self.consumer, [SDK]), [])


class ResolutionTest(Directory):
    COMMANDS = ["describe", "respond", "call"]
    REQUIRED = ["node_modules/@naharoo/ostrel-sdk/dist/index.js", "dist/generated/consumer/words/v1/words_ostrel.js"]

    def url(self, relative):
        return (self.consumer / relative).as_uri()

    def report(self, command, extra=()):
        urls = [self.url(relative) for relative in self.REQUIRED] + list(extra) + ["node:fs"]
        return {
            "command": command,
            "node_path": None,
            "node_options": None,
            "resolved": [{"specifier": "x", "url": url} for url in urls],
            "loaded": urls,
            "cache": [],
        }

    def problems(self, reports):
        return provenance.check_ts_resolution(reports, self.consumer, self.COMMANDS, self.REQUIRED)

    def clean(self):
        return [self.report(command) for command in self.COMMANDS]

    def test_modules_of_the_consumers_node_modules_and_build_have_nothing_to_say(self):
        self.assertEqual(self.problems(self.clean()), [])

    def test_a_module_outside_the_consumer_is_named_with_the_command_that_loaded_it(self):
        outside = (self.root / "repository" / "sdks" / "ts" / "packages" / "sdk" / "dist" / "index.js").as_uri()
        reports = self.clean()
        reports[1] = self.report("respond", [outside])
        self.assertEqual(
            self.problems(reports),
            [f"respond: loaded {Path(outside[len('file://'):])}, which is outside the consumer's node_modules and its own build"],
        )

    def test_a_module_loaded_only_by_call_is_seen_though_describe_is_clean(self):
        outside = (self.root / "decoy.mjs").as_uri()
        reports = self.clean()
        reports[2] = self.report("call", [outside])
        problems = self.problems(reports)
        self.assertTrue(problems)
        self.assertTrue(all(problem.startswith("call: loaded ") for problem in problems))

    def test_a_path_that_resolves_through_a_symlink_out_of_the_consumer_is_named_by_its_real_path(self):
        target = self.root / "repository"
        target.mkdir()
        (target / "index.js").write_text("")
        (self.consumer / "node_modules").mkdir()
        (self.consumer / "node_modules" / "words").symlink_to(target)
        reports = self.clean()
        reports[0] = self.report("describe", [self.url("node_modules/words/index.js")])
        self.assertEqual(
            self.problems(reports)[:1],
            [f"describe: loaded {target / 'index.js'}, which is outside the consumer's node_modules and its own build"],
        )

    def test_a_non_file_url_is_named(self):
        reports = self.clean()
        reports[0] = self.report("describe", ["https://example.invalid/x.js"])
        self.assertIn(
            "describe: loaded https://example.invalid/x.js, which is not a file of the consumer",
            self.problems(reports),
        )

    def test_a_command_without_a_report_is_named_so_that_a_consumer_that_never_ran_it_cannot_pass(self):
        self.assertEqual(
            self.problems(self.clean()[:2]),
            ["no report for the command call: the probe saw no run of it"],
        )

    def test_a_command_that_never_loaded_what_is_required_is_named(self):
        reports = self.clean()
        reports[1]["loaded"] = reports[1]["loaded"][:1]
        reports[1]["resolved"] = reports[1]["resolved"][:1]
        self.assertEqual(
            self.problems(reports),
            [f"respond: the consumer loaded nothing from {self.REQUIRED[1]}"],
        )

    def test_a_node_path_and_node_options_in_the_consumers_process_are_named(self):
        reports = self.clean()
        reports[0]["node_path"] = "/repository/node_modules"
        reports[0]["node_options"] = "--require /x.js"
        self.assertEqual(
            self.problems(reports),
            [
                "describe: NODE_PATH was /repository/node_modules in the consumer's process",
                "describe: NODE_OPTIONS was --require /x.js in the consumer's process",
            ],
        )

    def test_a_module_in_the_require_cache_counts_as_loaded(self):
        reports = self.clean()
        reports[2]["cache"] = [str(self.root / "decoy.cjs")]
        self.assertEqual(
            self.problems(reports),
            [f"call: loaded {self.root / 'decoy.cjs'}, which is outside the consumer's node_modules and its own build"],
        )


class ReportsTest(Directory):
    def test_the_report_of_a_process_joins_what_its_hooks_wrote(self):
        directory = self.root / "probe"
        directory.mkdir()
        (directory / "7.json").write_text(json.dumps({"command": "call", "node_path": None, "node_options": None, "cache": ["/x.cjs"]}))
        (directory / "7.hooks.jsonl").write_text(
            json.dumps({"resolved": {"specifier": "a", "url": "file:///a.js"}}) + "\n"
            + json.dumps({"loaded": "file:///a.js"}) + "\n"
        )
        self.assertEqual(
            provenance.read_ts_reports(directory),
            [
                {
                    "command": "call",
                    "node_path": None,
                    "node_options": None,
                    "cache": ["/x.cjs"],
                    "resolved": [{"specifier": "a", "url": "file:///a.js"}],
                    "loaded": ["file:///a.js"],
                }
            ],
        )

    def test_a_process_that_wrote_no_report_leaves_nothing_to_read(self):
        directory = self.root / "probe"
        directory.mkdir()
        self.assertEqual(provenance.read_ts_reports(directory), [])


if __name__ == "__main__":
    unittest.main()
