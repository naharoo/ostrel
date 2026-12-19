"""Checks the artefacts a release would publish, once built and before anything is sent anywhere.

A dry run that only shows a build command exited 0 proves little, so each check opens the artefact itself and
compares what is in it with what the release promises: its name, its version (the version of the workspace), its
licence, the files it carries and the ones it must never carry. Each check returns the problems it found, one
line each and in a fixed order; an empty list is an artefact that is right.

Usage: artefacts.py <crates|npm|maven|python|image> <directory> --version <version> [--names a,b] [--group g]
       [--revision sha]
"""

import argparse
import email.parser
import hashlib
import re
import sys
import tarfile
import tomllib
import json
import zipfile
import xml.etree.ElementTree as ElementTree
from pathlib import Path

REPOSITORY = "https://github.com/naharoo/ostrel"
LICENCE = "Apache-2.0"
SEMVER = re.compile(r"^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$")
ARMOURED_SIGNATURE = b"-----BEGIN PGP SIGNATURE-----"
CHECKSUMS = ("md5", "sha1", "sha256", "sha512")
MANDATORY_CHECKSUMS = ("md5", "sha1")


def check_version(version):
    if SEMVER.match(version):
        return []
    return [f"version: {version} is not a semantic version"]


def _forbidden(path, prefixes=(), names=(), suffixes=(), contains=()):
    return (
        any(path == prefix.rstrip("/") or path.startswith(prefix) for prefix in prefixes)
        or path in names
        or any(path.endswith(suffix) for suffix in suffixes)
        or any(part in path for part in contains)
    )


def _listing_problems(label, members, required, forbidden):
    problems = [f"{label}: {name} is not in the package" for name in required if name not in members]
    problems += [
        f"{label}: {name} must not be in the package"
        for name in sorted(members)
        if forbidden(name)
    ]
    return problems


def _expect(label, source, field, actual, expected):
    if actual == expected:
        return []
    return [f"{label}: {source} says {field} {actual}, not {expected}"]


# crates


CRATE_FORBIDDEN = dict(
    prefixes=("tests/", "target/", ".brief/", ".git/", "examples/", "proto/ostrel/internal/"),
    names=(".env",),
    suffixes=(".pem", ".key", "records.proto", "field-numbers.lock"),
)
GATEWAY_PROTOS = ("proto/ostrel/options.proto", "proto/ostrel/gateway/v1/gateway.proto")


def check_crates(directory, version, names):
    directory = Path(directory)
    expected = {f"{name}-{version}.crate": name for name in names}
    problems = [
        f"crates: {file} is missing"
        for file in expected
        if not (directory / file).is_file()
    ]
    present = sorted(path.name for path in directory.glob("*.crate"))
    problems += [
        f"crates: {file} is not one of the crates to publish"
        for file in present
        if file not in expected
    ]
    for file, name in expected.items():
        if (directory / file).is_file():
            problems += _check_crate(directory / file, name, version, set(names))
    return problems


def _check_crate(path, name, version, published):
    label = path.name
    try:
        archive = tarfile.open(path, "r:gz")
    except (tarfile.TarError, OSError):
        return [f"{label}: cannot be read as a gzip archive"]
    with archive:
        root = f"{name}-{version}/"
        members = {}
        for member in archive.getmembers():
            if member.name.startswith(root):
                members[member.name[len(root):]] = member
        problems = []
        required = ["Cargo.toml", "LICENSE", "README.md", "src/lib.rs"]
        if name == "ostrel-gateway-proto":
            required += list(GATEWAY_PROTOS)
        problems += _listing_problems(
            label,
            members,
            required,
            lambda member: _forbidden(member, **CRATE_FORBIDDEN),
        )
        for proto in GATEWAY_PROTOS if name == "ostrel-gateway-proto" else ():
            if proto in members and not members[proto].isreg():
                problems.append(f"{label}: {proto} is a link, not a file of the package")
        if "Cargo.toml" not in members or not members["Cargo.toml"].isreg():
            return problems
        manifest = tomllib.loads(archive.extractfile(members["Cargo.toml"]).read().decode())
    return _manifest_problems(label, manifest, name, version, published) + problems


