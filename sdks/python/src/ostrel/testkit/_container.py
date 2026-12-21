"""A node run from an image through Testcontainers, ready when it says so."""

from __future__ import annotations

import contextlib
from datetime import timedelta
from typing import TYPE_CHECKING, Protocol, Self

import docker
from docker.errors import DockerException
from testcontainers.core.container import DockerContainer
from testcontainers.core.wait_strategies import LogMessageWaitStrategy, WaitStrategy

from ostrel.testkit._reach import (
    PollClock,
    PortNotAnsweringError,
    RealClock,
    http_answer,
    until_answering,
)
from ostrel.testkit._source import SourceKind
from ostrel.testkit._starting import ContainerStartError, Endpoints

if TYPE_CHECKING:
    from collections.abc import Callable

    from ostrel.testkit._source import NodeSource
    from ostrel.testkit._starting import RunningNode

DATA_PORT = 7700
CONTROL_PORT = 7790
READY = "this node is ready"

_FAILURES = (DockerException, OSError, RuntimeError, PortNotAnsweringError)


class Container(Protocol):
    """What the kit asks of Testcontainers' container class."""

    def with_exposed_ports(self, *ports: int) -> Self: ...

    def with_command(self, command: list[str]) -> Self: ...

    def waiting_for(self, strategy: WaitStrategy) -> Self: ...

    def start(self) -> Self: ...

    def get_container_host_ip(self) -> str: ...

    def get_exposed_port(self, port: int) -> int: ...

    def get_logs(self) -> tuple[bytes, bytes]: ...

    def stop(self) -> None: ...


def log_strategy(message: str, within: float) -> WaitStrategy:
    """Waits for `message` in the logs for at most `within` seconds, and fails when the container
    exits first."""
    return LogMessageWaitStrategy(message).with_startup_timeout(timedelta(seconds=within))


class _Pingable(Protocol):
    def ping(self) -> bool: ...


def docker_reachable(client: Callable[[], _Pingable] = docker.from_env) -> bool:
    """Whether a Docker daemon answers."""
    try:
        return bool(client().ping())
    except (DockerException, OSError):
        return False


class RunningContainer:
    """A node in a container that said it was ready."""

    def __init__(self, container: Container, endpoints: Endpoints) -> None:
        self._container = container
        self.endpoints = endpoints

    def stop(self) -> None:
        """Removes the container."""
        self._container.stop()


class ContainerStarter:
    """Runs `OSTREL_IMAGE`, or the released image, as `ostrel dev`."""

    def __init__(
        self,
        *,
        container: Callable[[str], Container] = DockerContainer,
        strategy: Callable[[str, float], WaitStrategy] = log_strategy,
        ready_within: float = 60.0,
        probe: Callable[[str, int], str | None] = http_answer,
        clock: PollClock | None = None,
    ) -> None:
        self._container = container
        self._strategy = strategy
        self._ready_within = ready_within
        self._probe = probe
        self._clock = clock or RealClock()

    def start(self, source: NodeSource) -> RunningNode:
        if source.kind is SourceKind.BINARY:
            message = f"a container starter runs an image, not {source.describe()}"
            raise ValueError(message)
        container = (
            self._container(source.reference)
            .with_exposed_ports(DATA_PORT, CONTROL_PORT)
            .with_command(
                [
                    "dev",
                    "--data-bind",
                    f"0.0.0.0:{DATA_PORT}",
                    "--control-bind",
                    f"0.0.0.0:{CONTROL_PORT}",
                ]
            )
            .waiting_for(self._strategy(READY, self._ready_within))
        )
        try:
            container.start()
            endpoints = Endpoints(
                container.get_container_host_ip(),
                container.get_exposed_port(DATA_PORT),
                container.get_exposed_port(CONTROL_PORT),
            )
            until_answering(
                endpoints.host,
                (endpoints.data_port, endpoints.control_port),
                probe=self._probe,
                clock=self._clock,
                within=self._ready_within,
            )
        except _FAILURES as error:
            output = _output(container)
            with contextlib.suppress(*_FAILURES):
                container.stop()
            raise ContainerStartError(type(error).__name__, str(error), output) from error
        return RunningContainer(container, endpoints)


def _output(container: Container) -> str:
    try:
        out, err = container.get_logs()
    except _FAILURES:
        return ""
    return "\n".join(
        part.rstrip("\n")
        for part in (out.decode("utf-8", "replace"), err.decode("utf-8", "replace"))
        if part
    )
