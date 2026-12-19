"""What every way of starting a node shares: where it listens, how it stops, how a start fails."""

from __future__ import annotations

from dataclasses import dataclass
from typing import TYPE_CHECKING, Protocol

if TYPE_CHECKING:
    from ostrel.testkit._source import NodeSource


@dataclass(frozen=True)
class Endpoints:
    """Where a started node is reached."""

    host: str
    data_port: int
    control_port: int


class RunningNode(Protocol):
    @property
    def endpoints(self) -> Endpoints: ...

    def stop(self) -> None: ...


class NodeStarter(Protocol):
    def start(self, source: NodeSource) -> RunningNode: ...


class NodeStartError(Exception):
    """A starter could not start the node, and says why."""

    def __init__(self, reason: str) -> None:
        super().__init__(reason)
        self.reason = reason


class BinaryNotRunnableError(NodeStartError):
    def __init__(self, cause: OSError) -> None:
        super().__init__(f"the binary cannot be run: {cause}")
        self.cause = cause


class ExitedBeforeReadyError(NodeStartError):
    def __init__(self, status: int, output: str) -> None:
        super().__init__(
            f"it exited with status {status} before it said it was ready; its output:\n{output}"
        )
        self.status = status
        self.output = output


class NotReadyInTimeError(NodeStartError):
    def __init__(self, within: float, output: str) -> None:
        super().__init__(
            f"it did not say it was ready within {within} s; its output so far:\n{output}"
        )
        self.within = within
        self.output = output


class PortsNotNamedError(NodeStartError):
    def __init__(self, listener: str, output: str) -> None:
        super().__init__(
            "it said it was ready without naming the ports it bound for the listener "
            f"`{listener}` and the control port; its output:\n{output}"
        )
        self.output = output


class ContainerStartError(NodeStartError):
    def __init__(self, error: str, detail: str, output: str) -> None:
        reason = f"{error}: {detail}" if detail else error
        super().__init__(f"{reason}; its output:\n{output}" if output else reason)
        self.error = error
        self.detail = detail
        self.output = output
