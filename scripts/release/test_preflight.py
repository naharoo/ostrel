"""Tests of preflight.py against registries the test serves itself on local ports: what it asks, with what
credentials, what it says when a credential or a name is wrong, and that no secret is ever printed.
Run: python3 -I -m unittest discover -s scripts/release -p 'test_*.py'
"""

import base64
import io
import json
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

import preflight
from test_registry_state import StandInRegistry

VERSION = "0.1.0"
CRATES = ["ostrel-gateway-proto", "ostrel-codegen", "ostrel-sdk"]
ID_TOKEN = "github-id-token-jwt-abcdef"
MINTED = "minted-short-lived-secret"
CRATES_AUDIENCE_PATH = "/idtoken?api=1&audience=crates.io"
NPM_AUDIENCE_PATH = "/idtoken?api=1&audience=npm%3Aregistry.npmjs.org"


def json_body(value):
    return (200, json.dumps(value).encode())


def crates_routes(missing=(), exchange=None, revoke=(204, b"")):
    routes = {
        "POST /api/v1/trusted_publishing/tokens": exchange or json_body({"token": MINTED}),
        "DELETE /api/v1/trusted_publishing/tokens": revoke,
    }
    for name in CRATES:
        if name not in missing:
            routes[f"/api/v1/crates/{name}"] = json_body({"crate": {"name": name}})
    return routes


class CratesTest(unittest.TestCase):
    def check(self, routes):
        registry = StandInRegistry(routes)
        self.addCleanup(registry.close)
        self.registry = registry
        return preflight.check_crates(registry.url, ID_TOKEN, CRATES)

    def test_a_trusted_publisher_that_accepts_the_workflow_and_crates_that_exist_have_no_problem(self):
        problems, notes = self.check(crates_routes())

        self.assertEqual(problems, [])
        self.assertEqual(
            notes,
            ["crates.io: the trusted publisher accepts this workflow (the token it minted was revoked at once)"]
            + [f"crates.io: {name} exists" for name in CRATES],
        )

    def test_the_id_token_goes_to_the_exchange_only_and_the_minted_token_only_to_its_revocation(self):
        self.check(crates_routes())

        asked = list(zip(self.registry.asked, self.registry.headers, self.registry.bodies))
        exchange = [(method, path, body) for (method, path), _, body in asked if method == "POST"]
        self.assertEqual(
            exchange,
            [("POST", "/api/v1/trusted_publishing/tokens", json.dumps({"jwt": ID_TOKEN}).encode())],
        )
        revocations = [headers.get("authorization") for (method, _), headers, _ in asked if method == "DELETE"]
        self.assertEqual(revocations, [f"Bearer {MINTED}"])
        others = [headers.get("authorization") for (method, _), headers, _ in asked if method == "GET"]
        self.assertEqual(others, [None] * len(CRATES))

    def test_an_exchange_the_registry_refuses_is_reported(self):
        problems, notes = self.check(crates_routes(exchange=(400, b"no config")))

        self.assertEqual(
            problems,
            ["crates.io: no trusted publisher accepts this repository, workflow and environment (status 400)"],
        )
        self.assertEqual(len(notes), len(CRATES))

    def test_a_crate_that_does_not_exist_is_reported_as_a_first_publication_by_hand(self):
        problems, _ = self.check(crates_routes(missing=["ostrel-sdk"]))

        self.assertEqual(
            problems,
            [
                "crates.io: ostrel-sdk does not exist: trusted publishing cannot create a crate, "
                "so its first version is published by hand"
            ],
        )

    def test_a_token_that_cannot_be_revoked_is_a_note_that_it_expires_on_its_own(self):
        problems, notes = self.check(crates_routes(revoke=(500, b"")))

        self.assertEqual(problems, [])
        self.assertIn(
            "crates.io: the token minted for the check could not be revoked (status 500): it expires on its own",
            notes,
        )

    def test_nothing_that_is_printed_holds_a_token(self):
        for routes in (crates_routes(), crates_routes(exchange=(400, b"no config"))):
            problems, notes = self.check(routes)
            self.assertNotIn(MINTED, " ".join(problems + notes))
            self.assertNotIn(ID_TOKEN, " ".join(problems + notes))

    def test_an_unreadable_answer_is_a_problem_and_not_a_guess(self):
        routes = crates_routes()
        routes["/api/v1/crates/ostrel-codegen"] = (500, b"")

        problems, _ = self.check(routes)

        self.assertEqual(problems, ["crates.io: ostrel-codegen answered 500"])

    def test_a_registry_that_cannot_be_reached_is_a_problem(self):
        registry = StandInRegistry({})
        url = registry.url
        registry.close()

        problems, _ = preflight.check_crates(url, ID_TOKEN, CRATES)

        self.assertEqual(len(problems), 1)
        self.assertTrue(problems[0].startswith("crates.io: cannot be reached: "), problems)


