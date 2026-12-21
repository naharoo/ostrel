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
python-resolution <directory of the probe's reports> --version V --artefacts D --commands a,b --require x,y
    What the interpreter of the consumer's environment imported in every command, and where ostrel was installed from,
    read back from inside the process (see python_probe.py): the installed distribution is a wheel of the staged
    artefacts D, nothing editable, every path and every imported module lies in the environment or in the interpreter's
    standard library, symlinks followed, and each required module was imported.
ts-package <package.json> --consumer C --artefacts D
    What a TypeScript consumer's manifest names is third-party: no ostrel package comes from anywhere but a packed
    tarball of the staged artefacts D, no dependency is a directory, a link, a workspace, a repository or a URL, and
    nothing is overridden.
ts-tree <directory>
    The template holds no configuration of a package manager, no lock and no node_modules.
ts-config <tsconfig.json>
    The compiler is not told to read an import from anywhere but what npm installed.
ancestors <directory>
    No node_modules lies above the consumer, where Node resolves from after its own.
ts-install <consumer> --version V --artefacts D --names a,b
    What npm installed (see ts_probe.mjs for what Node loaded): the packages are the ones of the staged tarballs,
    the lock says so and records their integrity, and node_modules holds no symlink.
ts-stub <file> --version V
    The stub the installed generator wrote carries its mark and requires the runtime of the release.
tsc-files <listing> --consumer C --require a,b
    The files the compiler read lie in the consumer, and it read the types of each required package from there.
ts-resolution <directory of the probe's reports> --consumer C --commands a,b --require x,y
    What Node loaded in every command of the consumer, read back from the reports the probe wrote.
java-sources <consumer>
    What Gradle reads of a Java consumer's own tree: its build file names the staged repository, bound exclusively to
    the group of ostrel, beside Maven Central and nothing else, and no composite build, project, file, flat directory,
    substitution or resolution strategy redirects a module; its settings file names the project and nothing else; and
    no properties, init script, buildSrc, catalog, wrapper or jar lies beside them.
java-ancestors <directory>
    No settings file or properties above the consumer, where Gradle looks when the consumer's own is absent.
java-gradle-home <directory>
    The Gradle user home the build ran with holds no init script and no properties of its own, and no unpacked
    distribution in it holds an init script.
gradle-distribution-name|url|store <gradle-wrapper.properties>
    Prints the file the wrapper's distributionUrl ends with, which names the version of Gradle it asks for; the URL;
    and the directory, under a Gradle user home, where the wrapper looks for the zip before it downloads one.
gradle-distribution <zip> --properties <gradle-wrapper.properties>
    The zip is the bytes the wrapper pins with distributionSha256Sum.
java-stub <directory> --version V
    The stubs the generator wrote carry its mark and require the runtime of the release.
java-resolution <directory of the probe's reports> --consumer C --staged S --version V --gradle-home H --commands a,b
    --require x,y
    Where the JVM of every command of the consumer loaded its classes from, read back from the reports the agent of
    java_probe wrote from inside it: every class of ostrel from the jar of the staged repository S, whose bytes are
    those of its checksum, every other class path entry and location one the build resolved, and nothing set in the
    environment of the JVM.
