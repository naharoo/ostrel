"""The provenance rule of a consumer harness: a consumer counts only if it was made from the artefacts a release
holds, and the resolution and the stubs it was built from say so when read back.

manifest <Cargo.toml> --names a,b,c
    No dependency on a named package comes from a path, a git repository or a workspace, and no `[patch]`,
    `[replace]` or workspace member stands for one.
tree <directory>
    No generated stub lies in the consumer's own tree: a stub is written into the build's output directory by the
    installed codegen, and one that is a file of the tree was written by something else, such as the generator of
    the repository.
compiled <dep-info file of the consumer> --root R --out-dir D --registry-src S --package P --version V
    What the consumer compiled is its own `src`, the stub its build wrote into D, the packages of the registry S and
    what its build script watches, and nothing else; the stub of P is among them, the generator marked it and it requires the runtime of the
    release. This is what ties the checked stub to the one that was compiled.
run-name
    Prints the name of a fresh run, which the contract of the run carries as the one value of its `Run` enum.
contract <source> <target> --run NAME
    Copies the contract of the consumers into <target>, with the value of its `Run` enum named NAME.
out-dir <cargo --message-format=json output> --package NAME
    Prints the output directory of the build script of NAME.
requirements <file>
    The requirements a Python consumer names are third-party ones: none names ostrel, a path, a repository or an
    option that moves where packages come from.
python-stub <file> --version V
    The stub the installed generator wrote carries its mark and requires the runtime of the release.
python-resolution <report.json> --version V --artefacts D --require a,b
    What the interpreter of the consumer's environment imported and where ostrel was installed from, read back from
    the environment (see python_probe.py): the installed distribution is a wheel of the staged artefacts D, nothing
    editable, every path and every imported module lies under the environment, and each required module was imported.
Prints each problem on standard error and exits 1; sends nothing anywhere.
"""

import argparse
import json
import os
import re
import secrets
import shutil
import sys
import tomllib
from pathlib import Path

# The line every stub carries, whichever way it was placed: the header of the generator is not written where the
# stub is appended to the messages `prost-build` wrote, which is how a consumer's build script places it.
STUB_MARKER = "ostrel_sdk::require_runtime(REQUIRED_RUNTIME)"
PYTHON_STUB_MARKER = "_sdk.require_runtime(REQUIRED_RUNTIME)"
PYTHON_REQUIRED_RUNTIME = re.compile(r'^REQUIRED_RUNTIME\b[^=]*=\s*"([^"]*)"', re.MULTILINE)
REQUIRED_RUNTIME = 'pub const REQUIRED_RUNTIME: &str = "'
SKIPPED_DIRECTORIES = {"target", ".git", ".cargo"}
RUN_PLACEHOLDER = "RUN_UNSET"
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
    if "build" in manifest.get("package", {}):
        problems.append("the manifest names a build script of its own: the harness writes the build script")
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
        if STUB_MARKER in text or PYTHON_STUB_MARKER in text:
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


def dependencies_of(dep_info):
    """The files a rustc dep-info lists as what its target was compiled from."""
    for line in dep_info.splitlines():
        head, separator, rest = line.partition(": ")
        if separator and not line.startswith("#"):
            return [part.replace("\\ ", " ") for part in re.split(r"(?<!\\)\s+", rest.strip()) if part]
    return []


def check_compiled(dep_info, root, out_dir, registry_src, package, version):
    root = Path(root)
    # Cargo adds to what rustc read the files the build script asked it to watch: the script itself and the contract.
    allowed = [root / "src", root / "build.rs", root / "contract", Path(out_dir), Path(registry_src)]
    problems = []
    compiled = set()
    for listed in dependencies_of(dep_info):
        path = Path(os.path.normpath(root / listed))
        compiled.add(path)
        if not any(path.is_relative_to(directory) for directory in allowed):
            problems.append(
                f"{listed}: the consumer compiled a file that is neither its own source nor written by its build"
            )
    stub = Path(out_dir) / f"{package}.rs"
    if stub not in compiled:
        problems.append(f"{stub.name}: the consumer did not compile the stub its build wrote into {out_dir}")
    return problems + check_built_stub(out_dir, package, version)


def check_python_stub(stub, version):
    stub = Path(stub)
    if not stub.is_file():
        return [f"{stub.name}: the generator wrote no stub at {stub}"]
    text = stub.read_text()
    if PYTHON_STUB_MARKER not in text:
        return [f"{stub.name}: the file does not carry the mark of protoc-gen-ostrel"]
    found = PYTHON_REQUIRED_RUNTIME.search(text)
    required = found.group(1) if found else None
    if required != f"^{version}":
        return [f"{stub.name}: the stub requires runtime {required}, and the release's generator writes ^{version}"]
    return []


EDITABLE_SHIMS = ("__editable__", "_editable_impl_")
REQUIREMENT_OPTIONS = "an option that changes where packages come from"
VCS_PREFIXES = ("git+", "hg+", "svn+", "bzr+")


