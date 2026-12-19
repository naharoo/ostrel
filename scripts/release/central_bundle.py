"""Writes the zip the Central Portal takes as a deployment: the files of one group in a Maven repository, under
their repository paths. The bytes depend on the files alone (sorted names, one fixed timestamp), so that the same
staging repository is the same bundle on every run.

Usage: central_bundle.py <staging repository> <group> <bundle.zip>
"""

import sys
import zipfile
from pathlib import Path

FIXED_TIME = (1980, 1, 1, 0, 0, 0)


class NothingToBundle(Exception):
    pass


def build(staging, group, bundle):
    staging = Path(staging)
    base = staging / group.replace(".", "/")
    files = sorted(path for path in base.rglob("*") if path.is_file())
    if not files:
        raise NothingToBundle(f"{staging} holds no file of {group}")
    with zipfile.ZipFile(bundle, "w", zipfile.ZIP_DEFLATED) as archive:
        for path in files:
            info = zipfile.ZipInfo(path.relative_to(staging).as_posix(), FIXED_TIME)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            archive.writestr(info, path.read_bytes())
    return len(files)


def main(argv, out, err):
    staging, group, bundle = argv
    try:
        count = build(staging, group, bundle)
    except NothingToBundle as error:
        err.write(f"central_bundle: {error}\n")
        return 1
    out.write(f"central_bundle: {bundle} holds {count} files\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:], sys.stdout, sys.stderr))
