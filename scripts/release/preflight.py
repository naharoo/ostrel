"""Reads every registry, and checks the signing key locally, before anything is published, so that a wrong
credential or a taken name is a failed check and not a version number burnt.

It publishes nothing anywhere. crates.io and npm hold no stored credential, so what is checked is the exchange
that publishing will make: the OIDC token of the job is offered to each registry and a short-lived token comes back
only if a trusted publisher names this repository, the workflow and the environment. That token is never used,
never printed, and, for crates.io, revoked at once. The other registries are asked what any reader may ask. It
prints every problem it finds, not the first, and never a secret.

Usage: preflight.py [--crates-url URL] [--npm-url URL] [--pypi-url URL] [--central-url URL] [--skip-signing-key]
                    check VERSION
Reads ACTIONS_ID_TOKEN_REQUEST_URL and ACTIONS_ID_TOKEN_REQUEST_TOKEN (a job with `id-token: write` has them),
CENTRAL_USERNAME and CENTRAL_PASSWORD, and for the signing key OSTREL_SIGNING_KEY (an armoured private key) and
OSTREL_SIGNING_PASSWORD (its passphrase, which may be empty). Exits 0 when everything is in order, 1 when not.
"""

import argparse
import base64
import datetime
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

DEFAULT_URLS = {
    "crates": "https://crates.io",
    "npm": "https://registry.npmjs.org",
    "pypi": "https://pypi.org",
    "central": "https://central.sonatype.com",
}
CRATES = ["ostrel-gateway-proto", "ostrel-codegen", "ostrel-sdk"]
NPM_SCOPE = "naharoo"
NPM_PACKAGES = ["ostrel-sdk", "ostrel-testkit"]
PYPI_NAME = "ostrel"
MAVEN_GROUP = "io.github.naharoo"
MAVEN_ARTIFACT = "ostrel-sdk"
TIMEOUT_SECONDS = 60


class CannotReach(Exception):
    pass


def _request(url, authorization=None, method="GET", body=None):
    headers = {"User-Agent": "ostrel-release-preflight"}
    if authorization is not None:
        headers["Authorization"] = authorization
    data = None
    if body is not None:
        data = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    request = urllib.request.Request(url, headers=headers, method=method, data=data)
    try:
        with urllib.request.urlopen(request, timeout=TIMEOUT_SECONDS) as response:
            return response.status, response.read()
    except urllib.error.HTTPError as error:
        error.close()
        return error.code, b""
    except (urllib.error.URLError, TimeoutError) as error:
        raise CannotReach(str(error.reason if hasattr(error, "reason") else error)) from error


def _get(url, authorization=None):
    return _request(url, authorization)


def _json(body):
    try:
        return json.loads(body)
    except ValueError:
        return None


def github_id_token(request_url, request_token, audience):
    """The OIDC token GitHub gives this job for an audience, or the problem; the token is never printed."""
    separator = "&" if "?" in request_url else "?"
    url = f"{request_url}{separator}audience={urllib.parse.quote(audience, safe='')}"
    try:
        status, body = _get(url, authorization=f"Bearer {request_token}")
    except CannotReach as error:
        return None, f"GitHub cannot be reached for an OIDC token for the audience {audience}: {error}"
    value = (_json(body) or {}).get("value") if status == 200 else None
    if not value:
        return None, f"GitHub gave no OIDC token for the audience {audience} (status {status})"
    return value, None


def check_crates(base, id_token, names):
    """The exchange the crates.io action makes: the OIDC token for a token of a trusted publisher, which is revoked."""
    problems, notes = [], []
    try:
        status, body = _request(f"{base}/api/v1/trusted_publishing/tokens", method="POST", body={"jwt": id_token})
        minted = (_json(body) or {}).get("token") if status == 200 else None
        if not minted:
            problems.append(
                f"crates.io: no trusted publisher accepts this repository, workflow and environment (status {status})"
            )
        else:
            status, _ = _request(
                f"{base}/api/v1/trusted_publishing/tokens", authorization=f"Bearer {minted}", method="DELETE"
            )
            if status in (200, 204):
                notes.append(
                    "crates.io: the trusted publisher accepts this workflow (the token it minted was revoked at once)"
                )
            else:
                notes.append("crates.io: the trusted publisher accepts this workflow")
                notes.append(
                    f"crates.io: the token minted for the check could not be revoked (status {status}): "
                    "it expires on its own"
                )
        for name in names:
            status, _ = _get(f"{base}/api/v1/crates/{name}")
            if status == 200:
                notes.append(f"crates.io: {name} exists")
            elif status == 404:
                problems.append(
                    f"crates.io: {name} does not exist: trusted publishing cannot create a crate, "
                    "so its first version is published by hand"
                )
            else:
                problems.append(f"crates.io: {name} answered {status}")
    except CannotReach as error:
        problems.append(f"crates.io: cannot be reached: {error}")
    return problems, notes


