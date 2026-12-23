"""Tests fetch_published.py against registries this test serves from a thread: what it writes where a registry holds
the version, and that a registry which does not, which serves other bytes than it publishes, or which does not
answer fails the run naming itself and what it said. No case reaches a network."""

import base64
import hashlib
import http.server
import json
import socket
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("fetch_published.py")
VERSION = "7.8.9"
CRATES = ("ostrel-gateway-proto", "ostrel-codegen", "ostrel-sdk")


def sha(algorithm, data):
    return hashlib.new(algorithm, data).hexdigest()


class Registry:
    """One server standing in for all four registries, each under a prefix; `routes` maps a path to bytes."""

    def __init__(self):
        self.routes = {}
        self.truncated = set()
        routes = self.routes
        truncated = self.truncated

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                body = routes.get(self.path)
                if body is None:
                    body = b"not found: " + self.path.encode()
                    self.send_response(404)
                else:
                    self.send_response(200)
                promised = len(body) + 100 if self.path in truncated else len(body)
                self.send_header("Content-Length", str(promised))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *args):
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()

    def publish_all(self):
        for name in CRATES:
            data = f"crate {name}".encode()
            self.routes[f"/index/{self.index_path(name)}"] = (
                json.dumps({"name": name, "vers": VERSION, "cksum": sha("sha256", data), "yanked": False}) + "\n"
            ).encode()
            self.routes[f"/crates/api/v1/crates/{name}/{VERSION}/download"] = data
        for package, file in (("@naharoo/ostrel-sdk", "sdk"), ("@naharoo/ostrel-testkit", "testkit")):
            data = f"tarball {file}".encode()
            quoted = package.replace("/", "%2F")
            self.routes[f"/npm/{quoted}/{VERSION}"] = json.dumps(
                {
                    "version": VERSION,
                    "dist": {
                        "tarball": f"{self.url}/npm/tarballs/{file}.tgz",
                        "integrity": "sha512-" + base64.b64encode(hashlib.sha512(data).digest()).decode(),
                    },
                }
            ).encode()
            self.routes[f"/npm/tarballs/{file}.tgz"] = data
        files = []
        for filename, kind in ((f"ostrel-{VERSION}-py3-none-any.whl", "bdist_wheel"), (f"ostrel-{VERSION}.tar.gz", "sdist")):
            data = f"python {filename}".encode()
            self.routes[f"/pypi/files/{filename}"] = data
            files.append(
                {
                    "packagetype": kind,
                    "filename": filename,
                    "url": f"{self.url}/pypi/files/{filename}",
                    "digests": {"sha256": sha("sha256", data)},
                }
            )
        self.routes[f"/pypi/pypi/ostrel/{VERSION}/json"] = json.dumps({"urls": files}).encode()
        for artifact in ("ostrel-sdk", "ostrel-testkit"):
            base = f"/maven/io/github/naharoo/{artifact}/{VERSION}/"
            names = [f"{artifact}-{VERSION}.jar", f"{artifact}-{VERSION}.pom"]
            links = ['<a href="../">../</a>']
            for name in names:
                data = f"maven {name}".encode()
                self.routes[base + name] = data
                self.routes[base + name + ".sha1"] = (sha("sha1", data) + "  " + name).encode()
                self.routes[base + name + ".md5"] = sha("md5", data).encode()
                self.routes[base + name + ".asc"] = b"signature"
                links += [f'<a href="{name}">{name}</a>', f'<a href="{name}.sha1">{name}.sha1</a>']
                links += [f'<a href="{name}.md5">{name}.md5</a>']
                links += [f'<a href="{name}.asc">{name}.asc</a>']
            self.routes[base] = "\n".join(links).encode()

    @staticmethod
    def index_path(name):
        return f"{name[:2]}/{name[2:4]}/{name}"

    def arguments(self, out, version=VERSION, polls=None):
        return [
            sys.executable, "-I", str(SCRIPT), str(out), "--version", version,
            "--crates-url", self.url + "/crates", "--crates-index-url", self.url + "/index",
            "--npm-url", self.url + "/npm", "--pypi-url", self.url + "/pypi", "--maven-url", self.url + "/maven",
        ] + ([] if polls is None else ["--maven-polls", str(polls), "--maven-poll-interval", "0"])  # fmt: skip


