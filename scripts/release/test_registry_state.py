"""Tests of registry_state.py against a registry the test serves itself on a local port: the script asks it only
what a reader may ask (the answer of a published version), and the test sees every path it was asked.
Run: python3 -I -m unittest discover -s scripts/release -p 'test_*.py'
"""

import gzip
import hashlib
import io
import json
import tarfile
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import registry_state


class StandInRegistry:
    """Serves the canned answers of `routes` (path to status and body) and records the paths and methods asked."""

    def __init__(self, routes):
        self.routes = routes
        self.asked = []
        self.headers = []
        self.bodies = []
        owner = self

        class Handler(BaseHTTPRequestHandler):
            def answer(self, method):
                owner.asked.append((method, self.path))
                owner.headers.append({key.lower(): value for key, value in self.headers.items()})
                length = int(self.headers.get("Content-Length") or 0)
                owner.bodies.append(self.rfile.read(length) if length else b"")
                key = self.path if method == "GET" else f"{method} {self.path}"
                status, body = owner.routes.get(key, (404, b""))
                self.send_response(status)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self):
                self.answer("GET")

            def do_POST(self):
                self.answer("POST")

            def do_DELETE(self):
                self.answer("DELETE")

            def log_message(self, *arguments):
                pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = threading.Thread(target=self.server.serve_forever)
        self.thread.start()

    @property
    def url(self):
        return f"http://127.0.0.1:{self.server.server_address[1]}"

    def close(self):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join()


def crate_bytes(members):
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as archive:
        for name, content in members.items():
            info = tarfile.TarInfo(name)
            info.size = len(content)
            archive.addfile(info, io.BytesIO(content))
    return buffer.getvalue()


class RegistryTest(unittest.TestCase):
    def setUp(self):
        self._temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self._temporary.cleanup)
        self.directory = Path(self._temporary.name)

    def registry(self, routes):
        stand_in = StandInRegistry(routes)
        self.addCleanup(stand_in.close)
        return stand_in

    def state(self, registry, *arguments):
        return registry_state.state(*arguments, base_url=registry.url)


class CratesTest(RegistryTest):
    def local(self, members):
        path = self.directory / "ostrel-sdk-0.1.0.crate"
        path.write_bytes(crate_bytes(members))
        return path

    def test_a_version_the_registry_does_not_know_is_free(self):
        registry = self.registry({})
        local = self.local({"ostrel-sdk-0.1.0/Cargo.toml": b"a"})

        self.assertEqual(self.state(registry, "crates", ["ostrel-sdk", "0.1.0", str(local)]), "free")
        self.assertEqual(registry.asked, [("GET", "/api/v1/crates/ostrel-sdk/0.1.0")])

    def test_a_published_version_with_the_same_files_is_the_same_even_in_another_archive(self):
        local = self.local({"ostrel-sdk-0.1.0/Cargo.toml": b"a", "ostrel-sdk-0.1.0/src/lib.rs": b"b"})
        published = crate_bytes({"ostrel-sdk-0.1.0/src/lib.rs": b"b", "ostrel-sdk-0.1.0/Cargo.toml": b"a"})
        self.assertNotEqual(published, local.read_bytes())
        registry = self.registry(
            {
                "/api/v1/crates/ostrel-sdk/0.1.0": (
                    200,
                    json.dumps({"version": {"dl_path": "/api/v1/crates/ostrel-sdk/0.1.0/download"}}).encode(),
                ),
                "/api/v1/crates/ostrel-sdk/0.1.0/download": (200, published),
            }
        )

        self.assertEqual(self.state(registry, "crates", ["ostrel-sdk", "0.1.0", str(local)]), "same")

    def test_a_published_version_with_a_changed_file_is_different(self):
        local = self.local({"ostrel-sdk-0.1.0/Cargo.toml": b"a"})
        registry = self.registry(
            {
                "/api/v1/crates/ostrel-sdk/0.1.0": (
                    200,
                    json.dumps({"version": {"dl_path": "/dl"}}).encode(),
                ),
                "/dl": (200, crate_bytes({"ostrel-sdk-0.1.0/Cargo.toml": b"changed"})),
            }
        )

        self.assertEqual(self.state(registry, "crates", ["ostrel-sdk", "0.1.0", str(local)]), "different")

    def test_a_published_version_with_another_set_of_files_is_different(self):
        local = self.local({"ostrel-sdk-0.1.0/Cargo.toml": b"a"})
        registry = self.registry(
            {
                "/api/v1/crates/ostrel-sdk/0.1.0": (
                    200,
                    json.dumps({"version": {"dl_path": "/dl"}}).encode(),
                ),
                "/dl": (
                    200,
                    crate_bytes({"ostrel-sdk-0.1.0/Cargo.toml": b"a", "ostrel-sdk-0.1.0/extra": b""}),
                ),
            }
        )

        self.assertEqual(self.state(registry, "crates", ["ostrel-sdk", "0.1.0", str(local)]), "different")

    def test_an_answer_that_is_neither_found_nor_not_found_cannot_be_read_as_a_state(self):
        registry = self.registry({"/api/v1/crates/ostrel-sdk/0.1.0": (503, b"")})
        local = self.local({"ostrel-sdk-0.1.0/Cargo.toml": b"a"})

        with self.assertRaises(registry_state.CannotTell) as raised:
            self.state(registry, "crates", ["ostrel-sdk", "0.1.0", str(local)])

        self.assertEqual(
            str(raised.exception),
            f"{registry.url}/api/v1/crates/ostrel-sdk/0.1.0 answered 503",
        )


