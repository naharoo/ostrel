"""Downloads the files of one released version from the registries that hold it, into the directories the consumer
harness takes as its only artefact source (ADR 1082), so that a consumer built from them is built from what the
registries serve and from nowhere else.

Nothing here is a resolver. A package manager answers a version from its cache, a lock file, a mirror or a local
build before it asks the registry; this script asks the registry itself, once per file, with no cache and no fallback,
and every file is compared with the digest the registry publishes beside it. It retries one thing: Maven Central's CDN
serves a version up to an hour after accepting it, so with --maven-polls N a 404 from Maven Central is asked again,
N polls in all, --maven-poll-interval seconds apart; any other refusal, a mismatching digest included, ends the run at
once. A registry that does not know the version, or answers anything but the file, fails the run naming the registry,
the address and what it said.

Only a file whose digest was compared is written, and each run begins by removing what an earlier run wrote into the
four directories, so that a directory holds this run's files and no other. A Maven file is written with its signature
and every digest file Central lists for it, because the staged repository of a release is judged on them.

Usage: fetch_published.py <output directory> --version V [--crates-url U] [--crates-index-url U] [--npm-url U]
                          [--pypi-url U] [--maven-url U]
                          [--maven-polls N] [--maven-poll-interval SECONDS]
Writes <output>/crates, <output>/npm, <output>/python and <output>/maven.
"""

import argparse
import base64
import hashlib
import html.parser
import http.client
import json
import shutil
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

CRATES = ("ostrel-gateway-proto", "ostrel-codegen", "ostrel-sdk")
NPM = ("@naharoo/ostrel-sdk", "@naharoo/ostrel-testkit")
PYPI = "ostrel"
MAVEN_GROUP = "io/github/naharoo"
MAVEN = ("ostrel-sdk", "ostrel-testkit")
DIGEST_SUFFIXES = (".sha1", ".md5", ".sha256", ".sha512")
MANDATORY_DIGESTS = (".sha1", ".md5")
DEFAULTS = {
    "crates": "https://crates.io",
    "crates-index": "https://index.crates.io",
    "npm": "https://registry.npmjs.org",
    "pypi": "https://pypi.org",
    "maven": "https://repo1.maven.org/maven2",
}
GENERIC_CLIENT = "ostrel-release-check"


class Refused(Exception):
    pass


class NotServed(Refused):
    """The registry answered 404: it may not serve the file yet, which is the only refusal a wait is for."""


def get(registry, url):
    request = urllib.request.Request(url, headers={"User-Agent": GENERIC_CLIENT, "Cache-Control": "no-cache"})
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            return response.read()
    except urllib.error.HTTPError as error:
        said = error.read(300).decode("utf-8", "replace").strip().replace("\n", " ")
        refusal = NotServed if error.code == 404 else Refused
        raise refusal(f"{registry} refused {url}: HTTP {error.code} {error.reason}: {said}") from None
    except (urllib.error.URLError, http.client.HTTPException, TimeoutError, OSError) as error:
        raise Refused(f"{registry} did not answer {url}: {error}") from None


def digest_matches(registry, url, data, algorithm, expected):
    actual = hashlib.new(algorithm, data).hexdigest()
    if actual != expected:
        raise Refused(f"{registry} served {url} with {algorithm} {actual}, but publishes {expected} for it")


def write(directory, name, data):
    directory.mkdir(parents=True, exist_ok=True)
    (directory / name).write_bytes(data)


def fetch_crates(out, version, base, index):
    for name in CRATES:
        path = index_path(name)
        lines = get("crates.io index", f"{index}/{path}").decode().splitlines()
        entries = [json.loads(line) for line in lines if line.strip()]
        found = [entry for entry in entries if entry["vers"] == version]
        if not found:
            raise Refused(f"crates.io index lists no {name} {version} at {index}/{path} (it lists {[e['vers'] for e in entries]})")
        if found[0].get("yanked"):
            raise Refused(f"crates.io index lists {name} {version} as yanked")
        url = f"{base}/api/v1/crates/{name}/{version}/download"
        data = get("crates.io", url)
        digest_matches("crates.io", url, data, "sha256", found[0]["cksum"])
        write(out / "crates", f"{name}-{version}.crate", data)


def index_path(name):
    if len(name) <= 2:
        return f"{len(name)}/{name}"
    if len(name) == 3:
        return f"3/{name[0]}/{name}"
    return f"{name[:2]}/{name[2:4]}/{name}"


def fetch_npm(out, version, base):
    for package in NPM:
        url = f"{base}/{urllib.parse.quote(package, safe='@')}/{version}"
        document = json.loads(get("npm", url))
        if document.get("version") != version:
            raise Refused(f"npm answered {url} with version {document.get('version')}, not {version}")
        dist = document["dist"]
        data = get("npm", dist["tarball"])
        algorithm, _, encoded = dist["integrity"].partition("-")
        expected = base64.b64decode(encoded).hex()
        digest_matches("npm", dist["tarball"], data, algorithm, expected)
        write(out / "npm", package.lstrip("@").replace("/", "-") + f"-{version}.tgz", data)


