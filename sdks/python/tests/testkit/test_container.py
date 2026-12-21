"""A node run from an image through Testcontainers, against a stand-in for the container class."""

from __future__ import annotations

import socketserver
import threading
from dataclasses import dataclass, field
from typing import TYPE_CHECKING, Self

import pytest
from docker.errors import DockerException
from testcontainers.core.exceptions import NoSuchPortExposed
from testcontainers.core.wait_strategies import LogMessageWaitStrategy, WaitStrategy

from ostrel.testkit import (
    ContainerStarter,
    ContainerStartError,
    Endpoints,
    NodeSource,
    SourceKind,
    docker_reachable,
    log_strategy,
)
from support.poll_clock import ManualClock

if TYPE_CHECKING:
    from collections.abc import Iterator

IMAGE = NodeSource(SourceKind.IMAGE, "ostrel:0.1.0")


@dataclass
class FakeContainer:
    image: str
    start_error: Exception | None = None
    stop_error: Exception | None = None
    logs: tuple[bytes, bytes] | Exception = (b"out\n", b"err\n")
    host: str = "172.17.0.1"
    ports: dict[int, int] = field(default_factory=lambda: {7700: 55000, 7790: 55001})
    exposed: tuple[int, ...] = ()
    command: list[str] | None = None
    strategy: WaitStrategy | None = None
    started: bool = False
    stopped: int = 0

    def with_exposed_ports(self, *ports: int) -> Self:
        self.exposed = ports
        return self

    def with_command(self, command: list[str]) -> Self:
        self.command = command
        return self

    def waiting_for(self, strategy: WaitStrategy) -> Self:
        self.strategy = strategy
        return self

    def start(self) -> Self:
        self.started = True
        if self.start_error is not None:
            raise self.start_error
        return self

    def get_container_host_ip(self) -> str:
        return self.host

    def get_exposed_port(self, port: int) -> int:
        if port not in self.ports:
            raise NoSuchPortExposed(str(port))
        return self.ports[port]

    def get_logs(self) -> tuple[bytes, bytes]:
        if isinstance(self.logs, Exception):
            raise self.logs
        return self.logs

    def stop(self) -> None:
        self.stopped += 1
        if self.stop_error is not None:
            raise self.stop_error


@dataclass
class FakeContainers:
    template: FakeContainer = field(default_factory=lambda: FakeContainer(""))
    made: list[FakeContainer] = field(default_factory=list)

    def __call__(self, image: str) -> FakeContainer:
        container = FakeContainer(
            image,
            self.template.start_error,
            self.template.stop_error,
            self.template.logs,
            self.template.host,
            self.template.ports,
        )
        self.made.append(container)
        return container


@dataclass
class Strategies:
    asked: list[tuple[str, float]] = field(default_factory=list)
    made: list[WaitStrategy] = field(default_factory=list)

    def __call__(self, message: str, within: float) -> WaitStrategy:
        self.asked.append((message, within))
        strategy = LogMessageWaitStrategy(message)
        self.made.append(strategy)
        return strategy


def starter(containers: FakeContainers, strategies: Strategies | None = None) -> ContainerStarter:
    return ContainerStarter(
        container=containers,
        strategy=strategies or Strategies(),
        ready_within=7.0,
        probe=lambda _host, _port: None,
    )


def test_a_container_runs_dev_publishing_the_data_and_the_control_port() -> None:
    containers = FakeContainers()
    strategies = Strategies()

    starter(containers, strategies).start(IMAGE)

    [made] = containers.made
    assert made.image == "ostrel:0.1.0"
    assert made.exposed == (7700, 7790)
    assert made.command == [
        "dev",
        "--data-bind",
        "0.0.0.0:7700",
        "--control-bind",
        "0.0.0.0:7790",
    ]
    assert strategies.asked == [("this node is ready", 7.0)]
    assert made.strategy is strategies.made[0]
    assert made.started


def test_the_node_is_reached_on_the_host_and_the_ports_docker_mapped() -> None:
    containers = FakeContainers(
        FakeContainer("", host="localhost", ports={7700: 41000, 7790: 41001})
    )

    running = starter(containers).start(NodeSource(SourceKind.RELEASED_IMAGE, "ghcr.io/x:1"))

    assert running.endpoints == Endpoints("localhost", 41000, 41001)
    assert containers.made[0].image == "ghcr.io/x:1"


def test_stopping_removes_the_container() -> None:
    containers = FakeContainers()

    starter(containers).start(IMAGE).stop()

    assert containers.made[0].stopped == 1


def test_a_container_that_fails_to_start_reports_the_error_and_its_logs_and_is_removed() -> None:
    containers = FakeContainers(
        FakeContainer("", start_error=RuntimeError("Container exited (status: exited)"))
    )

    with pytest.raises(ContainerStartError) as raised:
        starter(containers).start(IMAGE)

    assert (raised.value.error, raised.value.detail, raised.value.output) == (
        "RuntimeError",
        "Container exited (status: exited)",
        "out\nerr",
    )
    assert raised.value.reason == (
        "RuntimeError: Container exited (status: exited); its output:\nout\nerr"
    )
    assert containers.made[0].stopped == 1


