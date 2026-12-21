"""Waiting for a published port to answer, against listeners that answer, close or differ."""

from __future__ import annotations

import socketserver
import threading
from typing import TYPE_CHECKING

import pytest

from ostrel.testkit._reach import PortNotAnsweringError, http_answer, until_answering
from support.poll_clock import ManualClock

if TYPE_CHECKING:
    from collections.abc import Callable, Iterator


class Probes:
    """`refusals` unanswered attempts on each port, then answers; `never` ports never answer."""

    def __init__(self, refusals: int, never: tuple[int, ...] = ()) -> None:
        self.refusals = refusals
        self.never = never
        self.attempts: list[str] = []

    def __call__(self, host: str, port: int) -> str | None:
        address = f"{host}:{port}"
        before = self.attempts.count(address)
        self.attempts.append(address)
        if port not in self.never and before >= self.refusals:
            return None
        return f"refused {before + 1}"


def test_each_port_is_waited_on_in_turn_until_it_answers() -> None:
    clock = ManualClock()
    probe = Probes(3)

    until_answering("h", (1, 2), probe=probe, clock=clock, within=7.0)

    assert probe.attempts == ["h:1"] * 4 + ["h:2"] * 4
    assert clock.pauses == 6


def test_a_port_that_never_answers_fails_naming_it_and_what_its_last_attempt_found() -> None:
    with pytest.raises(PortNotAnsweringError) as raised:
        until_answering("h", (1, 2), probe=Probes(0, (2,)), clock=ManualClock(), within=7.0)

    assert str(raised.value) == (
        "the published port h:2 gave no reply within 7.0 s; the last attempt found: refused 281"
    )


def test_both_ports_share_one_bound() -> None:
    clock = ManualClock()

    with pytest.raises(PortNotAnsweringError):
        until_answering("h", (1, 2), probe=Probes(100, (2,)), clock=clock, within=7.0)

    assert clock.pauses == 280


class _Listener(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True

    def __init__(self, behaviour: Callable[[socketserver.BaseRequestHandler], None]) -> None:
        class Handler(socketserver.BaseRequestHandler):
            def handle(self) -> None:
                behaviour(self)

        super().__init__(("127.0.0.1", 0), Handler)

    @property
    def port(self) -> int:
        return int(self.server_address[1])


def _listening(behaviour: Callable[[socketserver.BaseRequestHandler], None]) -> Iterator[int]:
    listener = _Listener(behaviour)
    threading.Thread(target=listener.serve_forever, daemon=True).start()
    yield listener.port
    listener.shutdown()
    listener.server_close()


@pytest.fixture
def answers() -> Iterator[int]:
    def behave(handler: socketserver.BaseRequestHandler) -> None:
        handler.request.recv(1)
        handler.request.sendall(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n")

    yield from _listening(behave)


@pytest.fixture
def closes() -> Iterator[int]:
    yield from _listening(lambda _handler: None)


@pytest.fixture
def says_something_else() -> Iterator[int]:
    def behave(handler: socketserver.BaseRequestHandler) -> None:
        handler.request.recv(1)
        handler.request.sendall(b"SSH-2.0-OpenSSH\r\n")

    yield from _listening(behave)


def test_a_status_line_of_any_status_is_an_answer(answers: int) -> None:
    assert http_answer("127.0.0.1", answers) is None


def test_a_port_that_accepts_and_closes_without_a_word_is_no_answer(closes: int) -> None:
    assert http_answer("127.0.0.1", closes) == "the connection was closed without a reply"


def test_something_that_is_not_http_is_no_answer(says_something_else: int) -> None:
    assert http_answer("127.0.0.1", says_something_else) == (
        "answered with something that is not HTTP: SSH-2.0"
    )


def test_a_port_nothing_can_be_connected_to_is_no_answer() -> None:
    found = http_answer("127.0.0.1", 0)

    assert found is not None
    assert found.startswith(("ConnectionRefusedError: ", "OSError: "))