Prints each problem on standard error and exits 1; sends nothing anywhere.
"""

import argparse
import base64
import hashlib
import json
import os
import re
import secrets
import shutil
import sys
import tomllib
from pathlib import Path
from urllib.parse import unquote, urlparse
from urllib.request import url2pathname

# The line every stub carries, whichever way it was placed: the header of the generator is not written where the
# stub is appended to the messages `prost-build` wrote, which is how a consumer's build script places it.
STUB_MARKER = "ostrel_sdk::require_runtime(REQUIRED_RUNTIME)"
PYTHON_STUB_MARKER = "_sdk.require_runtime(REQUIRED_RUNTIME)"
TS_STUB_MARKER = "sdk.requireRuntime(REQUIRED_RUNTIME)"
PYTHON_REQUIRED_RUNTIME = re.compile(r'^REQUIRED_RUNTIME\b[^=]*=\s*"([^"]*)"', re.MULTILINE)
TS_REQUIRED_RUNTIME = re.compile(r'^export const REQUIRED_RUNTIME\b[^=]*=\s*"([^"]*)"', re.MULTILINE)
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
        if any(marker in text for marker in (STUB_MARKER, PYTHON_STUB_MARKER, TS_STUB_MARKER, JAVA_STUB_MARKER)):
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
DIRECT_REFERENCE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*\s*(\[[^\]]*\])?\s*@")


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
        elif DIRECT_REFERENCE.match(line):
            problems.append(f"{line}: a direct reference, which names where the package comes from")
    return problems


def _real(path):
    return Path(os.path.realpath(path))


def _file_url_path(url):
    """The path a `file://` URL names, as pip writes it: percent-encoded, and without a `..`."""
    parsed = urlparse(url)
    return url2pathname(parsed.path) if parsed.scheme == "file" and parsed.netloc in ("", "localhost") else None


def check_python_resolution(report, version, artefacts, required):
    """What a consumer's interpreter imported and where its distribution of ostrel came from, read back.

    A path of the environment is judged by where it leads, symlinks followed and `..` resolved, on both sides of every
    comparison. The interpreter's own standard library is trusted as it is installed (a system may link a file of it
    elsewhere) and judged by its path with `..` collapsed: it is not the consumer's to write, and the tree of the
    interpreter beside it is not part of it.
    """
    problems = []
    prefix = _real(report["prefix"])
    library = [Path(os.path.normpath(path)) for path in report["standard_library"]]

    def inside(path):
        if _real(path).is_relative_to(prefix):
            return True
        return any(Path(os.path.normpath(path)).is_relative_to(root) for root in library)

    def from_the_artefacts(url):
        path = _file_url_path(url)
        return path is not None and path.endswith(".whl") and _real(path).is_relative_to(_real(artefacts))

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
    elif not from_the_artefacts(source["url"]):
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


def read_python_reports(directory):
    return [json.loads(path.read_text()) for path in sorted(Path(directory).glob("*.json"))]


def check_python_reports(reports, commands, version, artefacts, required):
    """What the interpreter of each command of a Python consumer imported, as the probe saw it from inside it."""
    problems = []
    for command in commands:
        ran = [report for report in reports if report["command"] == command]
        if not ran:
            problems.append(f"{command}: no report for the command: the probe saw no run of it")
        for report in ran:
            problems += [
                f"{command}: {problem}"
                for problem in check_python_resolution(report, version, artefacts, required)
            ]
    return problems


TS_DEPENDENCY_TABLES = ("dependencies", "devDependencies", "optionalDependencies", "peerDependencies")
TS_REDIRECTS = ("overrides", "resolutions", "pnpm")
TS_REPOSITORY_SPECS = ("git+", "git:", "git@", "github:", "gitlab:", "bitbucket:", "gist:", "http:", "https:", "ssh:")
TS_OSTREL_PACKAGES = re.compile(r"@naharoo/ostrel-")
TS_MANAGER_CONFIGURATION = "a configuration of a package manager can move where packages come from"
TS_UNWRITTEN_LOCK = "a lock the harness did not write can pin any package to any source"
TS_PACKAGE_MANAGER_FILES = {
    ".npmrc": TS_MANAGER_CONFIGURATION,
    ".yarnrc": TS_MANAGER_CONFIGURATION,
    ".yarnrc.yml": TS_MANAGER_CONFIGURATION,
    ".pnpmfile.cjs": TS_MANAGER_CONFIGURATION,
    "pnpm-workspace.yaml": TS_MANAGER_CONFIGURATION,
    ".pnp.cjs": TS_MANAGER_CONFIGURATION,
    ".pnp.loader.mjs": TS_MANAGER_CONFIGURATION,
    "package-lock.json": TS_UNWRITTEN_LOCK,
    "npm-shrinkwrap.json": TS_UNWRITTEN_LOCK,
    "yarn.lock": TS_UNWRITTEN_LOCK,
    "pnpm-lock.yaml": TS_UNWRITTEN_LOCK,
    "node_modules": "the harness installs it; a template that brings one brings what it holds, symlinks included",
}
TS_TSCONFIG_ROUTES = ("paths", "baseUrl", "rootDirs", "typeRoots")
TS_OUTSIDE = "which is outside the consumer's node_modules and its own build"


def staged_tarball(name, version):
    return f"{name.removeprefix('@').replace('/', '-')}-{version}.tgz"


def check_ts_package(package, consumer, artefacts):
    problems = []
    artefacts = Path(os.path.normpath(artefacts))
    for table in TS_DEPENDENCY_TABLES:
        for name, spec in package.get(table, {}).items():
            if spec.startswith("link:"):
                problems.append(f"{name}: {spec}: a link: dependency, which resolves to the directory it names")
            elif spec.startswith("workspace:"):
                problems.append(f"{name}: {spec}: the workspace: protocol, which resolves to a workspace of the repository")
            elif spec.startswith("file:"):
                tarball = Path(os.path.normpath(Path(consumer) / spec.removeprefix("file:")))
                if not spec.endswith((".tgz", ".tar.gz")):
                    problems.append(
                        f"{name}: {spec}: a directory, which npm links into node_modules; only a packed tarball "
                        "of the staged artefacts may be a file: dependency"
                    )
                elif not tarball.is_relative_to(artefacts):
                    problems.append(f"{name}: {spec}: a tarball that is not in the staged artefacts {artefacts}")
            elif spec.startswith(TS_REPOSITORY_SPECS):
                problems.append(f"{name}: {spec}: a dependency from a repository or a URL, not from the staged artefacts")
            elif spec.startswith(("/", ".", "~")):
                problems.append(
                    f"{name}: {spec}: a path, which npm links or copies from where it lies and not from the staged artefacts"
                )
            elif "/" in spec and not spec.startswith("npm:"):
                problems.append(
                    f"{name}: {spec}: a repository shorthand, which npm fetches from a repository and not from the staged artefacts"
                )
            elif spec.startswith("npm:") and TS_OSTREL_PACKAGES.search(spec):
                problems.append(f"{name}: {spec}: an alias of an ostrel package, which comes from the staged artefacts")
            elif TS_OSTREL_PACKAGES.match(name):
                problems.append(
                    f"{name}: {spec}: ostrel packages come from the tarballs of the staged artefacts, "
                    "which the harness installs"
                )
    for section in TS_REDIRECTS:
        if section in package:
            problems.append(
                f"{section}: the manifest redirects packages, and a redirect can send an ostrel package anywhere"
            )
    if "workspaces" in package:
        problems.append("workspaces: the manifest is a workspace of the repository's layout, not a consumer")
    return problems


def check_ts_tree(directory):
    problems = []
    directory = Path(directory)
    for path in sorted(directory.rglob("*")):
        relative = path.relative_to(directory)
        if "node_modules" in relative.parts[:-1] or path.name not in TS_PACKAGE_MANAGER_FILES:
            continue
        problems.append(f"{relative}: {TS_PACKAGE_MANAGER_FILES[path.name]}")
    return problems


def check_tsconfig(config):
    problems = []
    options = config.get("compilerOptions", {})
    for option in TS_TSCONFIG_ROUTES:
        if option in options:
            problems.append(
                f"tsconfig.json: compilerOptions.{option} maps an import to a path of the repository's source, "
                "not to what npm installed"
            )
    for key in ("extends", "references"):
        if key in config:
            problems.append(
                f"tsconfig.json: {key} brings the settings of another file, which can map an import to the repository"
            )
    return problems


def check_ancestors(directory):
    return [
        f"{parent / 'node_modules'}: a node_modules above the consumer, which Node resolves from after its own"
        for parent in Path(directory).parents
        if (parent / "node_modules").exists()
    ]


def integrity_of(path):
    return "sha512-" + base64.b64encode(hashlib.sha512(Path(path).read_bytes()).digest()).decode()


def installed_symlinks(modules):
    """Every entry of node_modules, scoped ones included, that is a symlink; the tools' own `.bin` is not one."""
    for entry in sorted(modules.iterdir()) if modules.is_dir() else []:
        scoped = sorted(entry.iterdir()) if entry.name.startswith("@") and not entry.is_symlink() else [entry]
        for found in scoped:
            if found.name != ".bin" and found.is_symlink():
                yield found


