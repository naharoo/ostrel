"""Writes the zip the Central Portal takes as a deployment: the files of one group in a Maven repository, under
their repository paths. The bytes depend on the files alone (sorted names, one fixed timestamp), so that the same
staging repository is the same bundle on every run.

`maven-metadata.xml` and its checksums are left out. They are Gradle's index of the staging repository — an
artefact of how a release is staged, not something a consumer resolving from Central needs, since Central keeps
its own metadata for the coordinates it serves. Nothing signs them, and every file of a deployment must be
signed; Sonatype's own `central-publishing-maven-plugin` deletes its metadata before bundling for the same
reason, and a stray file beside a version directory is what made it reject deployments built with Maven 3.10.0.

This module is the one definition of what a deployment holds: `--list` prints it, and the dry run's signature
check counts from that rather than from the directory, so the two cannot drift.

Usage: central_bundle.py <staging repository> <group> <bundle.zip>
       central_bundle.py --list <staging repository> <group>
"""

import sys
import zipfile
from pathlib import Path

FIXED_TIME = (1980, 1, 1, 0, 0, 0)
NOT_DEPLOYED = "maven-metadata.xml"


class NothingToBundle(Exception):
    pass


def deployed(staging, group):
    """The files of the group a deployment carries, in the order the bundle holds them."""
    staging = Path(staging)
    base = staging / group.replace(".", "/")
    files = sorted(
        path
        for path in base.rglob("*")
        if path.is_file() and not path.name.startswith(NOT_DEPLOYED)
    )
    if not files:
        raise NothingToBundle(f"{staging} holds no file of {group}")
    return files


def build(staging, group, bundle):
    staging = Path(staging)
    files = deployed(staging, group)
    with zipfile.ZipFile(bundle, "w", zipfile.ZIP_DEFLATED) as archive:
        for path in files:
            info = zipfile.ZipInfo(path.relative_to(staging).as_posix(), FIXED_TIME)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            archive.writestr(info, path.read_bytes())
    return len(files)


def main(argv, out, err):
    listing = argv[:1] == ["--list"]
    try:
        if listing:
            staging, group = argv[1:]
            for path in deployed(staging, group):
                out.write(f"{path.relative_to(Path(staging)).as_posix()}\n")
            return 0
        staging, group, bundle = argv
        count = build(staging, group, bundle)
    except NothingToBundle as error:
        err.write(f"central_bundle: {error}\n")
        return 1
    out.write(f"central_bundle: {bundle} holds {count} files\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:], sys.stdout, sys.stderr))