def check_npm(base, id_token, scope, names):
    """The exchange the npm CLI makes for each package: the OIDC token for a token of the package's trusted publisher."""
    problems, notes = [], []
    try:
        for name in names:
            package = f"@{scope}/{name}"
            status, _ = _get(f"{base}/@{scope}%2f{name}")
            if status == 404:
                problems.append(
                    f"npm: {package} does not exist: trusted publishing cannot create a package, "
                    "so its first version is published by hand"
                )
                continue
            if status != 200:
                problems.append(f"npm: {package} answered {status}")
                continue
            notes.append(f"npm: {package} exists")
            exchange = f"{base}/-/npm/v1/oidc/token/exchange/package/{urllib.parse.quote(package, safe='')}"
            status, body = _request(exchange, authorization=f"Bearer {id_token}", method="POST")
            # registry.npmjs.org answers a successful exchange with 201 Created (measured by the first release).
            if status in (200, 201) and (_json(body) or {}).get("token"):
                notes.append(f"npm: the trusted publisher of {package} accepts this workflow")
            else:
                problems.append(f"npm: the trusted publisher of {package} does not accept this workflow (status {status})")
    except CannotReach as error:
        problems.append(f"npm: cannot be reached: {error}")
    return problems, notes


def check_pypi(base, name):
    try:
        status, body = _get(f"{base}/pypi/{name}/json")
    except CannotReach as error:
        return [f"pypi: cannot be reached: {error}"], []
    if status == 404:
        return [], [f"pypi: {name} is free: the pending trusted publisher creates it at the first upload"]
    if status != 200:
        return [f"pypi: {name} answered {status}"], []
    releases = sorted((_json(body) or {}).get("releases", {})) or ["none"]
    return [], [
        f"pypi: {name} exists with releases {', '.join(releases)}: that it is yours, and its trusted publisher, are not readable from here"
    ]


def check_central(base, username, password, group, artifact, version):
    token = base64.b64encode(f"{username}:{password}".encode()).decode()
    query = urllib.parse.urlencode({"namespace": group, "name": artifact, "version": version})
    try:
        status, body = _get(f"{base}/api/v1/publisher/published?{query}", authorization=f"Bearer {token}")
    except CannotReach as error:
        return [f"maven central: cannot be reached: {error}"], []
    if status in (401, 403):
        return [f"maven central: the Portal refuses the token (status {status})"], []
    if status != 200:
        return [f"maven central: the Portal answered {status}"], []
    answer = _json(body)
    published = (
        answer.get("published") is True if isinstance(answer, dict) else body.strip().lower() == b"true"
    )
    return [], [
        f"maven central: the Portal accepts the token; {group}:{artifact} {version} is "
        + ("already published" if published else "not published")
    ]


def expiry_problem(listing, now=None):
    """The problem of a key whose first `sec` line of the colon listing names an expiry that has passed."""
    now = time.time() if now is None else now
    for line in listing.splitlines():
        fields = line.split(":")
        if fields[0] == "sec" and len(fields) > 6 and fields[6]:
            expires = int(fields[6])
            if expires < now:
                day = datetime.datetime.fromtimestamp(expires, datetime.timezone.utc).strftime("%Y-%m-%d")
                return f"signing key: it expired on {day}"
            return None
    return None


