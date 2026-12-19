"""When the example tests that need a node may be skipped, and when a missing node fails them."""

from __future__ import annotations

import pytest

from ostrel import SDK_VERSION
from ostrel.testkit import skip_reason


def test_a_binary_is_a_node_source_without_docker() -> None:
    assert skip_reason({"OSTREL_BIN": "/opt/ostrel"}, docker_reachable=False) is None


def test_an_image_is_a_node_source_whether_or_not_docker_answers_now() -> None:
    assert skip_reason({"OSTREL_IMAGE": "ostrel:dev"}, docker_reachable=False) is None


def test_a_reachable_docker_is_enough_for_the_released_image() -> None:
    assert skip_reason({}, docker_reachable=True) is None


def test_with_no_source_and_no_docker_outside_ci_the_reason_names_what_would_start_a_node() -> None:
    assert skip_reason({"HOME": "/h"}, docker_reachable=False) == (
        "no ostrel node to start: set `OSTREL_BIN` to a binary or `OSTREL_IMAGE` to an image, "
        f"or run a Docker daemon for the released image `ghcr.io/naharoo/ostrel:{SDK_VERSION}`"
    )


@pytest.mark.parametrize("ci", ["true", "1", "yes"])
def test_in_ci_a_missing_node_is_never_a_reason_to_skip(ci: str) -> None:
    assert skip_reason({"CI": ci}, docker_reachable=False) is None


def test_a_ci_variable_set_to_nothing_is_no_ci() -> None:
    assert skip_reason({"CI": ""}, docker_reachable=False) is not None
