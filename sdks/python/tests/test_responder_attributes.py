from __future__ import annotations

from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.responder.attributes import Attributes, AttributeValue


def wire() -> dict[str, pb.AttributeValue]:
    return {
        "region": pb.AttributeValue(string_value="emea"),
        "vip": pb.AttributeValue(bool_value=True),
        "level": pb.AttributeValue(int_value=-(2**63)),
        "roles": pb.AttributeValue(string_list_value=pb.StringList(values=["a", "b"])),
    }


def test_each_kind_the_node_sends_is_read_as_its_own_type() -> None:
    attributes = Attributes.of(wire())
    region, vip, level, roles = (
        attributes.get(name) for name in ("region", "vip", "level", "roles")
    )
    assert region is not None
    assert vip is not None
    assert level is not None
    assert roles is not None
    assert (region.as_str(), vip.as_bool(), level.as_int(), roles.as_string_list()) == (
        "emea",
        True,
        -(2**63),
        ("a", "b"),
    )


def test_a_value_reads_as_no_other_type_than_its_own() -> None:
    attributes = Attributes.of(wire())
    for name, kind in (("region", "as_str"), ("vip", "as_bool"), ("level", "as_int")):
        value = attributes.get(name)
        assert value is not None
        others = {"as_str", "as_bool", "as_int", "as_string_list"} - {kind}
        assert all(getattr(value, other)() is None for other in others)
    roles = attributes.get("roles")
    assert roles is not None
    assert roles.as_str() is None
    assert roles.as_bool() is None
    assert roles.as_int() is None


def test_a_value_without_a_kind_is_left_out_and_a_name_not_sent_is_absent() -> None:
    attributes = Attributes.of(
        {"kept": pb.AttributeValue(bool_value=False), "empty": pb.AttributeValue()}
    )
    assert len(attributes) == 1
    assert attributes.get("empty") is None
    assert attributes.get("missing") is None
    assert not Attributes.of({})
    assert attributes


def test_attributes_are_listed_by_name_in_order() -> None:
    names = [name for name, _value in Attributes.of(wire())]
    assert names == ["level", "region", "roles", "vip"]


def test_an_attribute_value_is_equal_to_one_of_the_same_kind_and_value() -> None:
    assert AttributeValue.string("a") == AttributeValue.string("a")
    assert AttributeValue.string("a") != AttributeValue.integer(1)
    assert AttributeValue.string_list(["a"]).as_string_list() == ("a",)
    assert hash(AttributeValue.string("a")) == hash(AttributeValue.string("a"))
    assert AttributeValue.string("a") != "a"
    assert repr(AttributeValue.integer(3)) == "AttributeValue(int=3)"
    assert repr(Attributes.of({"a": pb.AttributeValue(bool_value=True)})) == (
        "Attributes({'a': AttributeValue(bool=True)})"
    )
