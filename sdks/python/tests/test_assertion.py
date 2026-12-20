"""The assertion a client signs with its own key to authenticate at the token endpoint."""

from __future__ import annotations

import json

import pytest
from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.asymmetric import ec, padding
from cryptography.hazmat.primitives.asymmetric.utils import encode_dss_signature

from ostrel.assertion import (
    KeyRejectedError,
    MissingMemberError,
    NotBase64Error,
    NotJsonError,
    PrivateKey,
    UnsupportedCurveError,
    UnsupportedKeyTypeError,
)
from support.keys import as_text, b64, ed25519_key, p256_key, rsa_key, unb64

AUDIENCE = "https://ostrel.example/oauth2/token"
CLIENT = "system:serviceaccount:payments:billing-worker"
NOW = 1_800_000_000.75


def parts(assertion: str) -> tuple[dict[str, object], dict[str, object], bytes, bytes]:
    head, body, signature = assertion.split(".")
    return (
        json.loads(unb64(head)),
        json.loads(unb64(body)),
        f"{head}.{body}".encode("ascii"),
        unb64(signature),
    )


def test_an_ed25519_key_signs_an_assertion_its_public_key_verifies() -> None:
    jwk, key = ed25519_key()
    header, claims, signed, signature = parts(
        PrivateKey.from_jwk(as_text(jwk)).assertion(CLIENT, AUDIENCE, NOW, "jti-1")
    )
    key.public_key().verify(signature, signed)
    assert header == {"alg": "EdDSA"}
    assert claims == {
        "iss": CLIENT,
        "sub": CLIENT,
        "aud": AUDIENCE,
        "exp": 1_800_000_060,
        "jti": "jti-1",
    }


def test_a_p256_key_signs_an_es256_assertion_its_public_key_verifies() -> None:
    jwk, key = p256_key()
    header, _claims, signed, signature = parts(
        PrivateKey.from_jwk(as_text(jwk)).assertion(CLIENT, AUDIENCE, NOW, "jti-1")
    )
    assert header == {"alg": "ES256"}
    assert len(signature) == 64
    der = encode_dss_signature(
        int.from_bytes(signature[:32], "big"), int.from_bytes(signature[32:], "big")
    )
    key.public_key().verify(der, signed, ec.ECDSA(hashes.SHA256()))


def test_an_rsa_key_signs_an_rs256_assertion_its_public_key_verifies() -> None:
    jwk, key = rsa_key()
    header, _claims, signed, signature = parts(
        PrivateKey.from_jwk(as_text(jwk)).assertion(CLIENT, AUDIENCE, NOW, "jti-1")
    )
    assert header == {"alg": "RS256"}
    key.public_key().verify(signature, signed, padding.PKCS1v15(), hashes.SHA256())


def test_the_key_id_of_the_jwk_names_the_key_and_one_given_replaces_it() -> None:
    jwk, _key = ed25519_key()
    key = PrivateKey.from_jwk(as_text(jwk, kid="from-the-jwk"))
    assert parts(key.assertion(CLIENT, AUDIENCE, NOW, "j"))[0] == {
        "alg": "EdDSA",
        "kid": "from-the-jwk",
    }
    named = key.with_key_id("chosen")
    assert named.key_id == "chosen"
    assert parts(named.assertion(CLIENT, AUDIENCE, NOW, "j"))[0]["kid"] == "chosen"
    assert key.key_id == "from-the-jwk"
    assert PrivateKey.from_jwk(as_text(jwk)).key_id is None


def test_every_assertion_is_valid_for_a_minute_from_the_moment_it_was_signed() -> None:
    jwk, _key = ed25519_key()
    key = PrivateKey.from_jwk(as_text(jwk))
    assert parts(key.assertion(CLIENT, AUDIENCE, 10.0, "j"))[1]["exp"] == 70
    assert parts(key.assertion(CLIENT, AUDIENCE, 10.99, "j"))[1]["exp"] == 70