def fetch_pypi(out, version, base):
    url = f"{base}/pypi/{PYPI}/{version}/json"
    document = json.loads(get("PyPI", url))
    files = document["urls"]
    kinds = sorted({file["packagetype"] for file in files})
    if kinds != ["bdist_wheel", "sdist"]:
        raise Refused(f"PyPI holds {kinds} for {PYPI} {version}, not a wheel and an sdist")
    for file in files:
        data = get("PyPI", file["url"])
        digest_matches("PyPI", file["url"], data, "sha256", file["digests"]["sha256"])
        write(out / "python", file["filename"], data)


class Links(html.parser.HTMLParser):
    def __init__(self):
        super().__init__()
        self.hrefs = []

    def handle_starttag(self, tag, attrs):
        if tag == "a":
            self.hrefs += [value for key, value in attrs if key == "href" and value]


def fetch_maven_waiting(out, version, base, polls, interval):
    """Central's CDN serves a version minutes to an hour after it accepted it, so a 404 is asked again, up to
    `polls` times in all; any other refusal, a digest that does not match included, ends the wait at once."""
    for poll in range(1, polls + 1):
        try:
            return fetch_maven(out, version, base)
        except NotServed as refusal:
            if poll == polls:
                raise NotServed(f"{refusal} (after {polls} polls)" if polls > 1 else str(refusal)) from None
            time.sleep(interval)


def fetch_maven(out, version, base):
    for artifact in MAVEN:
        directory = f"{base}/{MAVEN_GROUP}/{artifact}/{version}/"
        links = Links()
        links.feed(get("Maven Central", directory).decode())
        names = [href for href in links.hrefs if not href.startswith(".") and "/" not in href]
        sidecars = {name for name in names if name.endswith(DIGEST_SUFFIXES)}
        files = [name for name in names if name not in sidecars]
        artefacts = [name for name in files if not name.endswith(".asc")]
        if not any(name == f"{artifact}-{version}.jar" for name in files):
            raise NotServed(f"Maven Central lists no {artifact}-{version}.jar at {directory}")
        target = out / "maven" / MAVEN_GROUP / artifact / version
        for name in artefacts:
            data = get("Maven Central", directory + name)
            written = {name: data, name + ".asc": get("Maven Central", directory + name + ".asc")}
            for suffix in (s for s in DIGEST_SUFFIXES if s in MANDATORY_DIGESTS or name + s in sidecars):
                digest = get("Maven Central", directory + name + suffix).decode()
                digest_matches("Maven Central", directory + name, data, suffix[1:], digest.split()[0])
                written[name + suffix] = digest.encode()
            for file, content in written.items():
                write(target, file, content)


KINDS = ("crates", "npm", "python", "maven")


def clear(out):
    for kind in KINDS:
        shutil.rmtree(out / kind, ignore_errors=True)


def main(argv):
    parser = argparse.ArgumentParser()
    parser.add_argument("out", type=Path)
    parser.add_argument("--version", required=True)
    parser.add_argument("--crates-url", default=DEFAULTS["crates"])
    parser.add_argument("--crates-index-url", default=DEFAULTS["crates-index"])
    parser.add_argument("--npm-url", default=DEFAULTS["npm"])
    parser.add_argument("--pypi-url", default=DEFAULTS["pypi"])
    parser.add_argument("--maven-url", default=DEFAULTS["maven"])
    parser.add_argument("--maven-polls", type=int, default=1, help="how many times Maven Central is asked for a 404 file")
    parser.add_argument("--maven-poll-interval", type=float, default=60, help="seconds between two such polls")
    args = parser.parse_args(argv)
    try:
        clear(args.out)
        for registry, holds, fetch in (
            ("crates.io index", "crates.io", lambda: fetch_crates(args.out, args.version, args.crates_url.rstrip("/"), args.crates_index_url.rstrip("/"))),
            ("npm", "npm", lambda: fetch_npm(args.out, args.version, args.npm_url.rstrip("/"))),
            ("PyPI", "PyPI", lambda: fetch_pypi(args.out, args.version, args.pypi_url.rstrip("/"))),
            ("Maven Central", "Maven Central", lambda: fetch_maven_waiting(args.out, args.version, args.maven_url.rstrip("/"), args.maven_polls, args.maven_poll_interval)),
        ):  # fmt: skip
            try:
                fetch()
            except (ValueError, KeyError, TypeError, IndexError) as error:
                raise Refused(
                    f"{registry} answered a document this script cannot read: {type(error).__name__}: {error}"
                ) from None
            print(f"fetch-published: {holds} holds {args.version}")
    except Refused as refusal:
        print(f"fetch-published: {refusal}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