def _manifest_problems(label, manifest, name, version, published):
    package = manifest.get("package", {})
    problems = []
    problems += _expect(label, "Cargo.toml", "version", package.get("version"), version)
    problems += _expect(label, "Cargo.toml", "license", package.get("license"), LICENCE)
    if not package.get("description"):
        problems.append(f"{label}: Cargo.toml has no description")
    problems += _expect(label, "Cargo.toml", "repository", package.get("repository"), REPOSITORY)
    problems += _expect(label, "Cargo.toml", "readme", package.get("readme"), "README.md")
    for section in ("dependencies", "build-dependencies"):
        for dependency, spec in sorted(manifest.get(section, {}).items()):
            if not dependency.startswith("ostrel-"):
                continue
            spec = spec if isinstance(spec, dict) else {"version": spec}
            if dependency not in published:
                problems.append(
                    f"{label}: depends on {dependency}, which is not one of the crates to publish"
                )
                continue
            if "path" in spec:
                problems.append(f"{label}: dependency {dependency} names a path")
            requirement = spec.get("version", "")
            if not _takes(requirement, version):
                problems.append(
                    f"{label}: depends on {dependency} {requirement.lstrip('^=')}, "
                    f"which does not take version {version}"
                )
    return problems


def _takes(requirement, version):
    """True when a caret or exact requirement of a 0.x or later version takes exactly this version."""
    base = requirement.lstrip("^=~ ")
    if not SEMVER.match(base):
        return False
    wanted, actual = _numbers(base), _numbers(version)
    if wanted == actual:
        return True
    if requirement.startswith("="):
        return False
    if wanted[0] != actual[0]:
        return False
    if wanted[0] == 0:
        return wanted[1] == actual[1] and (wanted[1] != 0 or wanted[2] == actual[2]) and actual >= wanted
    return actual >= wanted


def _numbers(version):
    return tuple(int(part) for part in re.split(r"[-+]", version)[0].split("."))


# npm


NPM_FORBIDDEN = dict(
    prefixes=("src/", "node_modules/", "test/", "tests/", ".github/"),
    names=("tsconfig.json", "tsconfig.base.json", "vitest.config.ts", ".npmrc"),
    suffixes=(".tsbuildinfo", ".test.js", ".test.d.ts", ".test.ts", ".map"),
)
NPM_REQUIRED = ("dist/index.js", "dist/index.d.ts", "LICENSE", "README.md")


def check_npm(directory, version, names):
    directory = Path(directory)
    expected = {_npm_file(name, version): name for name in names}
    problems = [f"npm: {file} is missing" for file in expected if not (directory / file).is_file()]
    for file, name in expected.items():
        if (directory / file).is_file():
            problems += _check_npm_tarball(directory / file, name, version, set(names))
    return problems


def _npm_file(name, version):
    return f"{name.lstrip('@').replace('/', '-')}-{version}.tgz"


def _check_npm_tarball(path, name, version, published):
    label = path.name
    try:
        archive = tarfile.open(path, "r:gz")
    except (tarfile.TarError, OSError):
        return [f"{label}: cannot be read as a gzip archive"]
    with archive:
        members = {m.name[len("package/"):]: m for m in archive.getmembers() if m.name.startswith("package/")}
        problems = _listing_problems(
            label,
            members,
            NPM_REQUIRED,
            lambda member: _forbidden(member, **NPM_FORBIDDEN),
        )
        if "package.json" not in members:
            return problems + [f"{label}: package.json is not in the package"]
        document = json.loads(archive.extractfile(members["package.json"]).read())
    own = []
    own += _expect(label, "package.json", "name", document.get("name"), name)
    own += _expect(label, "package.json", "version", document.get("version"), version)
    own += _expect(label, "package.json", "license", document.get("license"), LICENCE)
    own += _expect(
        label, "package.json", "engines.node", document.get("engines", {}).get("node"), ">=22"
    )
    if document.get("publishConfig", {}).get("access") != "public":
        own.append(f"{label}: package.json does not publish with access public")
    for dependency, requirement in sorted(document.get("dependencies", {}).items()):
        if dependency in published and requirement != version:
            own.append(f"{label}: depends on {dependency} {requirement}, not exactly {version}")
        elif requirement.startswith(("file:", "workspace:", "link:")):
            own.append(f"{label}: dependency {dependency} is a file: or workspace: reference")
    return own + problems