NPM_PACKAGES = ["@naharoo/ostrel-sdk", "@naharoo/ostrel-testkit"]


def npm_routes(missing=(), refused=()):
    routes = {}
    for package in ("ostrel-sdk", "ostrel-testkit"):
        if package not in missing:
            routes[f"/@naharoo%2f{package}"] = json_body({"name": f"@naharoo/{package}"})
        routes[f"POST /-/npm/v1/oidc/token/exchange/package/%40naharoo%2F{package}"] = (
            (404, b"") if package in refused else json_body({"token": MINTED})
        )
    return routes


class NpmTest(unittest.TestCase):
    def check(self, routes):
        registry = StandInRegistry(routes)
        self.addCleanup(registry.close)
        self.registry = registry
        return preflight.check_npm(registry.url, ID_TOKEN, "naharoo", ["ostrel-sdk", "ostrel-testkit"])

    def test_packages_that_exist_and_trust_the_workflow_have_no_problem(self):
        problems, notes = self.check(npm_routes())

        self.assertEqual(problems, [])
        self.assertEqual(
            notes,
            [
                "npm: @naharoo/ostrel-sdk exists",
                "npm: the trusted publisher of @naharoo/ostrel-sdk accepts this workflow",
                "npm: @naharoo/ostrel-testkit exists",
                "npm: the trusted publisher of @naharoo/ostrel-testkit accepts this workflow",
            ],
        )

    def test_the_id_token_is_sent_as_a_bearer_to_each_exchange_and_nowhere_else(self):
        self.check(npm_routes())

        sent = [
            (method, path)
            for (method, path), headers in zip(self.registry.asked, self.registry.headers)
            if headers.get("authorization") == f"Bearer {ID_TOKEN}"
        ]
        self.assertEqual(
            sent,
            [
                ("POST", "/-/npm/v1/oidc/token/exchange/package/%40naharoo%2Fostrel-sdk"),
                ("POST", "/-/npm/v1/oidc/token/exchange/package/%40naharoo%2Fostrel-testkit"),
            ],
        )

    def test_a_package_that_does_not_exist_is_reported_as_a_first_publication_by_hand(self):
        problems, _ = self.check(npm_routes(missing=["ostrel-testkit"]))

        self.assertEqual(
            problems,
            [
                "npm: @naharoo/ostrel-testkit does not exist: trusted publishing cannot create a package, "
                "so its first version is published by hand"
            ],
        )

    def test_an_exchange_the_registry_refuses_is_reported(self):
        problems, _ = self.check(npm_routes(refused=["ostrel-sdk"]))

        self.assertEqual(
            problems,
            ["npm: the trusted publisher of @naharoo/ostrel-sdk does not accept this workflow (status 404)"],
        )

    def test_a_201_with_the_token_is_acceptance_because_that_is_what_the_registry_answers(self):
        # registry.npmjs.org answers a successful exchange with 201 Created, measured by the first release;
        # reading only 200 as acceptance failed a release whose publisher had accepted the workflow.
        routes = npm_routes()
        for package in ("ostrel-sdk", "ostrel-testkit"):
            routes[f"POST /-/npm/v1/oidc/token/exchange/package/%40naharoo%2F{package}"] = (
                201,
                json.dumps({"token": MINTED}).encode(),
            )

        problems, notes = self.check(routes)

        self.assertEqual(problems, [])
        self.assertIn("npm: the trusted publisher of @naharoo/ostrel-sdk accepts this workflow", notes)
        self.assertIn("npm: the trusted publisher of @naharoo/ostrel-testkit accepts this workflow", notes)

    def test_a_success_without_a_token_is_still_a_refusal(self):
        routes = npm_routes()
        routes["POST /-/npm/v1/oidc/token/exchange/package/%40naharoo%2Fostrel-sdk"] = (201, b"{}")

        problems, _ = self.check(routes)

        self.assertEqual(
            problems,
            ["npm: the trusted publisher of @naharoo/ostrel-sdk does not accept this workflow (status 201)"],
        )

    def test_nothing_that_is_printed_holds_a_token(self):
        for routes in (npm_routes(), npm_routes(refused=["ostrel-sdk"])):
            problems, notes = self.check(routes)
            self.assertNotIn(MINTED, " ".join(problems + notes))
            self.assertNotIn(ID_TOKEN, " ".join(problems + notes))


def pypi_routes(exists=False, releases=()):
    if not exists:
        return {}
    return {"/pypi/ostrel/json": json_body({"releases": {version: [] for version in releases}})}


