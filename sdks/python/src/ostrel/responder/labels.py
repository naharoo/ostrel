"""The labels a responder instance declares about itself, checked against the bounds a node holds
it to."""

from __future__ import annotations

import enum

MAX_INSTANCE_LABELS = 16
"""The most instance labels a responder instance may declare."""

MAX_INSTANCE_LABEL_BYTES = 256
"""The longest instance label, name and value together, in bytes."""


class InstanceLabelsFault(enum.Enum):
    TOO_MANY = enum.auto()
    EMPTY_NAME = enum.auto()
    TOO_LONG = enum.auto()
    DECLARED_TWICE = enum.auto()


class InstanceLabelsError(ValueError):
    """A label the node would have refused the `Register` for."""

    def __init__(self, fault: InstanceLabelsFault, message: str) -> None:
        super().__init__(message)
        self.fault = fault


class InstanceLabels:
    """The labels (`version`, `zone`, `pod`, ...) a responder instance declares in a `Register`."""

    def __init__(self) -> None:
        self._labels: dict[str, str] = {}

    @classmethod
    def declared(cls, labels: list[tuple[str, str]]) -> InstanceLabels:
        if len(labels) > MAX_INSTANCE_LABELS:
            raise InstanceLabelsError(
                InstanceLabelsFault.TOO_MANY,
                f"a responder instance declares {len(labels)} labels, "
                f"more than the {MAX_INSTANCE_LABELS} allowed",
            )
        declared = cls()
        for name, value in labels:
            declared._add(name, value)
        return declared

    def _add(self, name: str, value: str) -> None:
        if not name:
            raise InstanceLabelsError(
                InstanceLabelsFault.EMPTY_NAME, "an instance label has no name"
            )
        size = len(name.encode()) + len(value.encode())
        if size > MAX_INSTANCE_LABEL_BYTES:
            raise InstanceLabelsError(
                InstanceLabelsFault.TOO_LONG,
                f"the instance label `{name}` is {size} bytes long, "
                f"longer than the {MAX_INSTANCE_LABEL_BYTES} allowed",
            )
        if name in self._labels:
            raise InstanceLabelsError(
                InstanceLabelsFault.DECLARED_TWICE,
                f"the instance label `{name}` is declared twice",
            )
        self._labels[name] = value

    def as_map(self) -> dict[str, str]:
        """The labels in name order."""
        return dict(sorted(self._labels.items()))

    def to_wire(self) -> dict[str, str]:
        return dict(self._labels)