def test_a_key_that_is_no_json_object_is_refused() -> None:
    for text in ("", "not json", "[]", '"text"', "3"):
        with pytest.raises(NotJsonError):
            PrivateKey.from_jwk(text)


def test_a_key_without_a_member_it_needs_names_the_member() -> None:
    jwk, _key = ed25519_key()
    for member in ("kty", "crv", "x", "d"):
        incomplete = {name: value for name, value in jwk.items() if name != member}
        with pytest.raises(MissingMemberError) as raised:
            PrivateKey.from_jwk(as_text(incomplete))
        assert raised.value.member == member


def test_a_member_that_is_not_base64url_names_the_member() -> None:
    jwk, _key = ed25519_key()
    with pytest.raises(NotBase64Error) as raised:
        PrivateKey.from_jwk(as_text(jwk, d="!!not base64!!"))
    assert raised.value.member == "d"
    with pytest.raises(NotBase64Error) as raised:
        PrivateKey.from_jwk(json.dumps({**jwk, "x": 7}))
    assert raised.value.member == "x"


def test_a_key_type_the_sdk_does_not_sign_with_is_refused() -> None:
    with pytest.raises(UnsupportedKeyTypeError) as raised:
        PrivateKey.from_jwk('{"kty":"oct","k":"AAAA"}')
    assert raised.value.kty == "oct"


def test_a_curve_the_sdk_does_not_sign_with_is_refused() -> None:
    ed, _ed_key = ed25519_key()
    with pytest.raises(UnsupportedCurveError) as raised:
        PrivateKey.from_jwk(as_text(ed, crv="X25519"))
    assert raised.value.crv == "X25519"
    p256, _p256_key = p256_key()
    with pytest.raises(UnsupportedCurveError) as other:
        PrivateKey.from_jwk(as_text(p256, crv="P-384"))
    assert other.value.crv == "P-384"


def test_members_that_do_not_make_a_key_are_refused() -> None:
    ed, _ed_key = ed25519_key()
    other_ed, _other_ed_key = ed25519_key()
    with pytest.raises(KeyRejectedError):
        PrivateKey.from_jwk(as_text(ed, x=other_ed["x"]))
    p256, _p256_key = p256_key()
    other_p256, _other_p256_key = p256_key()
    with pytest.raises(KeyRejectedError):
        PrivateKey.from_jwk(as_text(p256, d=other_p256["d"]))
    with pytest.raises(KeyRejectedError):
        PrivateKey.from_jwk(as_text(p256, x=b64(b"short")))
    rsa_jwk, _rsa_key = rsa_key()
    with pytest.raises(KeyRejectedError):
        PrivateKey.from_jwk(as_text(rsa_jwk, p=rsa_jwk["q"]))


def test_a_key_prints_nothing_of_itself_and_is_equal_to_the_key_of_the_same_jwk() -> None:
    jwk, _key = ed25519_key()
    text = as_text(jwk)
    key = PrivateKey.from_jwk(text)
    assert repr(key) == "PrivateKey(<redacted>)"
    assert str(key) == "PrivateKey(<redacted>)"
    assert jwk["d"] not in repr(key)
    assert key == PrivateKey.from_jwk(text)
    assert key != key.with_key_id("other")
    assert key != PrivateKey.from_jwk(as_text(ed25519_key()[0]))
    assert key != object()


def test_a_seed_or_a_scalar_that_cannot_be_a_private_key_is_refused() -> None:
    ed, _ed_key = ed25519_key()
    with pytest.raises(KeyRejectedError):
        PrivateKey.from_jwk(as_text(ed, d=b64(b"short")))
    p256, _p256_key = p256_key()
    with pytest.raises(KeyRejectedError):
        PrivateKey.from_jwk(as_text(p256, d=b64(bytes(32))))


def test_keys_of_one_jwk_hash_alike() -> None:
    ed, _ed_key = ed25519_key()
    text = as_text(ed)
    assert hash(PrivateKey.from_jwk(text)) == hash(PrivateKey.from_jwk(text))
    assert len({PrivateKey.from_jwk(text), PrivateKey.from_jwk(text)}) == 1
