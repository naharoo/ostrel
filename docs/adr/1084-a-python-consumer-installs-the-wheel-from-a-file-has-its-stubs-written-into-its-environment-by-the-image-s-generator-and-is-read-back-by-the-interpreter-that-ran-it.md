# 1084. A Python consumer installs the wheel from a file, has its stubs written into its environment by the image's generator, and is read back by the interpreter that ran it

- Status: Accepted
- Date: 2026-12-21

## Context

[ADR 1081](1081-a-consumer-counts-only-if-its-resolution-and-its-stubs-read-back-as-the-release-s-and-no-path-link-editable-or-workspace-source-can-pass.md) asks each language for its own expression of the provenance rule, and [ADR 1083](1083-a-stub-generator-that-is-the-node-binary-is-taken-from-the-released-artefact-and-a-binary-the-repository-built-is-refused-for-the-step.md) says that where the SDK ships no generator the stubs come from the released image. The Python package ships none (`pyproject.toml` has no `[project.scripts]`, and the wheel holds `ostrel/` only), so this stage generates with `protoc-gen-ostrel`, which is the `ostrel` binary of the image, and takes `protoc` for the messages from the machine as the other stages' tools are.

The table of ADR 1081 named `pip freeze`, direct URLs, an empty `PYTHONPATH` and each `__file__`. Installing the real package showed what each of those reads: `pip install <wheel file>` writes a `direct_url.json` with `archive_info` and the file's URL; `pip install <directory>` writes `dir_info` and `pip install -e` writes `dir_info.editable`, and the editable install of this package (a hatchling project) leaves `_editable_impl_ostrel.pth`, which names a directory, and not the `__editable__*` of setuptools.

## Decision

- **The wheel is installed from a file of the artefact directory**, `pip install --isolated <dir>/ostrel-<version>-py3-none-any.whl`, so that the distribution's `direct_url.json` is the read-back: a `file:` URL of a `.whl` under the artefact directory, with no `dir_info` and no `vcs_info`. A distribution with no `direct_url.json` was installed from an index, where the release's version may exist as a different file, and is refused as well. The harness writes the requirement for ostrel; the template's `requirements.txt` holds third-party requirements only, and one that names ostrel, a path, a repository, `-e` or any option is refused before pip runs.
- **The stubs are written into the consumer's environment**, not beside its source: `protoc` runs with the generator linked as `protoc-gen-ostrel`, and `consumer/words/v1/*` is copied into the site-packages of the environment, so that the stub is a module the environment holds like ostrel, and the consumer's own directory holds none (a file of it that carries the stub's mark is refused). The interpreter runs isolated (`-I`), which drops the directory of the script from `sys.path`: a stub or a package in the consumer's directory cannot be imported without the consumer adding a path itself.
- **The interpreter is asked, not the installer.** `python_probe.py` runs the consumer's own `describe` under the environment's interpreter, which imports what the consumer imports, and reports `sys.path`, the file each imported module resolves to, the `.pth` files and site-packages. Every `sys.path` entry and every module file must lie under the environment or the interpreter's own installation, and `ostrel` and the stub must have been imported. A path the consumer adds in `respond` or `call` after `describe` is not seen; `describe` is the one command that runs without a node, and the imports of a consumer are made at its top.
- **A machine that names `PYTHONPATH` or `PYTHONHOME` is refused**, naming it, and not silently scrubbed: `-I` already ignores them, and a refusal says that a path the machine named was not read. The other variables of the machine do not reach the environment's build (the allowlist of ADR 1081, now one file shared by both languages, with pip's own options ignored by `--isolated`).
- **The run name is read from the stub's descriptor set**: the caller prints the first value of the `Run` enum found in `DESCRIPTOR_SET` of the stub the generator wrote, so a stub generated for another run prints another name.

## Consequences

ADR 1081's Python row is corrected to this. The editable, directory, version-control and wrong-archive cases of the read-back are tested over crafted reports (`test_provenance.py`), each with its own message, and the same routes are refused end to end where a template can reach them (`python-test.sh`). Nothing here gives the harness a way to run the image as a node: the generator is the image's binary, as in ADR 1083.

What is not claimed: the interpreter is read after `describe`, so an import made only in the other commands is not seen; and a template written to forge the proof, which hand-writes a stub and parses the run name out of the stub the build wrote, is not caught, as ADR 1081 says for every language.