def check_ts_install(consumer, artefacts, version, names):
    problems = []
    consumer = Path(consumer)
    modules = consumer / "node_modules"
    lock_path = consumer / "package-lock.json"
    packages = json.loads(lock_path.read_text())["packages"] if lock_path.is_file() else {}
    for found in installed_symlinks(modules):
        problems.append(
            f"node_modules/{found.relative_to(modules)} is a symlink to {os.path.realpath(found)}, "
            "not a copy of a staged tarball"
        )
    for key, entry in sorted(packages.items()):
        if entry.get("link"):
            problems.append(f"{key}: the lock links it to {entry.get('resolved')}")
    for name in names:
        manifest = modules / name / "package.json"
        if not manifest.is_file():
            problems.append(f"{name} is not installed in node_modules")
            continue
        installed = json.loads(manifest.read_text())["version"]
        if installed != version:
            problems.append(f"{name} {installed} is installed, and the release is {version}")
        recorded = packages.get(f"node_modules/{name}")
        if recorded is None:
            problems.append(f"{name}: the lock records no source for it")
            continue
        tarball = Path(os.path.normpath(Path(artefacts) / staged_tarball(name, version)))
        resolved = recorded.get("resolved", "")
        located = Path(os.path.normpath(consumer / resolved.removeprefix("file:"))) if resolved.startswith("file:") else None
        if located != tarball:
            problems.append(f"{name}: the lock records {resolved}, not a tarball of the staged artefacts")
        elif recorded.get("integrity") != integrity_of(tarball):
            problems.append(
                f"{name}: the lock records the integrity {recorded.get('integrity')}, "
                f"and the staged tarball's is {integrity_of(tarball)}"
            )
    return problems


