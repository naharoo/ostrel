"""Whether a test that needs a node may be skipped."""

from __future__ import annotations

from typing import TYPE_CHECKING

from ostrel._version import SDK_VERSION
from ostrel.testkit._source import OSTREL_BIN, OSTREL_IMAGE, RELEASED_IMAGE

if TYPE_CHECKING:
    from collections.abc import Mapping


def skip_reason(environment: Mapping[str, str], *, docker_reachable: bool) -> str | None:
    """Why a test that needs a node is skipped, or None when it must run.

    It is skipped only where nothing could start a node: no binary, no image, no Docker, and no
    `CI`. Where `CI` is set a missing node is a failure and never a skip.
    """
    if environment.get("CI"):
        return None
    if OSTREL_BIN in environment or OSTREL_IMAGE in environment or docker_reachable:
        return None
    return (
        f"no ostrel node to start: set `{OSTREL_BIN}` to a binary or `{OSTREL_IMAGE}` to an "
        f"image, or run a Docker daemon for the released image `{RELEASED_IMAGE}:{SDK_VERSION}`"
    )
