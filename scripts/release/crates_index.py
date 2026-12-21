"""The local registry that install-crates.sh resolves the crates of a release from, and the check that it did.

index  <crates dir> <registry dir> --version V --names a,b,c
    Lays the `.crate` files out as cargo's `local-registry` source reads them: the files beside an `index/`
    holding one JSON line per version, written from the manifest inside each crate. A dependency on one of the
    named crates belongs to this registry; every other dependency belongs to crates.io.
lock   <Cargo.lock> --source S --names a,b,c --crates <crates dir> --version V
    Reads the resolution back: each named crate must come from the source S and carry the checksum of the `.crate`
    file in <crates dir>, nothing else may come from S, and no crate may come from a path.
dependencies <crates dir> --version V --names a,b,c
    Prints the consumer's dependency lines: each crate pinned from the local registry with every feature on.
sources <cargo metadata JSON> --root R --names a,b,c
    Reads what was compiled back: each named crate's directory must lie under R, where cargo unpacks the crates of
    a registry.
Prints each problem on standard error and exits 1; sends nothing anywhere.
"""

import argparse
import hashlib
import json
import sys
import tarfile
import tomllib
from pathlib import Path

CRATES_IO = "https://github.com/rust-lang/crates.io-index"


def index_path(name):
    if len(name) <= 2:
        return f"{len(name)}/{name}"
    if len(name) == 3:
        return f"3/{name[0]}/{name}"
    return f"{name[:2]}/{name[2:4]}/{name}"


def dependency_entries(manifest, names):
    entries = []
    tables = [("normal", manifest.get("dependencies", {})), ("build", manifest.get("build-dependencies", {}))]
    for target, body in manifest.get("target", {}).items():
        tables.append(("normal", body.get("dependencies", {}), target))
        tables.append(("build", body.get("build-dependencies", {}), target))
    for table in tables:
        kind, dependencies = table[0], table[1]
        target = table[2] if len(table) == 3 else None
        for key, spec in dependencies.items():
            spec = {"version": spec} if isinstance(spec, str) else spec
            package = spec.get("package", key)
            entries.append(
                {
                    "name": key,
                    "req": spec.get("version", "*"),
                    "features": spec.get("features", []),
                    "optional": spec.get("optional", False),
                    "default_features": spec.get("default-features", spec.get("default_features", True)),
                    "target": target,
                    "kind": kind,
                    "registry": None if package in names else CRATES_IO,
                    "package": package if package != key else None,
                }
            )
    return entries


def read_crate(path, name, version):
    """The manifest inside a crate, or the problem naming its pin."""
    pin = f"{name}@={version}"
    try:
        with tarfile.open(path, "r:gz") as archive:
            member = archive.extractfile(f"{name}-{version}/Cargo.toml")
            if member is None:
                return None, f"{pin}: {path.name} holds no {name}-{version}/Cargo.toml"
            manifest = tomllib.loads(member.read().decode())
    except KeyError:
        return None, f"{pin}: {path.name} holds no {name}-{version}/Cargo.toml"
    except (tarfile.TarError, OSError, EOFError, tomllib.TOMLDecodeError, UnicodeDecodeError) as error:
        return None, f"{pin}: {path.name} cannot be read as a crate ({error})"
    package = manifest.get("package", {})
    if package.get("name") != name or package.get("version") != version:
        return None, (
            f"{pin}: {path.name} holds {package.get('name')} {package.get('version')}, not {name} {version}"
        )
    return manifest, None


def features_of(manifest):
    """Every feature of a manifest but `default`, which is on already: the explicit ones, and the implicit one
    of each optional dependency that no `dep:` entry of a feature names."""
    explicit = manifest.get("features", {})
    named = {entry[4:] for entries in explicit.values() for entry in entries if entry.startswith("dep:")}
    optional = set()
    for dependencies in [manifest.get("dependencies", {})] + [
        body.get("dependencies", {}) for body in manifest.get("target", {}).values()
    ]:
        optional |= {key for key, spec in dependencies.items() if isinstance(spec, dict) and spec.get("optional")}
    return sorted((set(explicit) | (optional - named)) - {"default"})


def consumer_dependencies(crates, version, names):
    """The lines of the consumer's `[dependencies]`: each crate from the local registry, pinned, with every
    feature it has switched on, so that everything a consumer can compile of it is compiled."""
    lines = []
    for name in names:
        manifest, problem = read_crate(crates / f"{name}-{version}.crate", name, version)
        if problem:
            raise SystemExit(f"install-crates: {problem}")
        features = ", ".join(json.dumps(feature) for feature in features_of(manifest))
        lines.append(f'{name} = {{ version = "={version}", registry = "ostrel-local", features = [{features}] }}')
    return lines