def check_ts_stub(stub, version):
    stub = Path(stub)
    if not stub.is_file():
        return [f"{stub.name}: the generator wrote no stub at {stub}"]
    text = stub.read_text()
    if TS_STUB_MARKER not in text:
        return [f"{stub.name}: the file does not carry the mark of protoc-gen-ostrel"]
    found = TS_REQUIRED_RUNTIME.search(text)
    required = found.group(1) if found else None
    if required != f"^{version}":
        return [f"{stub.name}: the stub requires runtime {required}, and the release's generator writes ^{version}"]
    return []


def check_tsc_files(listing, consumer, packages):
    problems = []
    consumer = Path(os.path.realpath(consumer))
    read = [Path(os.path.realpath(line)) for line in listing.splitlines() if line.startswith("/")]
    for path in read:
        if not path.is_relative_to(consumer):
            problems.append(f"tsc compiled {path}, which is outside the consumer")
    for name in packages:
        if not any(path.is_relative_to(consumer / "node_modules" / name) for path in read):
            problems.append(f"tsc read no types of {name} from the consumer's node_modules")
    return problems


def read_ts_reports(directory):
    reports = []
    for path in sorted(Path(directory).glob("*.json")):
        report = json.loads(path.read_text())
        report["resolved"], report["loaded"] = [], []
        hooks = path.with_suffix(".hooks.jsonl")
        for line in hooks.read_text().splitlines() if hooks.is_file() else []:
            record = json.loads(line)
            if "resolved" in record:
                report["resolved"].append(record["resolved"])
            if "loaded" in record:
                report["loaded"].append(record["loaded"])
        reports.append(report)
    return reports


def check_ts_resolution(reports, consumer, commands, required):
    """What Node loaded in each command of a TypeScript consumer, as the probe saw it from inside the process."""
    problems = []
    consumer = Path(os.path.realpath(consumer))
    allowed = (consumer / "node_modules", consumer / "dist")
    for command in commands:
        ran = [report for report in reports if report["command"] == command]
        if not ran:
            problems.append(f"no report for the command {command}: the probe saw no run of it")
        for report in ran:
            for variable, value in (("NODE_PATH", report["node_path"]), ("NODE_OPTIONS", report["node_options"])):
                if value:
                    problems.append(f"{command}: {variable} was {value} in the consumer's process")
            urls = [entry["url"] for entry in report["resolved"]] + report["loaded"] + report["cache"]
            files = []
            for url in dict.fromkeys(urls):
                if url.startswith("node:"):
                    continue
                if url.startswith("file://"):
                    path = Path(os.path.realpath(unquote(url.removeprefix("file://"))))
                elif url.startswith("/"):
                    path = Path(os.path.realpath(url))
                else:
                    problems.append(f"{command}: loaded {url}, which is not a file of the consumer")
                    continue
                files.append(path)
                if not any(path.is_relative_to(directory) for directory in allowed):
                    problems.append(f"{command}: loaded {path}, {TS_OUTSIDE}")
            for name in required:
                if not any(path.is_relative_to(consumer / name) for path in files):
                    problems.append(f"{command}: the consumer loaded nothing from {name}")
    return problems


# java

