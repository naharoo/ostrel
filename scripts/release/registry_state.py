"""Says whether a version is already in a registry, and whether what is there is what this release built.

It only reads: one GET per question, of the public answer a registry gives about a version. The answer is
`free` (the registry does not know the version, or the file), `same` (it holds this very artefact) or
`different` (it holds a version of that name with other content, which no release may replace). An answer
that is none of these is an error and exits 2: what the script cannot tell, a release must not guess.

Usage: registry_state.py [--base-url URL] crates NAME VERSION FILE.crate
       registry_state.py [--base-url URL] npm PACKAGE VERSION FILE.tgz
       registry_state.py [--base-url URL] pypi NAME VERSION FILE
       registry_state.py [--base-url URL] maven GROUP ARTIFACT VERSION STAGING_DIRECTORY
"""

import argparse
import hashlib
import io
import json
import sys
import tarfile
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

DEFAULT_URLS = {
    "crates": "https://crates.io",
    "npm": "https://registry.npmjs.org",
    "pypi": "https://pypi.org",
    "maven": "https://repo1.maven.org/maven2",
}
TIMEOUT_SECONDS = 60


class CannotTell(Exception):
    pass


def _get(url):
    request = urllib.request.Request(url, headers={"User-Agent": "ostrel-release-check"})
    try:
        with urllib.request.urlopen(request, timeout=TIMEOUT_SECONDS) as response:
            return response.status, response.read()
    except urllib.error.HTTPError as error:
        error.close()
        return error.code, b""
    except (urllib.error.URLError, TimeoutError) as error:
        raise CannotTell(f"{url} cannot be reached: {error}") from error


def _found(url):
    """The body of `url`, or None when the registry says it is not there; anything else cannot be read."""
    status, body = _get(url)
    if status == 200:
        return body
    if status == 404:
        return None
    raise CannotTell(f"{url} answered {status}")


def _crate_files(data):
    files = {}
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        for member in archive.getmembers():
            if member.isreg():
                files[member.name] = hashlib.sha256(archive.extractfile(member).read()).hexdigest()
    return files


def _crates(base, name, version, local):
    body = _found(f"{base}/api/v1/crates/{name}/{version}")
    if body is None:
        return "free"
    path = json.loads(body)["version"]["dl_path"]
    published = _found(base + path)
    if published is None:
        raise CannotTell(f"{base}{path} is listed and not downloadable")
    same = _crate_files(published) == _crate_files(Path(local).read_bytes())
    return "same" if same else "different"


def _npm(base, name, version, local):
    body = _found(f"{base}/{urllib.parse.quote(name, safe='@')}/{version}")
    if body is None:
        return "free"
    shasum = json.loads(body)["dist"]["shasum"]
    return "same" if shasum == hashlib.sha1(Path(local).read_bytes()).hexdigest() else "different"


def _pypi(base, name, version, local):
    body = _found(f"{base}/pypi/{name}/{version}/json")
    if body is None:
        return "free"
    path = Path(local)
    for entry in json.loads(body)["urls"]:
        if entry["filename"] == path.name:
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            return "same" if entry["digests"]["sha256"] == digest else "different"
    return "free"


def _maven(base, group, artifact, version, staging):
    directory = Path(staging) / group.replace(".", "/") / artifact / version
    published = f"{base}/{group.replace('.', '/')}/{artifact}/{version}"
    states = []
    for suffix in ("pom", "jar"):
        name = f"{artifact}-{version}.{suffix}"
        body = _found(f"{published}/{name}.sha1")
        if body is None:
            return "free"
        local = (directory / f"{name}.sha1").read_text().strip()
        states.append(body.decode().strip().split()[0] == local)
    return "same" if all(states) else "different"


def state(kind, arguments, base_url=None):
    base = (base_url or DEFAULT_URLS[kind]).rstrip("/")
    handler = {"crates": _crates, "npm": _npm, "pypi": _pypi, "maven": _maven}[kind]
    return handler(base, *arguments)


def main(argv, out, err):
    parser = argparse.ArgumentParser(prog="registry_state.py")
    parser.add_argument("--base-url")
    parser.add_argument("kind", choices=sorted(DEFAULT_URLS))
    parser.add_argument("arguments", nargs="+")
    parsed = parser.parse_args(argv)
    try:
        answer = state(parsed.kind, parsed.arguments, parsed.base_url)
    except CannotTell as error:
        err.write(f"registry_state: {error}\n")
        return 2
    out.write(f"{answer}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:], sys.stdout, sys.stderr))