# maven


def check_maven(root, version, group, artifacts):
    root = Path(root)
    group_path = group.replace(".", "/")
    problems = []
    listed = {f"{group_path}/{artifact}/{version}" for artifact in artifacts}
    for artifact in artifacts:
        relative = f"{group_path}/{artifact}/{version}"
        if not (root / relative).is_dir():
            problems.append(f"maven: {relative} is not in the repository")
    for directory in sorted({path.parent for path in root.rglob("*.pom")}):
        relative = directory.relative_to(root).as_posix()
        if relative not in listed:
            problems.append(f"maven: {relative} is not a group, artefact and version to publish")
    for artifact in artifacts:
        directory = root / group_path / artifact / version
        if directory.is_dir():
            problems += _check_maven_directory(directory, group, artifact, version, set(artifacts))
    return problems


def _check_maven_directory(directory, group, artifact, version, published):
    label = f"{artifact}-{version}"
    problems = []
    base = f"{artifact}-{version}"
    required = [f"{base}.jar", f"{base}-sources.jar", f"{base}-javadoc.jar", f"{base}.pom"]
    for file in required:
        if not (directory / file).is_file():
            problems.append(f"{label}: {file} is missing")
    artefact_files = sorted(
        path.name
        for path in directory.iterdir()
        if not path.name.endswith((".asc", *(f".{c}" for c in CHECKSUMS)))
    )
    for file in artefact_files:
        content = (directory / file).read_bytes()
        signature = directory / f"{file}.asc"
        if not signature.is_file():
            problems.append(f"{label}: {file}.asc is missing")
        elif not signature.read_bytes().lstrip().startswith(ARMOURED_SIGNATURE):
            problems.append(f"{label}: {file}.asc is not an armoured PGP signature")
        for algorithm in CHECKSUMS:
            checksum = directory / f"{file}.{algorithm}"
            if not checksum.is_file():
                if algorithm in MANDATORY_CHECKSUMS:
                    problems.append(f"{label}: {file}.{algorithm} is missing")
            elif checksum.read_text().strip() != hashlib.new(algorithm, content).hexdigest():
                problems.append(f"{label}: {file}.{algorithm} is not the {algorithm} of the file")
    if (directory / f"{base}.pom").is_file():
        problems += _check_pom(label, directory / f"{base}.pom", group, artifact, version, published)
    problems += _check_jars(label, directory, base, version)
    return problems


MAVEN = "{http://maven.apache.org/POM/4.0.0}"


def _check_pom(label, path, group, artifact, version, published):
    root = ElementTree.parse(path).getroot()

    def text(tag, parent=root):
        element = parent.find(f"{MAVEN}{tag}")
        return element.text.strip() if element is not None and element.text else None

    problems = []
    for field, expected in (("groupId", group), ("artifactId", artifact), ("version", version)):
        problems += _expect(label, "pom", field, text(field), expected)
    if not text("name"):
        problems.append(f"{label}: pom has no name")
    if not text("description"):
        problems.append(f"{label}: pom has no description")
    if not text("url"):
        problems.append(f"{label}: pom has no url")
    if not any(text("name", entry) and text("url", entry) for entry in root.findall(f"{MAVEN}licenses/{MAVEN}license")):
        problems.append(f"{label}: pom declares no license")
    if not any(text("name", entry) for entry in root.findall(f"{MAVEN}developers/{MAVEN}developer")):
        problems.append(f"{label}: pom declares no developer")
    scm = root.find(f"{MAVEN}scm")
    if scm is None or not all(text(tag, scm) for tag in ("connection", "developerConnection", "url")):
        problems.append(f"{label}: pom has no scm connection, developerConnection and url")
    for dependency in root.findall(f"{MAVEN}dependencies/{MAVEN}dependency"):
        if text("groupId", dependency) == group and text("artifactId", dependency) in published:
            if text("version", dependency) != version:
                problems.append(
                    f"{label}: pom depends on {group}:{text('artifactId', dependency)} "
                    f"{text('version', dependency)}, not {version}"
                )
    return problems