class NpmTest(RegistryTest):
    def local(self):
        path = self.directory / "naharoo-ostrel-sdk-0.1.0.tgz"
        path.write_bytes(gzip.compress(b"tarball", mtime=0))
        return path

    def test_a_version_the_registry_does_not_know_is_free_and_the_scope_is_encoded(self):
        registry = self.registry({})

        self.assertEqual(
            self.state(registry, "npm", ["@naharoo/ostrel-sdk", "0.1.0", str(self.local())]), "free"
        )
        self.assertEqual(registry.asked, [("GET", "/@naharoo%2Fostrel-sdk/0.1.0")])

    def test_a_published_version_with_the_same_sha1_is_the_same(self):
        local = self.local()
        digest = hashlib.sha1(local.read_bytes()).hexdigest()
        registry = self.registry(
            {"/@naharoo%2Fostrel-sdk/0.1.0": (200, json.dumps({"dist": {"shasum": digest}}).encode())}
        )

        self.assertEqual(self.state(registry, "npm", ["@naharoo/ostrel-sdk", "0.1.0", str(local)]), "same")

    def test_a_published_version_with_another_sha1_is_different(self):
        registry = self.registry(
            {"/@naharoo%2Fostrel-sdk/0.1.0": (200, json.dumps({"dist": {"shasum": "0" * 40}}).encode())}
        )

        self.assertEqual(
            self.state(registry, "npm", ["@naharoo/ostrel-sdk", "0.1.0", str(self.local())]), "different"
        )


class PypiTest(RegistryTest):
    def local(self, name="ostrel-0.1.0-py3-none-any.whl"):
        path = self.directory / name
        path.write_bytes(b"wheel")
        return path

    def answer(self, files):
        urls = [{"filename": name, "digests": {"sha256": digest}} for name, digest in files.items()]
        return (200, json.dumps({"urls": urls}).encode())

    def test_a_release_the_registry_does_not_know_is_free(self):
        registry = self.registry({})

        self.assertEqual(self.state(registry, "pypi", ["ostrel", "0.1.0", str(self.local())]), "free")
        self.assertEqual(registry.asked, [("GET", "/pypi/ostrel/0.1.0/json")])

    def test_a_file_the_release_holds_with_the_same_digest_is_the_same(self):
        local = self.local()
        digest = hashlib.sha256(b"wheel").hexdigest()
        registry = self.registry({"/pypi/ostrel/0.1.0/json": self.answer({local.name: digest})})

        self.assertEqual(self.state(registry, "pypi", ["ostrel", "0.1.0", str(local)]), "same")

    def test_a_file_the_release_holds_with_another_digest_is_different(self):
        local = self.local()
        registry = self.registry({"/pypi/ostrel/0.1.0/json": self.answer({local.name: "0" * 64})})

        self.assertEqual(self.state(registry, "pypi", ["ostrel", "0.1.0", str(local)]), "different")

    def test_a_file_the_release_does_not_hold_yet_is_free_to_upload(self):
        local = self.local("ostrel-0.1.0.tar.gz")
        registry = self.registry(
            {"/pypi/ostrel/0.1.0/json": self.answer({"ostrel-0.1.0-py3-none-any.whl": "a" * 64})}
        )

        self.assertEqual(self.state(registry, "pypi", ["ostrel", "0.1.0", str(local)]), "free")


