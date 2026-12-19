from __future__ import annotations

from ostrel.responder.attributes import Attributes
from ostrel.responder.details import ForwardedToken, Identity


def test_the_token_a_call_forwards_is_exposed_on_request_and_never_printed() -> None:
    token = ForwardedToken("eyJ.secret.value")
    assert token.expose() == "eyJ.secret.value"
    assert "secret" not in repr(token)
    assert str(token) == "ForwardedToken(<redacted>)"
    assert repr(token) == "ForwardedToken(<redacted>)"
    assert token == ForwardedToken("eyJ.secret.value")
    assert token != ForwardedToken("other")
    assert token != "eyJ.secret.value"  # noqa: S105
    assert hash(token) == hash(ForwardedToken("eyJ.secret.value"))


def test_an_identity_tells_its_id_its_labels_and_its_attributes() -> None:
    identity = Identity("billing", {"team": "pay"}, Attributes.of({}))
    assert (identity.id, identity.labels) == ("billing", {"team": "pay"})
    assert identity.attributes is not None