def _check_jars(label, directory, base, version):
    problems = []
    jar = directory / f"{base}.jar"
    if jar.is_file():
        with zipfile.ZipFile(jar) as archive:
            names = set(archive.namelist())
            if "META-INF/LICENSE" not in names:
                problems.append(f"{label}: {jar.name} has no META-INF/LICENSE")
            manifest = archive.read("META-INF/MANIFEST.MF").decode() if "META-INF/MANIFEST.MF" in names else ""
            if f"Implementation-Version: {version}" not in manifest:
                problems.append(f"{label}: {jar.name} manifest has no Implementation-Version {version}")
    sources = directory / f"{base}-sources.jar"
    if sources.is_file():
        with zipfile.ZipFile(sources) as archive:
            if not any(name.endswith(".java") for name in archive.namelist()):
                problems.append(f"{label}: {sources.name} holds no .java file")
    javadoc = directory / f"{base}-javadoc.jar"
    if javadoc.is_file():
        with zipfile.ZipFile(javadoc) as archive:
            if "index.html" not in archive.namelist():
                problems.append(f"{label}: {javadoc.name} holds no index.html")
    return problems


# python


PYTHON_FORBIDDEN = dict(
    prefixes=("tests/", ".venv/", ".mypy_cache/", ".pytest_cache/", ".ruff_cache/", "scripts/"),
    names=("coverage.xml", ".coverage"),
    contains=("__pycache__/",),
    suffixes=(".pyc",),
)
WHEEL_REQUIRED = ("ostrel/__init__.py", "ostrel/py.typed", "ostrel/testkit/__init__.py")
SDIST_REQUIRED = ("LICENSE", "README.md", "pyproject.toml", "src/ostrel/__init__.py", "src/ostrel/py.typed")


def check_python(directory, version, name):
    directory = Path(directory)
    wheel = f"{name}-{version}-py3-none-any.whl"
    sdist = f"{name}-{version}.tar.gz"
    problems = []
    if not (directory / wheel).is_file():
        problems.append(f"python: {wheel} is missing")
    if not (directory / sdist).is_file():
        problems.append(f"python: {sdist} is missing")
    if (directory / wheel).is_file():
        problems += _check_wheel(directory / wheel, name, version)
    if (directory / sdist).is_file():
        problems += _check_sdist(directory / sdist, name, version)
    return problems


def _metadata_problems(label, text, name, version):
    metadata = email.parser.Parser().parsestr(text)
    problems = []
    problems += _expect(label, "METADATA", "Name", metadata.get("Name"), name)
    problems += _expect(label, "METADATA", "Version", metadata.get("Version"), version)
    problems += _expect(label, "METADATA", "License-Expression", metadata.get("License-Expression"), LICENCE)
    problems += _expect(label, "METADATA", "Requires-Python", metadata.get("Requires-Python"), ">=3.11")
    if "testkit" not in (metadata.get_all("Provides-Extra") or []):
        problems.append(f"{label}: METADATA does not provide the extra testkit")
    return problems


def _check_wheel(path, name, version):
    label = path.name
    with zipfile.ZipFile(path) as archive:
        members = set(archive.namelist())
        dist_info = f"{name}-{version}.dist-info"
        required = list(WHEEL_REQUIRED) + [f"{dist_info}/licenses/LICENSE"]
        problems = _listing_problems(label, members, required, lambda m: _forbidden(m, **PYTHON_FORBIDDEN))
        metadata = f"{dist_info}/METADATA"
        if metadata not in members:
            return problems + [f"{label}: {metadata} is not in the package"]
        text = archive.read(metadata).decode()
    return _metadata_problems(label, text, name, version) + problems


