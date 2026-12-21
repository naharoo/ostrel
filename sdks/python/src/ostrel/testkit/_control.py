"""The control port of a node: where a test pushes the contracts it calls."""

from __future__ import annotations

import http.client
from collections.abc import Callable
from dataclasses import dataclass
from http import HTTPStatus

from ostrel.testkit._contract import contract_package, push_request_body

PUSH_PATH = "/api/v1/contracts:push"

HTTP_BOUND = 30.0
"""How long a request to the control port may take before the push fails; it never decides what
the node does."""


@dataclass(frozen=True)
class HttpAnswer:
    status: int
    body: bytes


Post = Callable[[str, int, str, bytes], HttpAnswer]


def http_post(host: str, port: int, path: str, body: bytes) -> HttpAnswer:
    """Posts `body` as JSON and answers the status and the body, whatever the status is."""
    connection = http.client.HTTPConnection(host, port, timeout=HTTP_BOUND)
    try:
        connection.request("POST", path, body, {"Content-Type": "application/json"})
        answer = connection.getresponse()
        return HttpAnswer(answer.status, answer.read())
    finally:
        connection.close()


class ControlError(Exception):
    """A request to the control port that did not succeed."""


class ControlUnreachableError(ControlError):
    def __init__(self, host: str, port: int, error: OSError) -> None:
        super().__init__(f"the control port at {host}:{port} cannot be reached: {error}")


class PushRejectedError(ControlError):
    def __init__(self, host: str, port: int, package: str, status: int, body: str) -> None:
        super().__init__(
            f"the control port at {host}:{port} refused the push of `{package}` with status "
            f"{status}: {body}"
        )
        self.package = package
        self.status = status
        self.body = body


@dataclass(frozen=True)
class Pushed:
    """A contract the control port took."""

    package: str
    answer: str


class ControlPort:
    """The control port of one node."""

    def __init__(self, host: str, port: int, post: Post = http_post) -> None:
        self._host = host
        self._port = port
        self._post = post

    def push(
        self, descriptor_set: bytes, *, package: str | None = None, force: bool = False
    ) -> Pushed:
        """Pushes the contract `descriptor_set` holds, under `package` or the package of its
        services."""
        named = package if package is not None else contract_package(descriptor_set)
        body = push_request_body(descriptor_set, named, force=force)
        try:
            answer = self._post(self._host, self._port, PUSH_PATH, body)
        except OSError as error:
            raise ControlUnreachableError(self._host, self._port, error) from error
        text = answer.body.decode("utf-8", errors="replace")
        if not HTTPStatus.OK <= answer.status < HTTPStatus.MULTIPLE_CHOICES:
            raise PushRejectedError(self._host, self._port, named, answer.status, text)
        return Pushed(named, text)
