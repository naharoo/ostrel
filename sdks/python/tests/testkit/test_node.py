"""The node a test gets: which starter runs it, what it says when it cannot, its client."""

from __future__ import annotations

import asyncio
import json
from dataclasses import dataclass, field
from typing import TYPE_CHECKING
from urllib.parse import parse_qs

import pytest

from ostrel import SDK_VERSION
from ostrel.config import ClientId, ClientIdError, ClientSecret, ClientSecretCredentials
from ostrel.testkit import (
    BinaryNotRunnableError,
    BinaryStarter,
    ContainerStarter,
    Endpoints,
    HttpAnswer,
    NodeSource,
    NodeStartError,
    NodeUnavailableError,
    OstrelNode,
    SourceKind,
    Starters,
    start_node,
)
from support.aio import async_test, bounded
from support.descriptor_sets import descriptor_set, file_of
from support.http1 import HttpPeer

if TYPE_CHECKING:
    from collections.abc import Mapping

SECRET = "ostrel-testkit-secret"  # noqa: S105
ENDPOINTS = Endpoints("127.0.0.1", 7700, 7790)
ORDERS = descriptor_set(file_of("acme/orders/v1/orders.proto", "acme.orders.v1", "Orders"))


@dataclass
class FakeRunning:
    endpoints: Endpoints = ENDPOINTS
    stops: int = 0

    def stop(self) -> None:
        self.stops += 1


@dataclass
class FakeStarter:
    running: FakeRunning = field(default_factory=FakeRunning)
    failure: NodeStartError | None = None
    asked: list[NodeSource] = field(default_factory=list)

    def start(self, source: NodeSource) -> FakeRunning:
        self.asked.append(source)
        if self.failure is not None:
            raise self.failure
        return self.running


@dataclass
class Posts:
    sent: list[tuple[str, int, str, bytes]] = field(default_factory=list)

    def __call__(self, host: str, port: int, path: str, body: bytes) -> HttpAnswer:
        self.sent.append((host, port, path, body))
        return HttpAnswer(200, b"{}")


def node_of(
    environment: Mapping[str, str],
    *,
    binary: FakeStarter | None = None,
    container: FakeStarter | None = None,
    post: Posts | None = None,
) -> OstrelNode:
    return start_node(
        environment,
        starters=Starters(binary or FakeStarter(), container or FakeStarter()),
        version="1.2.3",
        post=post or Posts(),
    )


def test_a_binary_is_run_by_the_binary_starter_and_nothing_else_is_tried() -> None:
    binary, container = FakeStarter(), FakeStarter()

    node = node_of({"OSTREL_BIN": "/opt/ostrel"}, binary=binary, container=container)

    assert binary.asked == [NodeSource(SourceKind.BINARY, "/opt/ostrel")]
    assert container.asked == []
    assert node.source == NodeSource(SourceKind.BINARY, "/opt/ostrel")


@pytest.mark.parametrize(
    ("environment", "source"),
    [
        ({"OSTREL_IMAGE": "ostrel:dev"}, NodeSource(SourceKind.IMAGE, "ostrel:dev")),
        ({}, NodeSource(SourceKind.RELEASED_IMAGE, "ghcr.io/naharoo/ostrel:1.2.3")),
    ],
)
def test_an_image_is_run_by_the_container_starter(
    environment: dict[str, str], source: NodeSource
) -> None:
    binary, container = FakeStarter(), FakeStarter()

    node_of(environment, binary=binary, container=container)

    assert container.asked == [source]
    assert binary.asked == []


@pytest.mark.parametrize(
    ("environment", "tried"),
    [
        ({"OSTREL_BIN": "/opt/ostrel"}, "`OSTREL_BIN` (`/opt/ostrel`)"),
        ({"OSTREL_IMAGE": "ostrel:dev"}, "`OSTREL_IMAGE` (`ostrel:dev`)"),
        (
            {},
            (
                "the released image `ghcr.io/naharoo/ostrel:1.2.3` "
                "(neither `OSTREL_BIN` nor `OSTREL_IMAGE` is set)"
            ),
        ),
    ],
)
def test_a_node_that_cannot_be_started_says_which_source_it_tried_and_why_and_tries_no_other(
    environment: dict[str, str], tried: str
) -> None:
    failing = FakeStarter(failure=NodeStartError("Docker is not running"))
    other = FakeStarter()
    by_binary = "OSTREL_BIN" in environment

    with pytest.raises(NodeUnavailableError) as raised:
        node_of(
            environment,
            binary=failing if by_binary else other,
            container=other if by_binary else failing,
        )

    assert raised.value.cause is failing.failure
    assert raised.value.source.kind is (
        SourceKind.BINARY
        if by_binary
        else (SourceKind.IMAGE if "OSTREL_IMAGE" in environment else SourceKind.RELEASED_IMAGE)
    )

    assert str(raised.value) == (
        f"no ostrel node could be started from {tried}: Docker is not running\n"
        "the kit takes its node from `OSTREL_BIN`, else `OSTREL_IMAGE`, else the released "
        "image `ghcr.io/naharoo/ostrel:<the version of the SDK>`, and falls back to none of "
        "the others"
    )
    assert other.asked == []


