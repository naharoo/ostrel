from __future__ import annotations

import pytest

from ostrel.call import CallIdError, IdError, call_id, prefixed_id
from ostrel.responder.ids import (
    AttemptRef,
    AttemptRefError,
    RegIdError,
    attempt_ref,
    reg_id,
)

REG = "r_0192e0a0-7b3c-7000-8000-000000000001"
CALL = "c_0192e0a0-7b3c-7000-8000-000000000001"


def test_a_registration_id_is_r_and_a_version_7_uuid() -> None:
    assert reg_id(REG) == REG


@pytest.mark.parametrize(
    ("text", "reason"),
    [
        ("", "identifier is empty"),
        ("r_0192e0a0-7b3c-7000-8000-00000000000 1", "identifier contains whitespace"),
        (CALL, "identifier must start with `r_`"),
        ("r_not-a-uuid", "identifier must continue with a lowercase, hyphenated UUID"),
        (
            "r_0192E0A0-7b3c-7000-8000-000000000001",
            "identifier must continue with a lowercase, hyphenated UUID",
        ),
        (
            "r_0192e0a0-7b3c-4000-8000-000000000001",
            "identifier must hold a version 7 UUID, found version 4",
        ),
        (
            "r_0192e0a0-7b3c-7000-c000-000000000001",
            "identifier must hold an RFC 9562 variant UUID",
        ),
    ],
)
def test_text_that_is_no_registration_id_is_refused_with_the_reason(text: str, reason: str) -> None:
    with pytest.raises(RegIdError) as refused:
        reg_id(text)
    assert str(refused.value) == reason
    assert isinstance(refused.value, IdError)


def test_a_call_id_is_a_prefixed_id_and_its_refusal_is_a_call_id_error() -> None:
    assert prefixed_id(CALL, "c_") == CALL
    with pytest.raises(CallIdError, match="identifier must start with `c_`"):
        call_id(REG)
    with pytest.raises(IdError, match="identifier is empty") as plain:
        prefixed_id("", "x_")
    assert type(plain.value) is IdError


def test_an_attempt_names_its_call_its_branch_and_its_number() -> None:
    attempt = attempt_ref(CALL, "", 3)
    assert attempt == AttemptRef(CALL, "", 3)
    assert str(attempt) == f"{CALL}//3"
    assert attempt_ref(CALL, "emea", 1).branch == "emea"


def test_attempts_order_by_call_branch_and_number() -> None:
    first, second, third = (
        AttemptRef(CALL, "", 2),
        AttemptRef(CALL, "a", 1),
        AttemptRef(CALL, "a", 2),
    )
    assert sorted([third, first, second], key=AttemptRef.order) == [first, second, third]


@pytest.mark.parametrize(
    ("call", "branch", "number"),
    [
        ("not-a-call", "", 1),
        (CALL, "Not A Group", 1),
        (CALL, "", 0),
        (CALL, "", -1),
    ],
)
def test_an_attempt_that_is_no_attempt_is_refused_with_the_text_it_was_named_by(
    call: str, branch: str, number: int
) -> None:
    with pytest.raises(AttemptRefError) as refused:
        attempt_ref(call, branch, number)
    assert str(refused.value) == f"{call}/{branch}/{number}"
