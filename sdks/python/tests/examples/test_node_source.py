"""The example tests of the kit that say which node they run against: the image they were told to,
and no other source when that image is not there."""

from __future__ import annotations

import os

import pytest

from ostrel.testkit import (
    ContainerStartError,
    EmptySourceError,
    NodeUnavailableError,
    OstrelNode,
    SourceKind,
    start_node,
)

MISSING = f"ostrel:no-such-image-{os.getpid()}"


def test_a_node_is_started_from_the_image_it_was_told_to_and_not_from_a_binary(
    node: OstrelNode,
) -> None:
    assert node.source.kind is SourceKind.IMAGE
    assert node.source.reference == os.environ["OSTREL_IMAGE"]
    assert "OSTREL_BIN" not in os.environ


def test_an_image_that_does_not_exist_fails_naming_it_and_starts_no_node_from_another_source() -> (
    None
):
    with pytest.raises(NodeUnavailableError) as raised:
        start_node({"OSTREL_IMAGE": MISSING})

    failed = raised.value
    assert failed.source.kind is SourceKind.IMAGE
    assert failed.source.reference == MISSING
    assert isinstance(failed.cause, ContainerStartError)
    assert str(failed).startswith(
        f"no ostrel node could be started from `OSTREL_IMAGE` (`{MISSING}`): "
    )
    assert failed.cause.error == "ImageNotFound"


def test_a_binary_that_is_not_there_does_not_fall_back_to_the_image() -> None:
    with pytest.raises(NodeUnavailableError) as raised:
        start_node({"OSTREL_BIN": "/nonexistent/ostrel", "OSTREL_IMAGE": MISSING})

    failed = raised.value
    assert failed.source.kind is SourceKind.BINARY
    assert MISSING not in str(failed)


def test_an_image_that_is_set_and_empty_is_refused_rather_than_another_chosen() -> None:
    with pytest.raises(EmptySourceError) as raised:
        start_node({"OSTREL_IMAGE": ""})

    assert (
        str(raised.value) == "`OSTREL_IMAGE` is set to nothing; unset it or name the image to run"
    )
