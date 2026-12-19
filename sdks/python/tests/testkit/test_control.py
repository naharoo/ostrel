"""The control port of a node: a contract pushed through it, and the HTTP it is pushed with."""

from __future__ import annotations

import base64
import json
import socket
import threading
from dataclasses import dataclass, field
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import TYPE_CHECKING

import pytest

from ostrel.testkit import (
    ControlPort,
    ControlUnreachableError,
    HttpAnswer,
    NoServiceError,
    PushRejectedError,
    Pushed,
    http_post,
)
from support.descriptor_sets import descriptor_set, file_of

if TYPE_CHECKING:
    from collections.abc import Iterator

ORDERS = descriptor_set(file_of("acme/orders/v1/orders.proto", "acme.orders.v1", "Orders"))


@dataclass
class FakePost:
    answer: HttpAnswer = field(default_factory=lambda: HttpAnswer(200, b'{"changed":true}'))
    refusal: OSError | None = None
    sent: list[tuple[str, int, str, bytes]] = field(default_factory=list)

    def __call__(self, host: str, port: int, path: str, body: bytes) -> HttpAnswer:
        self.sent.append((host, port, path, body))
        if self.refusal is not None:
            raise self.refusal
        return self.answer


def test_a_push_posts_the_contract_to_the_push_endpoint_of_the_port() -> None:
    post = FakePost()

    pushed = ControlPort("127.0.0.1", 4242, post).push(ORDERS)

    [(host, port, path, body)] = post.sent
    assert (host, port, path) == ("127.0.0.1", 4242, "/api/v1/contracts:push")
    assert json.loads(body) == {
        "package": "acme.orders.v1",
        "descriptor_set": base64.b64encode(ORDERS).decode("ascii"),
        "force": False,
    }
    assert pushed == Pushed("acme.orders.v1", '{"changed":true}')


def test_a_push_names_the_package_when_it_is_given_and_forces_when_asked() -> None:
    post = FakePost()

    pushed = ControlPort("127.0.0.1", 4242, post).push(ORDERS, package="acme.other.v1", force=True)

    body = json.loads(post.sent[0][3])
    assert (body["package"], body["force"]) == ("acme.other.v1", True)
    assert pushed.package == "acme.other.v1"


def test_a_descriptor_set_with_no_contract_is_refused_before_anything_is_sent() -> None:
    post = FakePost()

    with pytest.raises(NoServiceError):
        ControlPort("127.0.0.1", 4242, post).push(descriptor_set(file_of("a.proto", "acme.a.v1")))

    assert post.sent == []


def test_a_push_the_port_refuses_raises_with_the_status_and_what_the_port_said() -> None:
    post = FakePost(answer=HttpAnswer(409, b'{"title":"revision conflict"}'))

    with pytest.raises(PushRejectedError) as raised:
        ControlPort("127.0.0.1", 4242, post).push(ORDERS)

    assert str(raised.value) == (
        "the control port at 127.0.0.1:4242 refused the push of `acme.orders.v1` with status 409: "
        '{"title":"revision conflict"}'
    )
    assert (raised.value.status, raised.value.body) == (409, '{"title":"revision conflict"}')


def test_a_control_port_nobody_answers_on_raises_naming_it_and_the_cause() -> None:
    post = FakePost(refusal=ConnectionRefusedError(111, "Connection refused"))

    with pytest.raises(ControlUnreachableError) as raised:
        ControlPort("127.0.0.1", 4242, post).push(ORDERS)

    assert str(raised.value) == (
        "the control port at 127.0.0.1:4242 cannot be reached: [Errno 111] Connection refused"
    )


@dataclass
class Request:
    method: str
    path: str
    content_type: str | None
    body: bytes


class RecordingServer:
    def __init__(self, status: int, body: bytes) -> None:
        self.requests: list[Request] = []
        requests = self.requests

        class Handler(BaseHTTPRequestHandler):
            def do_POST(self) -> None:  # noqa: N802
                length = int(self.headers["Content-Length"])
                requests.append(
                    Request(
                        self.command,
                        self.path,
                        self.headers["Content-Type"],
                        self.rfile.read(length),
                    )
                )
                self.send_response(status)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, format: str, *args: object) -> None:  # noqa: A002
                return

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    def __enter__(self) -> RecordingServer:
        self.thread.start()
        return self

    def __exit__(self, *_exit: object) -> None:
        self.server.shutdown()
        self.server.server_close()
        self.thread.join()


def test_http_post_sends_a_json_post_and_answers_the_status_and_the_body() -> None:
    with RecordingServer(200, b'{"ok":1}') as server:
        answer = http_post("127.0.0.1", server.port, "/api/v1/contracts:push", b'{"a":1}')

    assert answer == HttpAnswer(200, b'{"ok":1}')
    assert server.requests == [
        Request("POST", "/api/v1/contracts:push", "application/json", b'{"a":1}')
    ]


def test_http_post_answers_a_refusal_as_an_answer_and_does_not_raise() -> None:
    with RecordingServer(422, b"no") as server:
        answer = http_post("127.0.0.1", server.port, "/x", b"{}")

    assert answer == HttpAnswer(422, b"no")


@pytest.fixture
def nobody_listens() -> Iterator[int]:
    held = socket.socket()
    held.bind(("127.0.0.1", 0))
    try:
        yield int(held.getsockname()[1])
    finally:
        held.close()


def test_http_post_to_a_port_nobody_listens_on_raises_an_oserror(nobody_listens: int) -> None:
    with pytest.raises(OSError, match="refused|Connection"):
        http_post("127.0.0.1", nobody_listens, "/x", b"{}")