class FetchPublished(unittest.TestCase):
    def setUp(self):
        self.registry = Registry()
        self.addCleanup(self.registry.close)
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.out = Path(self.directory.name) / "out"

    def hanging_up(self):
        """The address of a listener this test holds for its whole length, which closes every connection unanswered."""
        listener = socket.socket()
        self.addCleanup(listener.close)
        listener.bind(("127.0.0.1", 0))
        listener.listen()

        def hang_up():
            while True:
                try:
                    connection, _peer = listener.accept()
                except OSError:
                    return
                connection.close()

        threading.Thread(target=hang_up, daemon=True).start()
        return f"http://127.0.0.1:{listener.getsockname()[1]}"

    def run_script(self, version=VERSION, arguments=None):
        return subprocess.run(
            arguments or self.registry.arguments(self.out, version), capture_output=True, text=True, check=False
        )

    def test_a_published_version_is_written_where_the_consumers_read_it(self):
        self.registry.publish_all()
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            sorted(path.name for path in (self.out / "crates").iterdir()), sorted(f"{name}-{VERSION}.crate" for name in CRATES)
        )
        self.assertEqual(
            sorted(path.name for path in (self.out / "npm").iterdir()),
            [f"naharoo-ostrel-sdk-{VERSION}.tgz", f"naharoo-ostrel-testkit-{VERSION}.tgz"],
        )
        self.assertEqual(
            sorted(path.name for path in (self.out / "python").iterdir()),
            [f"ostrel-{VERSION}-py3-none-any.whl", f"ostrel-{VERSION}.tar.gz"],
        )
        jar = self.out / "maven/io/github/naharoo/ostrel-sdk" / VERSION / f"ostrel-sdk-{VERSION}.jar"
        self.assertEqual(jar.read_bytes(), f"maven ostrel-sdk-{VERSION}.jar".encode())

    def test_a_version_never_published_is_refused_by_the_first_registry_asked_and_says_so(self):
        result = self.run_script("0.0.1")
        self.assertEqual(result.returncode, 1)
        self.assertIn("crates.io index refused", result.stderr)
        self.assertIn("HTTP 404", result.stderr)
        self.assertIn("not found: /index/os/tr/ostrel-gateway-proto", result.stderr)

    def refuse_after(self, prefix):
        self.registry.publish_all()
        for path in [path for path in self.registry.routes if path.startswith(prefix)]:
            del self.registry.routes[path]
        return self.run_script()

    def test_each_registry_that_does_not_hold_the_version_is_named(self):
        for prefix, named in (
            ("/crates/", "crates.io refused"),
            ("/npm/@", "npm refused"),
            ("/pypi/pypi/", "PyPI refused"),
            ("/maven/io/github/naharoo/ostrel-testkit/", "Maven Central refused"),
        ):
            with self.subTest(prefix=prefix):
                self.registry = Registry()
                self.addCleanup(self.registry.close)
                result = self.refuse_after(prefix)
                self.assertEqual(result.returncode, 1, result.stdout)
                self.assertIn(named, result.stderr)
                self.assertIn("HTTP 404", result.stderr)

    def corrupt(self, path):
        self.registry.publish_all()
        self.registry.routes[path] = b"other bytes"
        return self.run_script()

    def test_bytes_that_are_not_the_ones_published_are_refused_by_each_registry(self):
        for path, named, algorithm in (
            (f"/crates/api/v1/crates/ostrel-sdk/{VERSION}/download", "crates.io served", "sha256"),
            ("/npm/tarballs/sdk.tgz", "npm served", "sha512"),
            (f"/pypi/files/ostrel-{VERSION}.tar.gz", "PyPI served", "sha256"),
            (f"/maven/io/github/naharoo/ostrel-testkit/{VERSION}/ostrel-testkit-{VERSION}.jar", "Maven Central served", "sha1"),
        ):
            with self.subTest(path=path):
                self.registry = Registry()
                self.addCleanup(self.registry.close)
                result = self.corrupt(path)
                self.assertEqual(result.returncode, 1, result.stdout)
                self.assertIn(named, result.stderr)
                self.assertIn(algorithm, result.stderr)

    def test_a_yanked_crate_is_refused(self):
        self.registry.publish_all()
        path = f"/index/{Registry.index_path('ostrel-sdk')}"
        entry = json.loads(self.registry.routes[path])
        entry["yanked"] = True
        self.registry.routes[path] = (json.dumps(entry) + "\n").encode()
        result = self.run_script()
        self.assertEqual(result.returncode, 1)
        self.assertIn("yanked", result.stderr)

    def test_a_pypi_release_without_a_wheel_is_refused(self):
        self.registry.publish_all()
        path = f"/pypi/pypi/ostrel/{VERSION}/json"
        document = json.loads(self.registry.routes[path])
        document["urls"] = [file for file in document["urls"] if file["packagetype"] == "sdist"]
        self.registry.routes[path] = json.dumps(document).encode()
        result = self.run_script()
        self.assertEqual(result.returncode, 1)
        self.assertIn("PyPI holds ['sdist']", result.stderr)

    def test_a_registry_that_does_not_answer_is_named_and_nothing_falls_back(self):
        arguments = self.registry.arguments(self.out)
        arguments[arguments.index("--crates-index-url") + 1] = self.hanging_up()
        result = self.run_script(arguments=arguments)
        self.assertEqual(result.returncode, 1)
        self.assertIn("crates.io index did not answer", result.stderr)
        self.assertFalse((self.out / "crates").exists())

    def test_a_body_that_ends_before_its_length_is_a_registry_that_did_not_answer_and_has_no_traceback(self):
        self.registry.publish_all()
        path = f"/crates/api/v1/crates/ostrel-sdk/{VERSION}/download"
        self.registry.truncated.add(path)
        result = self.run_script()
        self.assertEqual(result.returncode, 1)
        self.assertIn(f"crates.io did not answer {self.registry.url}{path}", result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_a_document_the_script_cannot_read_names_the_registry_that_served_it(self):
        npm_path = "/npm/@naharoo%2Fostrel-sdk/" + VERSION
        pypi_path = f"/pypi/pypi/ostrel/{VERSION}/json"
        index_path = f"/index/{Registry.index_path('ostrel-gateway-proto')}"
        for path, replacement, named in (
            (npm_path, lambda document: b"<html>", "npm answered a document"),
            (npm_path, lambda document: json.dumps({"version": VERSION}).encode(), "npm answered a document"),
            (pypi_path, lambda document: json.dumps({}).encode(), "PyPI answered a document"),
            (index_path, lambda document: b"{not json}\n", "crates.io index answered a document"),
        ):
            with self.subTest(path=path, named=named):
                self.registry = Registry()
                self.addCleanup(self.registry.close)
                self.registry.publish_all()
                self.registry.routes[path] = replacement(self.registry.routes[path])
                result = self.run_script()
                self.assertEqual(result.returncode, 1, result.stdout)
                self.assertIn(named, result.stderr)
                self.assertNotIn("Traceback", result.stderr)

    def test_what_an_earlier_run_left_is_not_part_of_this_one(self):
        self.registry.publish_all()
        for kind in ("crates", "npm", "python", "maven"):
            (self.out / kind).mkdir(parents=True)
            (self.out / kind / "stale").write_bytes(b"an earlier run")
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(list(self.out.rglob("stale")))

    def test_a_file_is_written_only_once_its_digest_matched_and_with_the_signature_and_digests_it_was_compared_with(self):
        self.registry.publish_all()
        jar = f"ostrel-testkit-{VERSION}.jar"
        base = f"/maven/io/github/naharoo/ostrel-testkit/{VERSION}/"
        self.registry.routes[base + jar] = b"other bytes"
        result = self.run_script()
        self.assertEqual(result.returncode, 1)
        written = self.out / "maven/io/github/naharoo/ostrel-testkit" / VERSION
        self.assertFalse((written / jar).exists())
        sdk = self.out / "maven/io/github/naharoo/ostrel-sdk" / VERSION
        names = [f"ostrel-sdk-{VERSION}.jar", f"ostrel-sdk-{VERSION}.pom"]
        self.assertEqual(
            sorted(path.name for path in sdk.iterdir()),
            sorted(names + [f"{name}.{suffix}" for name in names for suffix in ("asc", "md5", "sha1")]),
        )
        self.assertEqual((sdk / f"{names[0]}.asc").read_bytes(), b"signature")

    def test_an_artefact_listed_without_its_signature_is_refused_as_not_yet_published(self):
        self.registry.publish_all()
        base = f"/maven/io/github/naharoo/ostrel-testkit/{VERSION}/"
        del self.registry.routes[base + f"ostrel-testkit-{VERSION}.jar.asc"]
        result = self.run_script()
        self.assertEqual(result.returncode, 1)
        self.assertIn(f"ostrel-testkit-{VERSION}.jar.asc: HTTP 404", result.stderr)

    def test_a_listed_md5_that_is_not_the_md5_of_the_file_is_refused(self):
        self.registry.publish_all()
        base = f"/maven/io/github/naharoo/ostrel-testkit/{VERSION}/"
        self.registry.routes[base + f"ostrel-testkit-{VERSION}.pom.md5"] = b"0" * 32
        result = self.run_script()
        self.assertEqual(result.returncode, 1)
        self.assertIn("Maven Central served", result.stderr)
        self.assertIn("md5", result.stderr)

    def test_a_listed_file_without_a_digest_beside_it_is_refused(self):
        self.registry.publish_all()
        base = f"/maven/io/github/naharoo/ostrel-testkit/{VERSION}/"
        del self.registry.routes[base + f"ostrel-testkit-{VERSION}.pom.sha1"]
        result = self.run_script()
        self.assertEqual(result.returncode, 1)
        self.assertIn("Maven Central refused", result.stderr)
        self.assertIn(f"ostrel-testkit-{VERSION}.pom.sha1: HTTP 404", result.stderr)

    def maven_appearing_after(self, refusals):
        """Makes the Maven directories 404 for their first `refusals` listings, as a CDN that has not caught up does."""
        self.registry.publish_all()
        held = {path: body for path, body in self.registry.routes.items() if path.startswith("/maven/")}
        for path in held:
            del self.registry.routes[path]
        registry = self.registry
        handler = registry.server.RequestHandlerClass
        original = handler.do_GET
        listings = [0]
        first = f"/maven/io/github/naharoo/ostrel-sdk/{VERSION}/"

        def do_GET(request):
            if request.path == first:
                listings[0] += 1
                if listings[0] > refusals:
                    registry.routes.update(held)
            original(request)

        handler.do_GET = do_GET
        return listings

    def test_maven_central_serving_the_version_only_after_some_polls_is_waited_for(self):
        listings = self.maven_appearing_after(3)
        result = self.run_script(arguments=self.registry.arguments(self.out, polls=5))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(listings[0], 4)
        jar = self.out / "maven/io/github/naharoo/ostrel-testkit" / VERSION / f"ostrel-testkit-{VERSION}.jar"
        self.assertEqual(jar.read_bytes(), f"maven ostrel-testkit-{VERSION}.jar".encode())

    def test_maven_central_never_serving_the_version_fails_after_the_polls_naming_the_last_refusal(self):
        listings = self.maven_appearing_after(100)
        result = self.run_script(arguments=self.registry.arguments(self.out, polls=3))
        self.assertEqual(result.returncode, 1)
        self.assertEqual(listings[0], 3)
        self.assertIn("Maven Central refused", result.stderr)
        self.assertIn("HTTP 404", result.stderr)
        self.assertIn("after 3 polls", result.stderr)

    def test_a_digest_that_does_not_match_is_not_waited_for(self):
        self.registry.publish_all()
        base = f"/maven/io/github/naharoo/ostrel-sdk/{VERSION}/"
        self.registry.routes[base + f"ostrel-sdk-{VERSION}.jar"] = b"other bytes"
        result = self.run_script(arguments=self.registry.arguments(self.out, polls=3))
        self.assertEqual(result.returncode, 1)
        self.assertIn("Maven Central served", result.stderr)
        self.assertNotIn("polls", result.stderr)

    def test_without_polls_a_missing_directory_is_refused_at_the_first_listing(self):
        listings = self.maven_appearing_after(100)
        result = self.run_script()
        self.assertEqual(result.returncode, 1)
        self.assertEqual(listings[0], 1)
        self.assertNotIn("polls", result.stderr)


if __name__ == "__main__":
    unittest.main()