def build_index(crates, registry, version, names):
    problems = []
    registry.mkdir(parents=True, exist_ok=True)
    for name in names:
        path = crates / f"{name}-{version}.crate"
        if not path.is_file():
            problems.append(f"{name}@={version}: {path.name} is not in {crates}")
            continue
        manifest, problem = read_crate(path, name, version)
        if problem:
            problems.append(problem)
            continue
        data = path.read_bytes()
        features = {key: list(values) for key, values in manifest.get("features", {}).items()}
        entry = {
            "name": name,
            "vers": version,
            "deps": dependency_entries(manifest, set(names)),
            "cksum": hashlib.sha256(data).hexdigest(),
            "features": features,
            "yanked": False,
            "links": manifest.get("package", {}).get("links"),
            "v": 2,
        }
        target = registry / "index" / index_path(name)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(json.dumps(entry) + "\n")
        (registry / path.name).write_bytes(data)
    return problems


def crate_checksums(crates, version, names):
    """The SHA-256 of each named `.crate` file, which is what a lock records as the checksum of the crate."""
    return {name: hashlib.sha256((crates / f"{name}-{version}.crate").read_bytes()).hexdigest() for name in names}


def check_lock(lock, source, names, checksums):
    packages = tomllib.loads(Path(lock).read_text()).get("package", [])
    problems = []
    found = set()
    for package in packages:
        name, origin = package["name"], package.get("source")
        if name in names:
            found.add(name)
            pin = f"{name}@={package['version']}"
            if origin != source:
                problems.append(f"{pin}: resolved from {origin or 'a path'}, not from the local index")
            elif package.get("checksum") != checksums[name]:
                recorded = f"checksum {package['checksum']}" if "checksum" in package else "no checksum"
                problems.append(f"{pin}: the lock records {recorded}, the installed crate is {checksums[name]}")
        elif origin == source:
            problems.append(f"{name}: resolved from the local index, which holds only {', '.join(sorted(names))}")
        elif origin is None and package.get("version") and name != "consumer":
            problems.append(f"{name}: resolved from a path")
    problems += [f"{name}: not in the resolution" for name in sorted(names - found)]
    return problems


def check_sources(metadata, names, root):
    """The directory each named crate was compiled from must lie under `root`, where cargo unpacks a registry's
    crates: a `paths` override leaves the lock as it was and swaps the directory."""
    problems = []
    root = Path(root).resolve()
    found = set()
    for package in metadata.get("packages", []):
        if package["name"] not in names:
            continue
        found.add(package["name"])
        directory = Path(package["manifest_path"]).resolve().parent
        if not directory.is_relative_to(root):
            problems.append(
                f"{package['name']}@={package['version']}: compiled from {directory}, "
                f"not from the local index under {root}"
            )
    problems += [f"{name}: not in the metadata" for name in sorted(names - found)]
    return problems


def main():
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    index = commands.add_parser("index")
    index.add_argument("crates")
    index.add_argument("registry")
    index.add_argument("--version", required=True)
    index.add_argument("--names", required=True)
    lock = commands.add_parser("lock")
    lock.add_argument("lockfile")
    lock.add_argument("--source", required=True)
    lock.add_argument("--names", required=True)
    lock.add_argument("--crates", required=True)
    lock.add_argument("--version", required=True)
    dependencies = commands.add_parser("dependencies")
    dependencies.add_argument("crates")
    dependencies.add_argument("--version", required=True)
    dependencies.add_argument("--names", required=True)
    sources = commands.add_parser("sources")
    sources.add_argument("metadata")
    sources.add_argument("--root", required=True)
    sources.add_argument("--names", required=True)
    arguments = parser.parse_args()
    names = arguments.names.split(",")
    if arguments.command == "index":
        problems = build_index(Path(arguments.crates), Path(arguments.registry), arguments.version, names)
    elif arguments.command == "dependencies":
        print("\n".join(consumer_dependencies(Path(arguments.crates), arguments.version, names)))
        return 0
    elif arguments.command == "sources":
        problems = check_sources(json.loads(Path(arguments.metadata).read_text()), set(names), arguments.root)
    else:
        checksums = crate_checksums(Path(arguments.crates), arguments.version, names)
        problems = check_lock(arguments.lockfile, arguments.source, set(names), checksums)
    for problem in problems:
        print(f"install-crates: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