def check_signing_key(key, passphrase):
    """Imports the key into a keyring of its own, and signs and verifies a file with its passphrase, as the release does."""
    home = tempfile.mkdtemp()
    try:
        os.chmod(home, 0o700)
        gpg = ["gpg", "--homedir", home, "--batch", "--quiet", "--pinentry-mode", "loopback"]
        imported = subprocess.run(gpg + ["--import"], input=key, capture_output=True, text=True)
        listing = subprocess.run(
            gpg + ["--list-secret-keys", "--with-colons"], capture_output=True, text=True
        ).stdout
        if imported.returncode != 0 or not any(line.startswith("sec:") for line in listing.splitlines()):
            return ["signing key: it holds no secret key that can be imported"], []
        expired = expiry_problem(listing)
        if expired:
            return [expired], []
        target = Path(home) / "payload"
        target.write_text("ostrel preflight\n")
        signed = subprocess.run(
            gpg + ["--passphrase-fd", "0", "--armor", "--detach-sign", "--output", str(target) + ".asc", str(target)],
            input=passphrase + "\n", capture_output=True, text=True,
        )
        verified = subprocess.run(
            gpg + ["--verify", str(target) + ".asc", str(target)], capture_output=True, text=True
        )
        if signed.returncode != 0 or verified.returncode != 0:
            return ["signing key: it cannot sign with the passphrase given"], []
        fingerprint = next(
            (line.split(":")[9] for line in listing.splitlines() if line.startswith("fpr:")), "unknown"
        )
        return [], [f"signing key: signs with its passphrase, fingerprint {fingerprint}"]
    finally:
        shutil.rmtree(home, ignore_errors=True)


def main(argv, environment, out, err):
    parser = argparse.ArgumentParser(prog="preflight.py")
    for name, default in DEFAULT_URLS.items():
        parser.add_argument(f"--{name}-url", default=default)
    parser.add_argument("--skip-signing-key", action="store_true")
    parser.add_argument("command", choices=["check"])
    parser.add_argument("version")
    arguments = parser.parse_args(argv)

    needed = ["CENTRAL_USERNAME", "CENTRAL_PASSWORD"]
    if not arguments.skip_signing_key:
        needed.append("OSTREL_SIGNING_KEY")
    problems, notes = [], []
    missing = [name for name in needed if not environment.get(name)]
    for name in missing:
        problems.append(f"{name} is not set")
    request_url = environment.get("ACTIONS_ID_TOKEN_REQUEST_URL")
    request_token = environment.get("ACTIONS_ID_TOKEN_REQUEST_TOKEN")
    for name, value in (("ACTIONS_ID_TOKEN_REQUEST_URL", request_url), ("ACTIONS_ID_TOKEN_REQUEST_TOKEN", request_token)):
        if not value:
            problems.append(f"{name} is not set: the job needs id-token: write")
    if problems:
        for problem in problems:
            print(f"preflight: {problem}", file=err)
        return 1

    checks = []
    tokens = {}
    for audience in ("crates.io", "npm:registry.npmjs.org"):
        tokens[audience], problem = github_id_token(request_url, request_token, audience)
        if problem:
            problems.append(problem)
    if tokens["crates.io"]:
        checks.append(check_crates(arguments.crates_url, tokens["crates.io"], CRATES))
    if tokens["npm:registry.npmjs.org"]:
        checks.append(check_npm(arguments.npm_url, tokens["npm:registry.npmjs.org"], NPM_SCOPE, NPM_PACKAGES))
    checks.append(check_pypi(arguments.pypi_url, PYPI_NAME))
    checks.append(
        check_central(
            arguments.central_url, environment["CENTRAL_USERNAME"], environment["CENTRAL_PASSWORD"],
            MAVEN_GROUP, MAVEN_ARTIFACT, arguments.version,
        )
    )
    if not arguments.skip_signing_key:
        checks.append(check_signing_key(environment["OSTREL_SIGNING_KEY"], environment.get("OSTREL_SIGNING_PASSWORD", "")))
    for found, said in checks:
        problems += found
        notes += said
    for note in notes:
        print(f"preflight: {note}", file=out)
    for problem in problems:
        print(f"preflight: {problem}", file=err)
    if problems:
        return 1
    print("preflight: every credential and every name is in order", file=out)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:], os.environ, sys.stdout, sys.stderr))