def _check_sdist(path, name, version):
    label = path.name
    with tarfile.open(path, "r:gz") as archive:
        root = f"{name}-{version}/"
        members = {m.name[len(root):]: m for m in archive.getmembers() if m.name.startswith(root)}
        problems = _listing_problems(
            label, members, SDIST_REQUIRED, lambda m: _forbidden(m, **PYTHON_FORBIDDEN)
        )
        info = members.get("PKG-INFO")
        text = archive.extractfile(info).read().decode() if info is not None else ""
    return (_metadata_problems(label, text, name, version) if text else []) + problems


# image


IMAGE_PLATFORMS = ("linux/amd64", "linux/arm64")
IMAGE_USER = "65532:65532"


def check_image(directory, version, revision):
    path = Path(directory) / f"ostrel-{version}.oci.tar"
    label = path.name
    if not path.is_file():
        return [f"image: {label} is missing"]
    with tarfile.open(path) as archive:
        def read(name):
            return json.loads(archive.extractfile(name).read())

        def read_blob(digest):
            return read("blobs/sha256/" + digest.removeprefix("sha256:"))

        platforms = {}
        for entry in read("index.json")["manifests"]:
            index = read_blob(entry["digest"])
            for manifest in index.get("manifests", []):
                platform = manifest.get("platform", {})
                if platform.get("os") == "unknown":
                    continue
                name = f"{platform.get('os')}/{platform.get('architecture')}"
                config = read_blob(read_blob(manifest["digest"])["config"]["digest"])
                platforms[name] = config
    found = sorted(platforms)
    if found != sorted(IMAGE_PLATFORMS):
        return [
            f"{label}: holds the platforms {' and '.join(found)}, not {' and '.join(IMAGE_PLATFORMS)}"
        ]
    problems = []
    expected_labels = {
        "org.opencontainers.image.version": version,
        "org.opencontainers.image.revision": revision,
        "org.opencontainers.image.licenses": LICENCE,
        "org.opencontainers.image.source": REPOSITORY,
    }
    for name in IMAGE_PLATFORMS:
        settings = platforms[name]["config"]
        user = settings.get("User")
        if user != IMAGE_USER:
            problems.append(f"{label}: {name} runs as user {user}, not {IMAGE_USER}")
        labels = settings.get("Labels") or {}
        for key, expected in expected_labels.items():
            if labels.get(key) != expected:
                problems.append(
                    f"{label}: {name} label {key} says {labels.get(key)}, not {expected}"
                )
    return problems


def main(argv, out):
    parser = argparse.ArgumentParser(prog="artefacts.py")
    parser.add_argument("kind", choices=["crates", "npm", "maven", "python", "image"])
    parser.add_argument("directory")
    parser.add_argument("--version", required=True)
    parser.add_argument("--names", default="")
    parser.add_argument("--group", default="io.github.naharoo")
    parser.add_argument("--revision", default="")
    arguments = parser.parse_args(argv)
    names = [name for name in arguments.names.split(",") if name]
    problems = check_version(arguments.version)
    if arguments.kind == "crates":
        problems += check_crates(arguments.directory, arguments.version, names)
    elif arguments.kind == "npm":
        problems += check_npm(arguments.directory, arguments.version, names)
    elif arguments.kind == "image":
        problems += check_image(arguments.directory, arguments.version, arguments.revision)
    elif arguments.kind == "maven":
        problems += check_maven(arguments.directory, arguments.version, arguments.group, names)
    else:
        problems += check_python(arguments.directory, arguments.version, names[0])
    if problems:
        out.write("".join(f"{problem}\n" for problem in problems))
        return 1
    count = sum(1 for path in Path(arguments.directory).rglob("*") if path.is_file())
    out.write(f"artefacts: {arguments.kind} in {arguments.directory} are right ({count} files)\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:], sys.stdout))
