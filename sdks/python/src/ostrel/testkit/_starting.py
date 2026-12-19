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