JAVA_STUB_MARKER = "Generated by protoc-gen-ostrel"
JAVA_REQUIRED_RUNTIME = re.compile(r'REQUIRED_RUNTIME\s*=\s*"([^"]*)"')
JAVA_GROUP = "io.github.naharoo"
JAVA_ARTEFACTS = ("ostrel-sdk", "ostrel-testkit")
JAVA_ENVIRONMENT = ("CLASSPATH", "JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS", "JDK_JAVA_OPTIONS", "GRADLE_OPTS")
JAVA_INIT_SCRIPT = "an init script changes every build that reads it"
JAVA_TREE_FILES = {
    "gradle.properties": "properties of the build can move where modules come from and how the JVM starts",
    "init.gradle": JAVA_INIT_SCRIPT,
    "init.gradle.kts": JAVA_INIT_SCRIPT,
    "libs.versions.toml": "a catalog of the consumer's own, which can name any module",
    "gradle-wrapper.properties": "a wrapper of the consumer's own, which downloads any Gradle",
    "gradle-wrapper.jar": "a wrapper of the consumer's own, which downloads any Gradle",
}
JAVA_BUILD_ROUTES = (
    (re.compile(r"\bmavenLocal\s*\("), "mavenLocal(): the Maven repository of the machine, which a build can find an ostrel module in"),
    (re.compile(r"\bflatDir\b"), "flatDir, a directory of jars that answers for any module name"),
    (
        re.compile(r"\b(files|fileTree|fileCollection)\s*\(|\.jar\b"),
        "a file dependency, which names a jar by its path and not by the module the release published",
    ),
    (re.compile(r"\bproject\s*\(\s*\":"), "a project dependency, which resolves to a project of a build and not to the staged module"),
    (re.compile(r"\bdependencySubstitution\b|\bsubstitute\s*\("), "dependency substitution, which redirects a module to anything"),
    (
        re.compile(r"\bresolutionStrategy\b|\beachDependency\b|\bforce\s*\("),
        "a resolution strategy, which forces or redirects a module",
    ),
    (re.compile(r"\b(includeBuild|includeFlat)\b"), "a composite build, which substitutes a project of the repository for the module the release published"),
    (re.compile(r"\b(ivy|google|gradlePluginPortal|jcenter)\s*[({]"), "a repository other than the staged one and Maven Central"),
)
JAVA_STAGED_REPOSITORY = re.compile(r"exclusiveContent\s*\{.*?\$stagedRepository.*?includeGroup\(\"io\.github\.naharoo\"\)", re.DOTALL)
JAVA_MAVEN_REPOSITORIES = re.compile(r"\bmaven\s*[({]")


def _without_comments(text):
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.DOTALL)
    return "\n".join(re.sub(r"(^|\s)//.*$", "", line) for line in text.splitlines())


def check_java_build(text):
    problems = []
    text = _without_comments(text)
    for pattern, message in JAVA_BUILD_ROUTES:
        if pattern.search(text):
            problems.append(f"build.gradle.kts: {message}")
    if not JAVA_STAGED_REPOSITORY.search(text):
        problems.append(
            "build.gradle.kts: the staged repository is not bound exclusively to io.github.naharoo, so another "
            "repository can answer for an ostrel module"
        )
    if len(JAVA_MAVEN_REPOSITORIES.findall(text)) > 1:
        problems.append("build.gradle.kts: a repository other than the staged one and Maven Central")
    return problems


def check_java_settings(text):
    problems = []
    text = _without_comments(text)
    if re.search(r"\b(includeBuild|includeFlat)\b", text):
        problems.append(
            "settings.gradle.kts: a composite build, which substitutes a project of the repository for the module the "
            "release published"
        )
    lines = [line.strip() for line in text.splitlines() if line.strip()]
    extra = [line for line in lines if re.fullmatch(r'rootProject\.name\s*=\s*"[^"]*"', line) is None]
    if extra:
        problems.append(f"settings.gradle.kts: holds more than the name of the project: {extra[0]}")
    return problems


def check_java_sources(directory):
    """The consumer's build files and the files beside them that Gradle reads, before anything is built."""
    problems = []
    directory = Path(directory)
    for path in sorted(directory.rglob("*")):
        relative = path.relative_to(directory)
        if "build" in relative.parts[:1] or ".gradle" in relative.parts:
            continue
        if path.is_dir():
            if path.name == "buildSrc":
                problems.append(f"{relative}: a build of its own that runs before the consumer's and can change it")
            continue
        if relative.parts[0] == "init.d":
            problems.append(f"{relative}: {JAVA_INIT_SCRIPT}")
        elif path.name in JAVA_TREE_FILES:
            problems.append(f"{relative}: {JAVA_TREE_FILES[path.name]}")
        elif path.suffix == ".jar":
            problems.append(f"{relative}: a jar in the consumer's own tree, which can carry ostrel classes under their own names")
    for name, check in (("build.gradle.kts", check_java_build), ("settings.gradle.kts", check_java_settings)):
        if (directory / name).is_file():
            problems += check((directory / name).read_text())
        else:
            problems.append(f"{name}: the consumer has none")
    return problems


