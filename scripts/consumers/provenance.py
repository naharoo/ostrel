"""The provenance rule of a consumer harness: a consumer counts only if it was made from the artefacts a release
holds, and the resolution and the stubs it was built from say so when read back.

manifest <Cargo.toml> --names a,b,c
    No dependency on a named package comes from a path, a git repository or a workspace, and no `[patch]`,
    `[replace]` or workspace member stands for one.
tree <directory>
    No generated stub lies in the consumer's own tree: a stub is written into the build's output directory by the
    installed codegen, and one that is a file of the tree was written by something else, such as the generator of
    the repository.
stub <output directory> --package P --version V
    The build wrote the stub of P into its output directory, the generator marked it, and it requires the runtime of
    the release.
out-dir <cargo --message-format=json output> --package NAME
    Prints the output directory of the build script of NAME.
Prints each problem on standard error and exits 1; sends nothing anywhere.
"""

import argparse
import json
import re
import sys
import tomllib
from pathlib import Path

# The line every stub carries, whichever way it was placed: the header of the generator is not written where the
# stub is appended to the messages `prost-build` wrote, which is how a consumer's build script places it.
STUB_MARKER = "ostrel_sdk::require_runtime(REQUIRED_RUNTIME)"
REQUIRED_RUNTIME = 'pub const REQUIRED_RUNTIME: &str = "'
SKIPPED_DIRECTORIES = {"target", ".git", ".cargo"}
SOURCES = {"path": "a path", "git": "a git repository", "workspace": "a workspace"}


def dependency_tables(manifest):
    yield from (manifest.get(kind, {}) for kind in ("dependencies", "build-dependencies", "dev-dependencies"))
    for body in manifest.get("target", {}).values():
        yield from (body.get(kind, {}) for kind in ("dependencies", "build-dependencies", "dev-dependencies"))


def check_manifest(manifest, names):
    problems = []
    for table in dependency_tables(manifest):
        for key, spec in table.items():
            if not isinstance(spec, dict):
                continue
            package = spec.get("package", key)
            if package not in names:
                continue
            for source, text in SOURCES.items():
                if source in spec:
                    where = f" ({spec[source]})" if source == "path" else ""
                    problems.append(f"{package}: the manifest takes it from {text}{where}, not from the release")
    for section in ("patch", "replace"):
        if section in manifest:
            problems.append(f"the manifest has a [{section}] section")
    members = manifest.get("workspace", {}).get("members")
    if members:
        problems.append(f"the manifest is a workspace of members: {', '.join(members)}")
    return problems


def check_source_tree(root):
    problems = []
    root = Path(root)
    for path in sorted(root.rglob("*")):
        relative = path.relative_to(root)
        if not path.is_file() or SKIPPED_DIRECTORIES & set(relative.parts):
            continue
        try:
            text = path.read_text()
        except (UnicodeDecodeError, OSError):
            continue
        if STUB_MARKER in text:
            problems.append(
                f"{relative}: a generated stub lies in the consumer's own tree, so it was not written by the "
                "installed codegen at build time"
            )
    return problems


def check_built_stub(out_dir, package, version):
    name = f"{package}.rs"
    stub = Path(out_dir) / name
    if not stub.is_file():
        return [f"{name}: the build wrote no stub for {package} into {out_dir}"]
    text = stub.read_text()
    if STUB_MARKER not in text:
        return [f"{name}: the file does not carry the mark of protoc-gen-ostrel"]
    required = next(
        (line.split('"')[1] for line in text.splitlines() if line.startswith(REQUIRED_RUNTIME)), None
    )
    if required != f"^{version}":
        return [f"{name}: the stub requires runtime {required}, and the release's codegen writes ^{version}"]
    return []


def out_dir_of(output, package):
    """The output directory of the last build script run for `package`, whichever way cargo names the package."""
    named = re.compile(rf"(^|[/#]){re.escape(package)}([@# ]|$)")
    found = None
    for line in Path(output).read_text().splitlines():
        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            continue
        if message.get("reason") == "build-script-executed" and named.search(message.get("package_id", "")):
            found = message["out_dir"]
    return found


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    manifest = commands.add_parser("manifest")
    manifest.add_argument("path")
    manifest.add_argument("--names", required=True)
    tree = commands.add_parser("tree")
    tree.add_argument("directory")
    stub = commands.add_parser("stub")
    stub.add_argument("out_dir")
    stub.add_argument("--package", required=True)
    stub.add_argument("--version", required=True)
    out_dir = commands.add_parser("out-dir")
    out_dir.add_argument("output")
    out_dir.add_argument("--package", required=True)
    arguments = parser.parse_args()
    if arguments.command == "out-dir":
        found = out_dir_of(arguments.output, arguments.package)
        if found is None:
            print(f"consume: the build of {arguments.package} ran no build script", file=sys.stderr)
            return 1
        print(found)
        return 0
    if arguments.command == "manifest":
        problems = check_manifest(tomllib.loads(Path(arguments.path).read_text()), set(arguments.names.split(",")))
    elif arguments.command == "tree":
        problems = check_source_tree(arguments.directory)
    else:
        problems = check_built_stub(arguments.out_dir, arguments.package, arguments.version)
    for problem in problems:
        print(f"consume: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