def test_the_version_of_the_released_image_defaults_to_the_one_of_this_sdk() -> None:
    container = FakeStarter()

    start_node({}, starters=Starters(FakeStarter(), container), post=Posts())

    assert container.asked[0].reference == f"ghcr.io/naharoo/ostrel:{SDK_VERSION}"


def test_a_node_gives_the_client_the_config_that_reaches_its_data_port() -> None:
    node = node_of({}, container=FakeStarter(FakeRunning(Endpoints("172.17.0.1", 55000, 55001))))

    config = node.config()

    assert str(config.endpoint) == "http://172.17.0.1:55000/"
    assert str(config.token_endpoint) == "http://172.17.0.1:55000/oauth2/token"
    assert config.credentials == ClientSecretCredentials(
        ClientId.parse("ostrel-testkit"), ClientSecret(SECRET)
    )


def test_a_client_id_can_be_chosen_and_an_illegal_one_is_refused() -> None:
    node = node_of({})

    chosen = node.config("billing").credentials
    assert isinstance(chosen, ClientSecretCredentials)
    assert str(chosen.client_id) == "billing"
    with pytest.raises(ClientIdError) as raised:
        node.config("two words")
    assert str(raised.value) == "a client id contains whitespace"


def test_an_ipv6_host_is_written_in_brackets() -> None:
    node = node_of({}, container=FakeStarter(FakeRunning(Endpoints("::1", 55000, 55001))))

    assert str(node.config().endpoint) == "http://[::1]:55000/"


def test_a_contract_is_pushed_through_the_control_port_of_the_node() -> None:
    post = Posts()
    node = node_of({}, post=post)

    pushed = node.push(ORDERS)

    [(host, port, path, body)] = post.sent
    assert (host, port, path) == ("127.0.0.1", 7790, "/api/v1/contracts:push")
    assert json.loads(body)["package"] == "acme.orders.v1"
    assert pushed.package == "acme.orders.v1"


def test_stopping_the_node_stops_it_once_however_often_it_is_asked() -> None:
    running = FakeRunning()
    node = node_of({}, container=FakeStarter(running))

    node.stop()
    node.stop()

    assert running.stops == 1


def test_a_node_used_as_a_context_stops_when_the_block_ends() -> None:
    running = FakeRunning()

    with node_of({}, container=FakeStarter(running)) as node:
        assert node.endpoints == ENDPOINTS

    assert running.stops == 1


@async_test
async def test_a_client_the_node_connects_holds_a_token_it_asked_the_data_port_for() -> None:
    async with HttpPeer.listen() as peer:
        node = node_of({}, container=FakeStarter(FakeRunning(Endpoints("127.0.0.1", peer.port, 1))))

        connecting = asyncio.ensure_future(node.connect("billing"))
        request = await peer.request()
        request.answer(200, b'{"access_token":"tok","expires_in":900}')
        client = await bounded("the client", connecting)

        assert request.target == "/oauth2/token"
        assert parse_qs(request.body.decode())["client_id"] == ["billing"]
        await client.aclose()


def test_the_real_starters_are_a_binary_starter_and_a_container_starter() -> None:
    starters = Starters.real()

    assert isinstance(starters.binary, BinaryStarter)
    assert isinstance(starters.container, ContainerStarter)


def test_a_binary_that_does_not_exist_is_a_node_that_cannot_be_started_and_needs_no_docker() -> (
    None
):
    with pytest.raises(NodeUnavailableError) as raised:
        start_node({"OSTREL_BIN": "/nonexistent/ostrel"})

    assert raised.value.source == NodeSource(SourceKind.BINARY, "/nonexistent/ostrel")
    assert isinstance(raised.value.cause, BinaryNotRunnableError)
    assert str(raised.value).startswith(
        "no ostrel node could be started from `OSTREL_BIN` (`/nonexistent/ostrel`): "
        "the binary cannot be run: [Errno 2] No such file or directory: '/nonexistent/ostrel'\n"
    )


def test_the_config_of_a_node_prints_no_secret_by_str_or_repr() -> None:
    config = node_of({}).config("billing")

    for printed in (
        str(config),
        repr(config),
        f"{config!r}",
        repr([config]),
        repr(config.credentials),
    ):
        assert SECRET not in printed
    assert "ClientSecret(<redacted>)" in repr(config)
    assert str(ClientSecret(SECRET)) == "ClientSecret(<redacted>)"


def test_a_start_failure_names_the_source_and_never_the_secrets_of_the_environment() -> None:
    environment = {
        "OSTREL_BIN": "/opt/ostrel",
        "OSTREL_CLIENT_SECRET": "hunter2",
        "OSTREL_PRIVATE_KEY": "kty-private-material",
    }
    failing = FakeStarter(failure=NodeStartError("it exited with status 1"))

    with pytest.raises(NodeUnavailableError) as raised:
        node_of(environment, binary=failing)

    message = str(raised.value)
    assert "hunter2" not in message
    assert "kty-private-material" not in message
    assert SECRET not in message
    assert "hunter2" not in repr(raised.value)