class MavenTest(RegistryTest):
    def staged(self, jar=b"jar", pom=b"pom"):
        directory = self.directory / "io/github/naharoo/ostrel-sdk/0.1.0"
        directory.mkdir(parents=True)
        for name, content in (("ostrel-sdk-0.1.0.jar", jar), ("ostrel-sdk-0.1.0.pom", pom)):
            (directory / name).write_bytes(content)
            (directory / f"{name}.sha1").write_text(hashlib.sha1(content).hexdigest())
        return self.directory

    def route(self, name, content):
        return f"/io/github/naharoo/ostrel-sdk/0.1.0/{name}.sha1", (200, hashlib.sha1(content).hexdigest().encode())

    def test_a_version_central_does_not_know_is_free(self):
        registry = self.registry({})

        self.assertEqual(
            self.state(registry, "maven", ["io.github.naharoo", "ostrel-sdk", "0.1.0", str(self.staged())]),
            "free",
        )
        self.assertEqual(
            registry.asked, [("GET", "/io/github/naharoo/ostrel-sdk/0.1.0/ostrel-sdk-0.1.0.pom.sha1")]
        )

    def test_a_version_with_the_same_checksums_of_the_pom_and_the_jar_is_the_same(self):
        pairs = [self.route("ostrel-sdk-0.1.0.pom", b"pom"), self.route("ostrel-sdk-0.1.0.jar", b"jar")]
        registry = self.registry(dict(pairs))

        self.assertEqual(
            self.state(registry, "maven", ["io.github.naharoo", "ostrel-sdk", "0.1.0", str(self.staged())]),
            "same",
        )

    def test_a_version_whose_jar_has_another_checksum_is_different(self):
        pairs = [self.route("ostrel-sdk-0.1.0.pom", b"pom"), self.route("ostrel-sdk-0.1.0.jar", b"other")]
        registry = self.registry(dict(pairs))

        self.assertEqual(
            self.state(registry, "maven", ["io.github.naharoo", "ostrel-sdk", "0.1.0", str(self.staged())]),
            "different",
        )


class TheCommandLineTest(RegistryTest):
    def test_it_prints_the_state_and_exits_zero(self):
        registry = self.registry({})
        local = self.directory / "ostrel-0.1.0.tar.gz"
        local.write_bytes(b"x")
        output = io.StringIO()

        status = registry_state.main(
            ["--base-url", registry.url, "pypi", "ostrel", "0.1.0", str(local)], output, io.StringIO()
        )

        self.assertEqual((status, output.getvalue()), (0, "free\n"))

    def test_it_exits_two_and_says_why_when_the_registry_cannot_tell(self):
        registry = self.registry({"/pypi/ostrel/0.1.0/json": (500, b"")})
        local = self.directory / "ostrel-0.1.0.tar.gz"
        local.write_bytes(b"x")
        output, errors = io.StringIO(), io.StringIO()

        status = registry_state.main(
            ["--base-url", registry.url, "pypi", "ostrel", "0.1.0", str(local)], output, errors
        )

        self.assertEqual(
            (status, output.getvalue(), errors.getvalue()),
            (2, "", f"registry_state: {registry.url}/pypi/ostrel/0.1.0/json answered 500\n"),
        )


if __name__ == "__main__":
    unittest.main()
