from __future__ import annotations

import pytest

from ostrel.responder.labels import (
    MAX_INSTANCE_LABEL_BYTES,
    MAX_INSTANCE_LABELS,
    InstanceLabels,
    InstanceLabelsError,
    InstanceLabelsFault,
)


def test_labels_are_kept_by_name_in_name_order() -> None:
    labels = InstanceLabels.declared([("zone", "a"), ("version", "1.2")])
    assert list(labels.as_map().items()) == [("version", "1.2"), ("zone", "a")]
    assert labels.to_wire() == {"zone": "a", "version": "1.2"}


def test_no_label_is_no_labels() -> None:
    assert InstanceLabels.declared([]).as_map() == {}
    assert InstanceLabels().as_map() == {}


def test_the_most_labels_and_the_longest_label_are_allowed() -> None:
    many = [(f"l{index}", "") for index in range(MAX_INSTANCE_LABELS)]
    assert len(InstanceLabels.declared(many).as_map()) == 16
    name = "n" * 10
    longest = InstanceLabels.declared([(name, "v" * (MAX_INSTANCE_LABEL_BYTES - len(name)))])
    assert len(longest.as_map()[name]) == 246


def test_one_label_too_many_is_refused_with_the_count() -> None:
    many = [(f"l{index}", "") for index in range(MAX_INSTANCE_LABELS + 1)]
    with pytest.raises(InstanceLabelsError) as refused:
        InstanceLabels.declared(many)
    assert refused.value.fault is InstanceLabelsFault.TOO_MANY
    assert str(refused.value) == "a responder instance declares 17 labels, more than the 16 allowed"


def test_a_label_with_no_name_is_refused() -> None:
    with pytest.raises(InstanceLabelsError) as refused:
        InstanceLabels.declared([("", "v")])
    assert refused.value.fault is InstanceLabelsFault.EMPTY_NAME
    assert str(refused.value) == "an instance label has no name"


def test_a_label_of_name_and_value_over_the_bound_is_refused_counting_bytes() -> None:
    with pytest.raises(InstanceLabelsError) as refused:
        InstanceLabels.declared([("é", "v" * (MAX_INSTANCE_LABEL_BYTES - 1))])
    assert refused.value.fault is InstanceLabelsFault.TOO_LONG
    assert str(refused.value) == (
        "the instance label `é` is 257 bytes long, longer than the 256 allowed"
    )


def test_a_label_declared_twice_is_refused_by_name() -> None:
    with pytest.raises(InstanceLabelsError) as refused:
        InstanceLabels.declared([("zone", "a"), ("zone", "b")])
    assert refused.value.fault is InstanceLabelsFault.DECLARED_TWICE
    assert str(refused.value) == "the instance label `zone` is declared twice"


def test_the_count_is_checked_before_any_label() -> None:
    many = [("", "")] * (MAX_INSTANCE_LABELS + 1)
    with pytest.raises(InstanceLabelsError) as refused:
        InstanceLabels.declared(many)
    assert refused.value.fault is InstanceLabelsFault.TOO_MANY