def check_java_ancestors(directory):
    problems = []
    for parent in Path(directory).parents:
        for name in ("settings.gradle.kts", "settings.gradle"):
            if (parent / name).exists():
                problems.append(
                    f"{parent / name}: a {name} above the consumer, which Gradle reads when the consumer's own is absent"
                )
        if (parent / "gradle.properties").exists():
            problems.append(
                f"{parent / 'gradle.properties'}: a gradle.properties above the consumer, which a build that has no "
                "settings file of its own reads"
            )
    return problems


def check_java_gradle_home(directory):
    problems = []
    directory = Path(directory)
    for path in sorted((directory / "init.d").rglob("*")) if (directory / "init.d").is_dir() else []:
        if path.is_file():
            problems.append(f"{path.relative_to(directory)}: an init script in the Gradle user home changes every build that reads it")
    for name in ("init.gradle", "init.gradle.kts"):
        if (directory / name).exists():
            problems.append(f"{name}: an init script in the Gradle user home changes every build that reads it")
    if (directory / "gradle.properties").exists():
        problems.append("gradle.properties: properties in the Gradle user home change every build that reads them")
    for path in sorted(directory.glob("wrapper/dists/*/*/*/init.d/**/*")):
        if path.is_file() and path.name != "readme.txt":
            problems.append(
                f"{path.relative_to(directory)}: an init script in the Gradle distribution changes every build "
                "that runs it"
            )
    return problems


def wrapper_properties(text):
    """The properties of gradle-wrapper.properties, with the escapes of a Java properties file read."""
    found = {}
    for line in text.splitlines():
        if line.strip() and not line.lstrip().startswith("#") and "=" in line:
            key, value = line.split("=", 1)
            found[key.strip()] = re.sub(r"\\(.)", r"\1", value.strip())
    return found


def gradle_distribution_url(properties):
    url = wrapper_properties(properties).get("distributionUrl")
    if not url or not url.endswith(".zip"):
        raise ValueError("the wrapper names no distributionUrl that ends in .zip")
    return url


def gradle_distribution_name(properties):
    """The file the distribution URL of the wrapper ends with, which names the version it asks for."""
    return gradle_distribution_url(properties).rsplit("/", 1)[1]


def gradle_distribution_store(properties):
    """Where, under a Gradle user home, the wrapper looks for the zip of its distribution before it downloads one: the
    name of the file and the base-36 digit string of the MD5 of the URL, as the wrapper computes it."""
    url = gradle_distribution_url(properties)
    number = int.from_bytes(hashlib.md5(url.encode()).digest(), "big")
    digits = ""
    while number:
        number, rest = divmod(number, 36)
        digits = "0123456789abcdefghijklmnopqrstuvwxyz"[rest] + digits
    return f"wrapper/dists/{gradle_distribution_name(properties).removesuffix('.zip')}/{digits}"


def check_java_gradle_distribution(zip_path, properties):
    """A cached distribution is the bytes the wrapper pins, and nothing else."""
    zip_path = Path(zip_path)
    pinned = wrapper_properties(properties).get("distributionSha256Sum")
    if pinned is None:
        return ["the wrapper pins no distributionSha256Sum: a cached distribution cannot be told from another"]
    if not zip_path.is_file():
        return [f"{zip_path}: no such distribution"]
    actual = sha256_of(zip_path)
    if actual != pinned.lower():
        return [f"{zip_path.name}: the sha256 of the distribution is {actual}, and the wrapper pins {pinned}"]
    return []


def check_java_stub(directory, version):
    directory = Path(directory)
    stubs = sorted(directory.rglob("*Descriptor.java")) + sorted(directory.rglob("Words.java"))
    if not stubs:
        return [f"{directory}: the generator wrote no stub of the contract there"]
    problems = []
    for stub in stubs:
        text = stub.read_text()
        if JAVA_STUB_MARKER not in text:
            problems.append(f"{stub.name}: the file does not carry the mark of protoc-gen-ostrel")
        elif stub.name.endswith("Descriptor.java"):
            found = JAVA_REQUIRED_RUNTIME.search(text)
            required = found.group(1) if found else None
            if required != f"^{version}":
                problems.append(
                    f"{stub.name}: the stub requires runtime {required}, and the release's generator writes ^{version}"
                )
    return problems


