"""The node a test gets: started from one source, with contracts pushed and a client."""

from __future__ import annotations

import os
from dataclasses import dataclass
from typing import TYPE_CHECKING, Self

from ostrel._version import SDK_VERSION
from ostrel.client import Ostrel
from ostrel.config import (
    ClientId,
    ClientSecret,
    ClientSecretCredentials,
    Config,
    Endpoint,
)
from ostrel.testkit._container import ContainerStarter
from ostrel.testkit._control import ControlPort, Pushed, http_post
from ostrel.testkit._process import BinaryStarter
from ostrel.testkit._source import RELEASED_IMAGE, SourceKind, node_source
from ostrel.testkit._starting import NodeStartError

if TYPE_CHECKING:
    from collections.abc import Mapping

    from ostrel.testkit._control import Post
    from ostrel.testkit._source import NodeSource
    from ostrel.testkit._starting import Endpoints, NodeStarter, RunningNode

DEFAULT_CLIENT_ID = "ostrel-testkit"
"""The client a test is, unless it names another: a dev node takes any id, with any secret."""


DEFAULT_SECRET = "ostrel-testkit-secret"  # noqa: S105
"""The secret a test client sends; a dev node takes any."""


class NodeUnavailableError(Exception):
    """No node could be started from the source the environment chose."""

    def __init__(self, source: NodeSource, cause: NodeStartError) -> None:
        super().__init__(
            f"no ostrel node could be started from {source.describe()}: {cause.reason}\n"
            "the kit takes its node from `OSTREL_BIN`, else `OSTREL_IMAGE`, else the released "
            f"image `{RELEASED_IMAGE}:<the version of the SDK>`, and falls back to none of the "
            "others"
        )
        self.source = source
        self.cause = cause


@dataclass(frozen=True)
class Starters:
    """The two ways to start a node: from a binary, and from an image."""

    binary: NodeStarter
    container: NodeStarter

    @classmethod
    def real(cls) -> Starters:
        return cls(BinaryStarter(), ContainerStarter())


class OstrelNode:
    """A node a test owns: stopped when the test is done with it."""

    def __init__(self, source: NodeSource, running: RunningNode, post: Post = http_post) -> None:
        self.source = source
        self._running = running
        self._post = post
        self._stopped = False

    @property
    def endpoints(self) -> Endpoints:
        return self._running.endpoints

    def config(self, client_id: str = DEFAULT_CLIENT_ID) -> Config:
        """The configuration of a client or a Responder that reaches this node as `client_id`."""
        host = self.endpoints.host
        authority = f"[{host}]" if ":" in host else host
        endpoint = Endpoint.parse(f"http://{authority}:{self.endpoints.data_port}")
        credentials = ClientSecretCredentials(
            ClientId.parse(client_id), ClientSecret(DEFAULT_SECRET)
        )
        return Config.new(endpoint, credentials)

    async def connect(self, client_id: str = DEFAULT_CLIENT_ID) -> Ostrel:
        """A client holding its first token from this node."""
        return await Ostrel.connect(self.config(client_id))

    def push(
        self, descriptor_set: bytes, *, package: str | None = None, force: bool = False
    ) -> Pushed:
        """Pushes the contract of a generated stub's `DESCRIPTOR_SET` to this node."""
        control = ControlPort(self.endpoints.host, self.endpoints.control_port, self._post)
        return control.push(descriptor_set, package=package, force=force)

    def stop(self) -> None:
        if not self._stopped:
            self._stopped = True
            self._running.stop()

    def __enter__(self) -> Self:
        return self

    def __exit__(self, *_exit: object) -> None:
        self.stop()


def start_node(
    environment: Mapping[str, str] | None = None,
    *,
    starters: Starters | None = None,
    version: str = SDK_VERSION,
    post: Post = http_post,
) -> OstrelNode:
    """Starts the node the environment chooses and fails, naming what it tried, when it cannot."""
    source = node_source(os.environ if environment is None else environment, version)
    chosen = starters or Starters.real()
    starter = chosen.binary if source.kind is SourceKind.BINARY else chosen.container
    try:
        running = starter.start(source)
    except NodeStartError as failure:
        raise NodeUnavailableError(source, failure) from failure
    return OstrelNode(source, running, post)
