"""Where the kit takes its node from: a binary, an image, or the released image."""

from __future__ import annotations

import enum
from dataclasses import dataclass
from typing import TYPE_CHECKING

from ostrel._version import SDK_VERSION

if TYPE_CHECKING:
    from collections.abc import Mapping

OSTREL_BIN = "OSTREL_BIN"
"""Names a local `ostrel` binary the kit runs as `ostrel dev`."""

OSTREL_IMAGE = "OSTREL_IMAGE"
"""Names a container image the kit runs in place of the released one."""

RELEASED_IMAGE = "ghcr.io/naharoo/ostrel"
"""The repository of the released image, whose tag is the version of the SDK."""


class SourceKind(enum.Enum):
    BINARY = "binary"
    IMAGE = "image"
    RELEASED_IMAGE = "released image"


@dataclass(frozen=True)
class NodeSource:
    """The one place a node is taken from."""

    kind: SourceKind
    reference: str

    def describe(self) -> str:
        """Names the source by the setting that chose it, for a message."""
        if self.kind is SourceKind.BINARY:
            return f"`{OSTREL_BIN}` (`{self.reference}`)"
        if self.kind is SourceKind.IMAGE:
            return f"`{OSTREL_IMAGE}` (`{self.reference}`)"
        return (
            f"the released image `{self.reference}` "
            f"(neither `{OSTREL_BIN}` nor `{OSTREL_IMAGE}` is set)"
        )


class EmptySourceError(Exception):
    """A setting that chooses the node is set to nothing."""

    def __init__(self, key: str, wants: str) -> None:
        super().__init__(f"`{key}` is set to nothing; unset it or name the {wants} to run")
        self.key = key


def node_source(environment: Mapping[str, str], version: str = SDK_VERSION) -> NodeSource:
    """The source the environment chooses: `OSTREL_BIN`, else `OSTREL_IMAGE`, else the released
    image of `version`. A setting that is set to nothing is a mistake and never falls through."""
    binary = environment.get(OSTREL_BIN)
    if binary is not None:
        if not binary:
            raise EmptySourceError(OSTREL_BIN, "ostrel binary")
        return NodeSource(SourceKind.BINARY, binary)
    image = environment.get(OSTREL_IMAGE)
    if image is not None:
        if not image:
            raise EmptySourceError(OSTREL_IMAGE, "image")
        return NodeSource(SourceKind.IMAGE, image)
    return NodeSource(SourceKind.RELEASED_IMAGE, f"{RELEASED_IMAGE}:{version}")
