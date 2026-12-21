"""Waiting until a published port answers: reachability after the ready line, never readiness."""

from __future__ import annotations

import socket
import time
from typing import TYPE_CHECKING, Protocol

if TYPE_CHECKING:
    from collections.abc import Callable

HTTP = b"HTTP/1."
ATTEMPT_SECONDS = 0.5
PAUSE_SECONDS = 0.025


class PollClock(Protocol):
    """The time a wait for a condition is bounded by, and the pause between two looks at it."""

    def now(self) -> float: ...

    def pause(self) -> None: ...


class RealClock:
    def now(self) -> float:
        return time.monotonic()

    def pause(self) -> None:
        time.sleep(PAUSE_SECONDS)


def http_answer(host: str, port: int) -> str | None:
    """Puts one HTTP request to the port: None when a status line, of any status, came back,
    otherwise what was found instead.

    A connection that is merely accepted proves only the host's forwarder, which accepts with
    nothing listening behind it."""
    request = f"GET / HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n".encode("ascii")
    try:
        with socket.create_connection((host, port), timeout=ATTEMPT_SECONDS) as connection:
            connection.sendall(request)
            seen = b""
            while len(seen) < len(HTTP):
                chunk = connection.recv(len(HTTP) - len(seen))
                if not chunk:
                    break
                seen += chunk
    except OSError as error:
        return f"{type(error).__name__}: {error}"
    if seen.startswith(HTTP):
        return None
    if not seen:
        return "the connection was closed without a reply"
    return f"answered with something that is not HTTP: {seen.decode('latin-1')}"


class PortNotAnsweringError(Exception):
    """A published port gave no reply within the bound."""

    def __init__(self, host: str, port: int, within: float, found: str) -> None:
        super().__init__(
            f"the published port {host}:{port} gave no reply within {within} s; "
            f"the last attempt found: {found}"
        )


def until_answering(
    host: str,
    ports: tuple[int, ...],
    *,
    probe: Callable[[str, int], str | None],
    clock: PollClock,
    within: float,
) -> None:
    """Waits until each port answers, within one bound for all of them, or says which did not and
    what its last attempt found."""
    deadline = clock.now() + within
    for port in ports:
        found = probe(host, port)
        while found is not None:
            if clock.now() >= deadline:
                raise PortNotAnsweringError(host, port, within, found)
            clock.pause()
            found = probe(host, port)