class PypiTest(unittest.TestCase):
    def check(self, routes):
        registry = StandInRegistry(routes)
        self.addCleanup(registry.close)
        return preflight.check_pypi(registry.url, "ostrel")

    def test_a_free_name_is_a_note_that_the_pending_publisher_makes_it(self):
        problems, notes = self.check(pypi_routes())

        self.assertEqual(problems, [])
        self.assertEqual(
            notes,
            ["pypi: ostrel is free: the pending trusted publisher creates it at the first upload"],
        )

    def test_a_project_that_exists_is_a_note_that_its_publisher_cannot_be_read(self):
        problems, notes = self.check(pypi_routes(exists=True, releases=["0.0.1"]))

        self.assertEqual(problems, [])
        self.assertEqual(
            notes,
            ["pypi: ostrel exists with releases 0.0.1: that it is yours, and its trusted publisher, are not readable from here"],
        )


def central_routes(published=False):
    path = "/api/v1/publisher/published?namespace=io.github.naharoo&name=ostrel-sdk&version=0.1.0"
    return {path: (200, b"true" if published else b"false")}


class CentralTest(unittest.TestCase):
    def check(self, routes):
        registry = StandInRegistry(routes)
        self.addCleanup(registry.close)
        self.registry = registry
        return preflight.check_central(registry.url, "portal-user", "portal-pass", "io.github.naharoo", "ostrel-sdk", VERSION)

    def test_credentials_the_portal_accepts_have_no_problem(self):
        problems, notes = self.check(central_routes())

        self.assertEqual(problems, [])
        self.assertEqual(notes, ["maven central: the Portal accepts the token; io.github.naharoo:ostrel-sdk 0.1.0 is not published"])

    def test_a_published_answer_in_json_or_as_text_is_read_either_way(self):
        path = "/api/v1/publisher/published?namespace=io.github.naharoo&name=ostrel-sdk&version=0.1.0"
        for body, published in [
            (b"true", True),
            (b'{"published": true}', True),
            (b'{"published": false}', False),
            (b"false", False),
        ]:
            _, notes = self.check({path: (200, body)})

            self.assertEqual(notes[0].endswith("already published"), published, body)

    def test_the_credentials_are_sent_as_a_bearer_of_user_and_password(self):
        self.check(central_routes())

        expected = "Bearer " + base64.b64encode(b"portal-user:portal-pass").decode()
        self.assertEqual([headers.get("authorization") for headers in self.registry.headers], [expected])

    def test_a_refused_token_is_reported(self):
        path = "/api/v1/publisher/published?namespace=io.github.naharoo&name=ostrel-sdk&version=0.1.0"

        problems, _ = self.check({path: (401, b"")})

        self.assertEqual(problems, ["maven central: the Portal refuses the token (status 401)"])


@unittest.skipUnless(shutil.which("gpg"), "gpg is not installed")
class SigningKeyTest(unittest.TestCase):
    def make_key(self, passphrase):
        home = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, home)
        Path(home).chmod(0o700)
        subprocess.run(
            ["gpg", "--homedir", home, "--batch", "--quiet", "--pinentry-mode", "loopback",
             "--passphrase", passphrase, "--quick-generate-key", "Ostrel test <test@ostrel.invalid>",
             "rsa2048", "sign", "never"],
            check=True,
        )
        return subprocess.run(
            ["gpg", "--homedir", home, "--batch", "--quiet", "--pinentry-mode", "loopback",
             "--passphrase", passphrase, "--armor", "--export-secret-keys"],
            check=True, capture_output=True, text=True,
        ).stdout

    def test_a_key_that_signs_with_its_passphrase_has_no_problem(self):
        key = self.make_key("a real passphrase")

        problems, notes = preflight.check_signing_key(key, "a real passphrase")

        self.assertEqual(problems, [])
        self.assertEqual(len(notes), 1)
        self.assertTrue(notes[0].startswith("signing key: signs with its passphrase, "), notes)

    def test_a_wrong_passphrase_is_reported_without_printing_either(self):
        key = self.make_key("a real passphrase")

        problems, _ = preflight.check_signing_key(key, "not that one")

        self.assertEqual(problems, ["signing key: it cannot sign with the passphrase given"])

    def test_text_that_is_not_a_key_is_reported(self):
        problems, _ = preflight.check_signing_key("not a key", "")

        self.assertEqual(problems, ["signing key: it holds no secret key that can be imported"])

    def test_the_expiry_of_a_key_is_read_from_the_colon_listing(self):
        past = "sec:u:3072:1:AAAAAAAAAAAAAAAA:1000000000:1100000000::u:::scESC:::+:::23::0:\n"
        future = "sec:u:3072:1:AAAAAAAAAAAAAAAA:1000000000:9999999999::u:::scESC:::+:::23::0:\n"
        never = "sec:u:3072:1:AAAAAAAAAAAAAAAA:1000000000:::u:::scESC:::+:::23::0:\n"

        self.assertEqual(preflight.expiry_problem(past, now=1_700_000_000), "signing key: it expired on 2004-11-09")
        self.assertIsNone(preflight.expiry_problem(future, now=1_700_000_000))
        self.assertIsNone(preflight.expiry_problem(never, now=1_700_000_000))


