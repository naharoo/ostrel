from __future__ import annotations

import logging
from typing import TYPE_CHECKING

import pytest

from ostrel.assertion import PrivateKey
from ostrel.config import ClientSecret
from ostrel.responder.details import CallDetails, ForwardedToken, Identity
from ostrel.responder.ids import AttemptRef
from ostrel.token import AccessToken
from support.keys import as_text, ed25519_key

if TYPE_CHECKING:
    from ostrel.secret import Redacted

SECRET = "s3cr3t-value"  # noqa: S105
CALL = "c_0192e0a0-7b3c-7000-8000-000000000001"


JWK, _ = ed25519_key()
KEY_MATERIAL = JWK["d"]


def holders() -> list[Redacted]:
    return [
        AccessToken(SECRET),
        ClientSecret(SECRET),
        ForwardedToken(SECRET),
        PrivateKey.from_jwk(as_text(JWK)),
    ]


def names() -> list[str]:
    return ["AccessToken", "ClientSecret", "ForwardedToken", "PrivateKey"]


@pytest.mark.parametrize("index", range(4))
def test_every_secret_holder_shows_only_its_name_by_str_and_by_repr(index: int) -> None:
    holder, name = holders()[index], names()[index]
    assert str(holder) == f"{name}(<redacted>)"
    assert repr(holder) == f"{name}(<redacted>)"


@pytest.mark.parametrize("index", range(4))
def test_a_secret_holder_in_a_container_an_fstring_or_a_log_prints_no_part_of_the_secret(
    index: int, caplog: pytest.LogCaptureFixture
) -> None:
    holder = holders()[index]
    caplog.set_level(logging.DEBUG)
    logging.getLogger("t").debug("%r %s %s", holder, holder, {"t": holder})
    shown = [str([holder]), str({"t": holder}), f"{holder!r}", f"{holder}", caplog.text]
    assert all("s3cr3t" not in text and KEY_MATERIAL not in text for text in shown)
    assert all(names()[index] in text for text in shown)


def test_call_details_and_the_errors_around_a_forwarded_token_print_no_part_of_it() -> None:
    details = CallDetails(
        attempt=AttemptRef(CALL, "", 1),
        deadline=1.0,
        attempt_deadline=None,
        declared_errors=(),
        request_type="",
        response_type="",
        idempotency_key=None,
        metadata={},
        client=Identity("c", {}, None),
        user=None,
        tenant="",
        forwarded_token=ForwardedToken(SECRET),
    )
    assert "s3cr3t" not in repr(details)
    assert "s3cr3t" not in str(details)
    assert "forwarded_token" not in repr(details)
    assert details.forwarded_token is not None
    assert details.forwarded_token.expose() == SECRET


def test_the_secret_is_still_given_up_on_request_and_compared_by_value() -> None:
    assert ForwardedToken(SECRET).expose() == SECRET
    assert ForwardedToken(SECRET) == ForwardedToken(SECRET)
    assert ForwardedToken(SECRET) != ForwardedToken("other")
    assert hash(ForwardedToken(SECRET)) == hash(ForwardedToken(SECRET))