def test_a_docker_daemon_that_cannot_be_reached_fails_with_what_docker_said() -> None:
    containers = FakeContainers(
        FakeContainer(
            "",
            start_error=DockerException("Error while fetching server API version"),
            logs=DockerException("no container"),
            stop_error=DockerException("no container"),
        )
    )

    with pytest.raises(ContainerStartError) as raised:
        starter(containers).start(IMAGE)

    assert (raised.value.error, raised.value.output) == ("DockerException", "")
    assert raised.value.reason == "DockerException: Error while fetching server API version"
    assert containers.made[0].stopped == 1


def test_a_port_docker_did_not_map_fails_and_removes_the_container() -> None:
    containers = FakeContainers(FakeContainer("", ports={7700: 41000}))

    with pytest.raises(ContainerStartError) as raised:
        starter(containers).start(IMAGE)

    assert (raised.value.error, raised.value.detail) == ("NoSuchPortExposed", "7790")
    assert raised.value.reason == "NoSuchPortExposed: 7790; its output:\nout\nerr"
    assert containers.made[0].stopped == 1


def test_a_start_that_timed_out_says_so() -> None:
    containers = FakeContainers(FakeContainer("", start_error=TimeoutError(), logs=(b"", b"")))

    with pytest.raises(ContainerStartError) as raised:
        starter(containers).start(IMAGE)

    assert (raised.value.error, raised.value.detail, raised.value.output) == (
        "TimeoutError",
        "",
        "",
    )
    assert raised.value.reason == "TimeoutError"


def test_the_readiness_strategy_waits_for_the_line_the_node_logs() -> None:
    strategy = log_strategy("this node is ready", 7.0)

    assert isinstance(strategy, LogMessageWaitStrategy)


@dataclass
class FakeDocker:
    failure: Exception | None = None
    pinged: int = 0

    def ping(self) -> bool:
        self.pinged += 1
        if self.failure is not None:
            raise self.failure
        return True


def test_a_docker_daemon_that_answers_is_reachable() -> None:
    docker = FakeDocker()

    assert docker_reachable(lambda: docker)
    assert docker.pinged == 1


@pytest.mark.parametrize("failure", [DockerException("no daemon"), ConnectionError("refused")])
def test_a_docker_daemon_that_does_not_answer_is_not_reachable(failure: Exception) -> None:
    assert not docker_reachable(lambda: FakeDocker(failure))


def test_a_docker_client_that_cannot_be_made_is_not_a_reachable_daemon() -> None:
    def refuse() -> FakeDocker:
        raise DockerException

    assert not docker_reachable(refuse)


def test_an_image_source_is_the_only_one_a_container_starter_takes() -> None:
    other = NodeSource(SourceKind.BINARY, "/opt/ostrel")

    with pytest.raises(ValueError, match="container starter") as raised:
        starter(FakeContainers()).start(other)

    assert str(raised.value) == (
        "a container starter runs an image, not `OSTREL_BIN` (`/opt/ostrel`)"
    )


class _Forwarder(socketserver.ThreadingTCPServer):
    """A published port that accepts every connection and gives no answer for the first `silent`."""

    allow_reuse_address = True
    daemon_threads = True

    def __init__(self, silent: int) -> None:
        super().__init__(("127.0.0.1", 0), _Handler)
        self.silent = silent
        self.accepted = 0
        self._lock = threading.Lock()

    def next_is_silent(self) -> bool:
        with self._lock:
            self.accepted += 1
            return self.accepted <= self.silent


class _Handler(socketserver.BaseRequestHandler):
    def handle(self) -> None:
        server = self.server
        assert isinstance(server, _Forwarder)
        if server.next_is_silent():
            return
        self.request.recv(1)
        self.request.sendall(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n")


@pytest.fixture
def forwarders() -> Iterator[tuple[_Forwarder, _Forwarder]]:
    made = (_Forwarder(silent=3), _Forwarder(silent=3))
    for forwarder in made:
        threading.Thread(target=forwarder.serve_forever, daemon=True).start()
    yield made
    for forwarder in made:
        forwarder.shutdown()
        forwarder.server_close()


def test_a_node_is_not_taken_as_reached_until_each_published_port_answers(
    forwarders: tuple[_Forwarder, _Forwarder],
) -> None:
    data, control = forwarders
    containers = FakeContainers(
        FakeContainer(
            "",
            host="127.0.0.1",
            ports={7700: data.server_address[1], 7790: control.server_address[1]},
        )
    )

    running = ContainerStarter(container=containers, strategy=Strategies(), ready_within=7.0).start(
        IMAGE
    )

    assert running.endpoints == Endpoints(
        "127.0.0.1", data.server_address[1], control.server_address[1]
    )
    assert (data.accepted, control.accepted) == (4, 4)


def test_a_port_that_never_answers_fails_naming_it_and_the_container_is_removed() -> None:
    containers = FakeContainers()

    def probe(_host: str, port: int) -> str | None:
        return "refused" if port == 55001 else None

    with pytest.raises(ContainerStartError) as raised:
        ContainerStarter(
            container=containers,
            strategy=Strategies(),
            ready_within=7.0,
            probe=probe,
            clock=ManualClock(),
        ).start(IMAGE)

    assert raised.value.reason == (
        "PortNotAnsweringError: the published port 172.17.0.1:55001 gave no reply within 7.0 s; "
        "the last attempt found: refused; its output:\nout\nerr"
    )
    assert containers.made[0].stopped == 1
