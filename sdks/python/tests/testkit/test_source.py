"""Where the kit takes its node from: a local binary, an image, or the released image."""

from __future__ import annotations

import pytest

from ostrel import SDK_VERSION
from ostrel.testkit import EmptySourceError, NodeSource, SourceKind, node_source


def test_a_binary_wins_over_an_image_and_over_the_released_image() -> None:
    source = node_source({"OSTREL_BIN": "/opt/ostrel", "OSTREL_IMAGE": "ostrel:dev"}, "1.2.3")

    assert source == NodeSource(SourceKind.BINARY, "/opt/ostrel")


def test_an_image_wins_over_the_released_image() -> None:
    source = node_source({"OSTREL_IMAGE": "ostrel:0.1.0"}, "1.2.3")

    assert source == NodeSource(SourceKind.IMAGE, "ostrel:0.1.0")


def test_with_neither_the_node_is_the_released_image_of_the_version_given() -> None:
    source = node_source({"UNRELATED": "x"}, "1.2.3")

    assert source == NodeSource(SourceKind.RELEASED_IMAGE, "ghcr.io/naharoo/ostrel:1.2.3")


def test_the_version_defaults_to_the_one_of_this_sdk() -> None:
    assert node_source({}).reference == f"ghcr.io/naharoo/ostrel:{SDK_VERSION}"


@pytest.mark.parametrize(
    "variables",
    [
        {"OSTREL_BIN": ""},
        {"OSTREL_BIN": "", "OSTREL_IMAGE": "ostrel:dev"},
    ],
)
def test_a_binary_set_to_nothing_is_a_mistake_and_never_falls_back(
    variables: dict[str, str],
) -> None:
    with pytest.raises(EmptySourceError) as raised:
        node_source(variables, "1.2.3")

    assert str(raised.value) == (
        "`OSTREL_BIN` is set to nothing; unset it or name the ostrel binary to run"
    )


def test_an_image_set_to_nothing_is_a_mistake_and_never_falls_back() -> None:
    with pytest.raises(EmptySourceError) as raised:
        node_source({"OSTREL_IMAGE": ""}, "1.2.3")

    assert str(raised.value) == (
        "`OSTREL_IMAGE` is set to nothing; unset it or name the image to run"
    )


@pytest.mark.parametrize(
    ("source", "said"),
    [
        (NodeSource(SourceKind.BINARY, "/opt/ostrel"), "`OSTREL_BIN` (`/opt/ostrel`)"),
        (NodeSource(SourceKind.IMAGE, "ostrel:dev"), "`OSTREL_IMAGE` (`ostrel:dev`)"),
        (
            NodeSource(SourceKind.RELEASED_IMAGE, "ghcr.io/naharoo/ostrel:1.2.3"),
            (
                "the released image `ghcr.io/naharoo/ostrel:1.2.3` "
                "(neither `OSTREL_BIN` nor `OSTREL_IMAGE` is set)"
            ),
        ),
    ],
)
def test_a_source_describes_itself_by_the_setting_that_chose_it(
    source: NodeSource, said: str
) -> None:
    assert source.describe() == said
