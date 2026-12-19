from __future__ import annotations

import pytest

from ostrel.responder.handlers import (
    Handler,
    Handlers,
    HandlersError,
    HandlersFault,
)
from ostrel.responder.pattern import StreamKind
from support.handlers_kit import (
    CANCEL,
    CREATE,
    DESCRIPTOR,
    HASH,
    OTHER_HASH,
    QUOTE,
    echo,
    handlers,
    unary,
)


def refused(**kwargs: object) -> HandlersError:
    with pytest.raises(HandlersError) as caught:
        Handlers(**kwargs)  # type: ignore[arg-type]
    return caught.value


def test_handlers_name_their_contract_and_list_their_ops_in_op_id_order() -> None:
    served = handlers(QUOTE, CREATE, CANCEL)
    assert list(served.ops()) == [CANCEL, CREATE, QUOTE]
    assert served.descriptor_set == DESCRIPTOR
    assert served.content_hash == HASH
    assert served.handler(CREATE) is not None
    assert served.handler("acme.orders.v1.Orders/Nope") is None


def test_ops_are_listed_by_package_then_service_then_method_as_rust_sorts_an_op_id() -> None:
    ordered = ["a.v1.Svc/Z", "a.v1.Svc2/A", "a.v1.zed/M", "a.v1.b.v2.S/M"]
    served = handlers(ordered[3], ordered[1], ordered[0], ordered[2])
    assert list(served.ops()) == ordered


def test_a_handler_says_which_op_it_serves_and_which_stream_it_runs() -> None:
    assert unary(CREATE).op == CREATE
    assert unary(CREATE).stream_kind is None
    assert Handler.request_stream(CREATE, echo).stream_kind is StreamKind.REQUEST_STREAM
    assert Handler.stream_request(CREATE, echo).stream_kind is StreamKind.STREAM_REQUEST
    assert Handler.channel(CREATE, echo).stream_kind is StreamKind.CHANNEL


def test_a_handler_of_text_that_is_no_op_id_is_refused() -> None:
    with pytest.raises(HandlersError) as caught:
        Handler.unary("Orders.Create", echo)
    assert caught.value.fault is HandlersFault.OP_UNREADABLE
    assert str(caught.value) == "`Orders.Create` is no op id"


def test_no_handler_is_refused() -> None:
    error = refused(content_hash=HASH, descriptor_set=DESCRIPTOR, entries=[])
    assert error.fault is HandlersFault.NO_HANDLERS
    assert str(error) == "no handler is given to serve"


def test_an_op_with_two_handlers_is_refused_by_name() -> None:
    error = refused(content_hash=HASH, descriptor_set=DESCRIPTOR, entries=[unary(CREATE)] * 2)
    assert error.fault is HandlersFault.OP_HANDLED_TWICE
    assert str(error) == f"the op `{CREATE}` has two handlers"


@pytest.mark.parametrize(
    ("text", "message"),
    [
        ("abc", "content hash must start with `sha256:`"),
        ("sha256:" + "a" * 63, "content hash digest is 63 characters long, expected 64"),
        (
            "sha256:" + "a" * 3 + "G" + "a" * 60,
            "content hash digest may contain only lowercase hex digits, found 'G' at character 3",
        ),
        (
            "sha256:" + "A" * 64,
            "content hash digest may contain only lowercase hex digits, found 'A' at character 0",
        ),
    ],
)
def test_a_content_hash_that_is_none_is_refused_with_why(text: str, message: str) -> None:
    error = refused(content_hash=text, descriptor_set=DESCRIPTOR, entries=[unary(CREATE)])
    assert error.fault is HandlersFault.CONTENT_HASH_UNREADABLE
    assert str(error) == f"the content hash of the contract is unreadable: {message}"


def test_handlers_of_one_contract_are_served_together() -> None:
    both = handlers(CREATE).and_(handlers(QUOTE))
    assert list(both.ops()) == [CREATE, QUOTE]


def test_handlers_of_two_contracts_cannot_be_served_together() -> None:
    with pytest.raises(HandlersError) as caught:
        handlers(CREATE).and_(handlers(QUOTE, content_hash=OTHER_HASH))
    assert caught.value.fault is HandlersFault.DIFFERENT_CONTRACTS
    assert str(caught.value) == (
        f"the handlers belong to two contracts, `{HASH}` and `{OTHER_HASH}`"
    )


def test_handlers_that_serve_one_op_twice_cannot_be_served_together() -> None:
    with pytest.raises(HandlersError) as caught:
        handlers(CREATE).and_(handlers(CREATE))
    assert caught.value.fault is HandlersFault.OP_HANDLED_TWICE


def test_serving_together_changes_neither_set() -> None:
    first, second = handlers(CREATE), handlers(QUOTE)
    first.and_(second)
    assert list(first.ops()) == [CREATE]
    assert list(second.ops()) == [QUOTE]