class MainTest(unittest.TestCase):
    def run_main(self, routes_by_registry, environment, extra=()):
        registries = {name: StandInRegistry(routes) for name, routes in routes_by_registry.items()}
        self.stand_ins = registries
        for registry in registries.values():
            self.addCleanup(registry.close)
        arguments = ["check", VERSION]
        for name in ("crates", "npm", "pypi", "central"):
            arguments += [f"--{name}-url", registries[name].url]
        arguments += list(extra)
        environment = dict(environment)
        environment["ACTIONS_ID_TOKEN_REQUEST_URL"] = registries["github"].url + "/idtoken?api=1"
        out, err = io.StringIO(), io.StringIO()
        status = preflight.main(arguments, environment, out, err)
        return status, out.getvalue(), err.getvalue()

    def registries(self):
        github = {
            CRATES_AUDIENCE_PATH: json_body({"value": ID_TOKEN}),
            NPM_AUDIENCE_PATH: json_body({"value": ID_TOKEN}),
        }
        return {
            "github": github,
            "crates": crates_routes(),
            "npm": npm_routes(),
            "pypi": pypi_routes(),
            "central": central_routes(),
        }

    def environment(self):
        return {
            "ACTIONS_ID_TOKEN_REQUEST_TOKEN": "request-secret",
            "CENTRAL_USERNAME": "portal-user",
            "CENTRAL_PASSWORD": "portal-pass",
        }

    def test_everything_in_order_passes_and_prints_no_secret(self):
        status, out, err = self.run_main(self.registries(), self.environment(), ["--skip-signing-key"])

        self.assertEqual(status, 0, err)
        for secret in (ID_TOKEN, MINTED, "request-secret", "portal-pass"):
            self.assertNotIn(secret, out + err)
        self.assertIn("preflight: every credential and every name is in order", out)

    def test_the_request_token_of_the_job_is_what_asks_github_for_each_id_token(self):
        self.run_main(self.registries(), self.environment(), ["--skip-signing-key"])

        github = self.stand_ins["github"]
        self.assertEqual(
            list(zip(github.asked, [headers.get("authorization") for headers in github.headers])),
            [
                (("GET", CRATES_AUDIENCE_PATH), "Bearer request-secret"),
                (("GET", NPM_AUDIENCE_PATH), "Bearer request-secret"),
            ],
        )

    def test_every_problem_is_reported_not_only_the_first(self):
        registries = self.registries()
        registries["crates"] = crates_routes(exchange=(400, b""))
        registries["npm"] = npm_routes(refused=["ostrel-sdk"])

        status, out, err = self.run_main(registries, self.environment(), ["--skip-signing-key"])

        self.assertEqual(status, 1)
        self.assertIn("crates.io: no trusted publisher accepts this repository, workflow and environment (status 400)", err)
        self.assertIn("npm: the trusted publisher of @naharoo/ostrel-sdk does not accept this workflow (status 404)", err)
        for secret in (ID_TOKEN, MINTED, "request-secret"):
            self.assertNotIn(secret, out + err)

    def test_an_id_token_github_refuses_to_give_is_a_problem_of_both_registries_that_need_it(self):
        registries = self.registries()
        registries["github"] = {}

        status, _, err = self.run_main(registries, self.environment(), ["--skip-signing-key"])

        self.assertEqual(status, 1)
        self.assertIn("preflight: GitHub gave no OIDC token for the audience crates.io (status 404)", err)
        self.assertIn("preflight: GitHub gave no OIDC token for the audience npm:registry.npmjs.org (status 404)", err)

    def test_a_job_without_the_right_to_ask_for_an_id_token_is_reported_by_name_and_nothing_is_asked(self):
        environment = self.environment()
        del environment["ACTIONS_ID_TOKEN_REQUEST_TOKEN"]

        status, _, err = self.run_main(self.registries(), environment, ["--skip-signing-key"])

        self.assertEqual(status, 1)
        self.assertIn("preflight: ACTIONS_ID_TOKEN_REQUEST_TOKEN is not set: the job needs id-token: write", err)

    def test_a_credential_that_is_not_set_is_reported_by_name(self):
        environment = self.environment()
        del environment["CENTRAL_PASSWORD"]

        status, _, err = self.run_main(self.registries(), environment, ["--skip-signing-key"])

        self.assertEqual(status, 1)
        self.assertIn("preflight: CENTRAL_PASSWORD is not set", err)


if __name__ == "__main__":
    unittest.main()