def check_requirements(text):
    problems = []
    for raw in text.splitlines():
        line = raw.split(" #")[0].strip()
        if not line or line.startswith("#"):
            continue
        name = re.split(r"[\s=<>!~\[;@]", line, maxsplit=1)[0].lower().replace("_", "-")
        if line.startswith(("-e ", "--editable")):
            problems.append(f"{line}: an editable install; the harness installs ostrel from the staged artefacts")
        elif line.startswith("-"):
            problems.append(f"{line}: {REQUIREMENT_OPTIONS}")
        elif name == "ostrel":
            problems.append(f"{line}: a requirement for ostrel; the harness installs it from the staged artefacts")
        elif line.startswith(VCS_PREFIXES):
            problems.append(f"{line}: a version control requirement")
        elif line.startswith(("/", ".", "file:")):
            problems.append(f"{line}: a path requirement")
    return problems


def check_python_resolution(report, version, artefacts, required):
    """What a consumer's interpreter imported and where its distribution of ostrel came from, read back."""
    problems = []
    roots = (report["prefix"], report["base_prefix"])

    def inside(path):
        return any(Path(path).is_relative_to(root) for root in roots)

    distribution = report["dist"]
    source = distribution["direct_url"]
    if distribution["version"] != version:
        problems.append(f"ostrel {distribution['version']} is installed, and the release is {version}")
    if source is None:
        problems.append("ostrel was not installed from a file of the staged artefacts: its metadata names no source")
    elif source.get("dir_info", {}).get("editable"):
        problems.append("ostrel is an editable install: it is imported from the directory it was installed from")
    elif "dir_info" in source:
        problems.append(f"ostrel was installed from a directory ({source['url']}), not from the staged artefacts")
    elif "vcs_info" in source:
        problems.append(
            f"ostrel was installed from a version control repository ({source['url']}), not from the staged artefacts"
        )
    elif not (source["url"].startswith(f"file://{artefacts}/") and source["url"].endswith(".whl")):
        problems.append(f"ostrel was installed from {source['url']}, not from the staged artefacts in {artefacts}")
    for entry in report["site_packages"]:
        if entry.startswith(EDITABLE_SHIMS):
            problems.append(f"site-packages holds {entry}: an editable install")
    for entry, lines in sorted(report["pth"].items()):
        problems += [
            f"{entry} adds {line} to sys.path" for line in lines if line.strip() and not line.startswith("import")
        ]
    problems += [
        f"sys.path holds {entry}, which is outside the environment of the consumer"
        for entry in report["sys_path"]
        if not inside(entry)
    ]
    for name in required:
        if name not in report["modules"]:
            problems.append(f"the consumer imported no module named {name}")
    problems += [
        f"{name} is imported from {file}, outside the environment of the consumer"
        for name, file in report["modules"].items()
        if not inside(file)
    ]
    return problems


def contract_for_run(source, target, run):
    shutil.copytree(source, target)
    proto = next(Path(target).rglob("*.proto"))
    text = proto.read_text()
    if text.count(RUN_PLACEHOLDER) != 1:
        raise SystemExit(f"consume: the contract names its run {text.count(RUN_PLACEHOLDER)} times, not once")
    proto.write_text(text.replace(RUN_PLACEHOLDER, run))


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
    compiled = commands.add_parser("compiled")
    compiled.add_argument("dep_info")
    compiled.add_argument("--root", required=True)
    compiled.add_argument("--out-dir", required=True)
    compiled.add_argument("--registry-src", required=True)
    compiled.add_argument("--package", required=True)
    compiled.add_argument("--version", required=True)
    requirements = commands.add_parser("requirements")
    requirements.add_argument("path")
    python_stub = commands.add_parser("python-stub")
    python_stub.add_argument("path")
    python_stub.add_argument("--version", required=True)
    resolution = commands.add_parser("python-resolution")
    resolution.add_argument("report")
    resolution.add_argument("--version", required=True)
    resolution.add_argument("--artefacts", required=True)
    resolution.add_argument("--require", required=True)
    commands.add_parser("run-name")
    contract = commands.add_parser("contract")
    contract.add_argument("source")
    contract.add_argument("target")
    contract.add_argument("--run", required=True)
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
    if arguments.command == "run-name":
        print(f"RUN_{secrets.token_hex(8).upper()}")
        return 0
    if arguments.command == "contract":
        contract_for_run(arguments.source, arguments.target, arguments.run)
        return 0
    if arguments.command == "manifest":
        problems = check_manifest(tomllib.loads(Path(arguments.path).read_text()), set(arguments.names.split(",")))
    elif arguments.command == "tree":
        problems = check_source_tree(arguments.directory)
    elif arguments.command == "requirements":
        problems = check_requirements(Path(arguments.path).read_text())
    elif arguments.command == "python-stub":
        problems = check_python_stub(arguments.path, arguments.version)
    elif arguments.command == "python-resolution":
        problems = check_python_resolution(
            json.loads(Path(arguments.report).read_text()),
            arguments.version,
            arguments.artefacts,
            arguments.require.split(","),
        )
    else:
        problems = check_compiled(
            Path(arguments.dep_info).read_text(),
            arguments.root,
            arguments.out_dir,
            arguments.registry_src,
            arguments.package,
            arguments.version,
        )
    for problem in problems:
        print(f"consume: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