def sha256_of(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def read_java_reports(directory):
    return [json.loads(path.read_text()) for path in sorted(Path(directory).glob("*.json"))]


def check_java_resolution(reports, consumer, staged, version, gradle_home, commands, required):
    """Where the JVM of each command of a Java consumer loaded its classes from, as the agent saw it from inside."""
    problems = []
    consumer = Path(os.path.realpath(consumer))
    staged = Path(os.path.realpath(staged))
    cache = Path(os.path.realpath(gradle_home)) / "caches" / "modules-2" / "files-2.1"
    jars = {
        artefact: staged / JAVA_GROUP.replace(".", "/") / artefact / version / f"{artefact}-{version}.jar"
        for artefact in JAVA_ARTEFACTS
    }
    built = (consumer / "build" / "classes", consumer / "build" / "resources")

    def resolved(path):
        if str(path).startswith("jrt:/"):
            return True
        path = Path(os.path.realpath(path))
        if path in jars.values() or any(path.is_relative_to(directory) for directory in built):
            return True
        return path.is_relative_to(cache) and not path.relative_to(cache).parts[0] == JAVA_GROUP

    for command in commands:
        ran = [report for report in reports if report["command"] == command]
        if not ran:
            problems.append(f"no report for the command {command}: the probe saw no run of it")
        for report in ran:
            for variable, value in report["environment"].items():
                if value:
                    problems.append(f"{command}: {variable} was {value} in the consumer's process")
            if report["module_path"]:
                problems.append(
                    f"{command}: the module path was {report['module_path']}, which adds code the class path does not name"
                )
            if report["jnu_encoding"].upper().replace("-", "") != "UTF8":
                problems.append(f"{command}: the JVM decoded its arguments as {report['jnu_encoding']}, not UTF-8")
            for entry in filter(None, report["class_path"].split(os.pathsep)):
                if not resolved(entry):
                    problems.append(
                        f"{command}: the class path holds {entry}, which is not what the build resolved from the "
                        "staged repository or Maven Central"
                    )
            for location in report["locations"]:
                if not resolved(location):
                    problems.append(f"{command}: classes were loaded from {location}, which is not what the build resolved")
            for location in report["unnamed"]:
                if not resolved(location):
                    problems.append(
                        f"{command}: a class with no name was defined from {location}, which is not what the build resolved"
                    )
            loaded_from = set()
            for name, locations in report["classes"].items():
                for location in locations:
                    real = Path(os.path.realpath(location))
                    if name.startswith("consumer."):
                        if not any(real.is_relative_to(directory) for directory in built):
                            problems.append(
                                f"{command}: {name} was loaded from {location}, not from the consumer's own build"
                            )
                    elif real in jars.values():
                        loaded_from.add(real)
                    else:
                        problems.append(
                            f"{command}: {name} was loaded from {location}, and only the jar of the staged repository carries ostrel"
                        )
            for jar in sorted(loaded_from):
                checksum = Path(f"{jar}.sha256")
                if not checksum.is_file() or checksum.read_text().strip() != sha256_of(jar):
                    problems.append(
                        f"{command}: {jar}: the jar that was loaded is not the one its checksum names, "
                        "the sha256 of the release's bytes"
                    )
            for artefact in required:
                if jars[artefact] not in loaded_from:
                    problems.append(f"{command}: the consumer loaded nothing from {artefact}")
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
    resolution.add_argument("reports")
    resolution.add_argument("--version", required=True)
    resolution.add_argument("--artefacts", required=True)
    resolution.add_argument("--commands", required=True)
    resolution.add_argument("--require", required=True)
    ts_package = commands.add_parser("ts-package")
    ts_package.add_argument("path")
    ts_package.add_argument("--consumer", required=True)
    ts_package.add_argument("--artefacts", required=True)
    ts_tree = commands.add_parser("ts-tree")
    ts_tree.add_argument("directory")
    ts_config = commands.add_parser("ts-config")
    ts_config.add_argument("path")
    ancestors = commands.add_parser("ancestors")
    ancestors.add_argument("directory")
    ts_install = commands.add_parser("ts-install")
    ts_install.add_argument("consumer")
    ts_install.add_argument("--version", required=True)
    ts_install.add_argument("--artefacts", required=True)
    ts_install.add_argument("--names", required=True)
    ts_stub = commands.add_parser("ts-stub")
    ts_stub.add_argument("path")
    ts_stub.add_argument("--version", required=True)
    tsc_files = commands.add_parser("tsc-files")
    tsc_files.add_argument("listing")
    tsc_files.add_argument("--consumer", required=True)
    tsc_files.add_argument("--require", required=True)
    ts_resolution = commands.add_parser("ts-resolution")
    ts_resolution.add_argument("reports")
    ts_resolution.add_argument("--consumer", required=True)
    ts_resolution.add_argument("--commands", required=True)
    ts_resolution.add_argument("--require", required=True)
    java_sources = commands.add_parser("java-sources")
    java_sources.add_argument("directory")
    java_ancestors = commands.add_parser("java-ancestors")
    java_ancestors.add_argument("directory")
    java_gradle_home = commands.add_parser("java-gradle-home")
    java_gradle_home.add_argument("directory")
    java_stub = commands.add_parser("java-stub")
    java_stub.add_argument("directory")
    java_stub.add_argument("--version", required=True)
    java_resolution = commands.add_parser("java-resolution")
    java_resolution.add_argument("reports")
    java_resolution.add_argument("--consumer", required=True)
    java_resolution.add_argument("--staged", required=True)
    java_resolution.add_argument("--version", required=True)
    java_resolution.add_argument("--gradle-home", required=True)
    java_resolution.add_argument("--commands", required=True)
    java_resolution.add_argument("--require", required=True)
    distribution_name = commands.add_parser("gradle-distribution-name")
    distribution_name.add_argument("properties")
    distribution_url = commands.add_parser("gradle-distribution-url")
    distribution_url.add_argument("properties")
    distribution_store = commands.add_parser("gradle-distribution-store")
    distribution_store.add_argument("properties")
    distribution = commands.add_parser("gradle-distribution")
    distribution.add_argument("zip")
    distribution.add_argument("--properties", required=True)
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
    if arguments.command in ("gradle-distribution-name", "gradle-distribution-url", "gradle-distribution-store"):
        read = {
            "gradle-distribution-name": gradle_distribution_name,
            "gradle-distribution-url": gradle_distribution_url,
            "gradle-distribution-store": gradle_distribution_store,
        }[arguments.command]
        try:
            print(read(Path(arguments.properties).read_text()))
        except ValueError as refused:
            print(f"consume: {arguments.properties}: {refused}", file=sys.stderr)
            return 1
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
        problems = check_python_reports(
            read_python_reports(arguments.reports),
            arguments.commands.split(","),
            arguments.version,
            arguments.artefacts,
            arguments.require.split(","),
        )
    elif arguments.command == "ts-package":
        problems = check_ts_package(
            json.loads(Path(arguments.path).read_text()), arguments.consumer, arguments.artefacts
        )
    elif arguments.command == "ts-tree":
        problems = check_ts_tree(arguments.directory)
    elif arguments.command == "ts-config":
        problems = check_tsconfig(json.loads(Path(arguments.path).read_text()))
    elif arguments.command == "ancestors":
        problems = check_ancestors(arguments.directory)
    elif arguments.command == "ts-install":
        problems = check_ts_install(
            arguments.consumer, arguments.artefacts, arguments.version, arguments.names.split(",")
        )
    elif arguments.command == "ts-stub":
        problems = check_ts_stub(arguments.path, arguments.version)
    elif arguments.command == "tsc-files":
        problems = check_tsc_files(
            Path(arguments.listing).read_text(), arguments.consumer, arguments.require.split(",")
        )
    elif arguments.command == "ts-resolution":
        problems = check_ts_resolution(
            read_ts_reports(arguments.reports),
            arguments.consumer,
            arguments.commands.split(","),
            arguments.require.split(","),
        )
    elif arguments.command == "java-sources":
        problems = check_java_sources(arguments.directory)
    elif arguments.command == "java-ancestors":
        problems = check_java_ancestors(arguments.directory)
    elif arguments.command == "java-gradle-home":
        problems = check_java_gradle_home(arguments.directory)
    elif arguments.command == "gradle-distribution":
        problems = check_java_gradle_distribution(arguments.zip, Path(arguments.properties).read_text())
    elif arguments.command == "java-stub":
        problems = check_java_stub(arguments.directory, arguments.version)
    elif arguments.command == "java-resolution":
        problems = check_java_resolution(
            read_java_reports(arguments.reports),
            arguments.consumer,
            arguments.staged,
            arguments.version,
            arguments.gradle_home,
            arguments.commands.split(","),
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
