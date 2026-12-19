"""The assertion a client signs with its own key to authenticate at the token endpoint (RFC 7523).

One assertion per token request, valid for a minute, with a `jti` of its own.
"""

from __future__ import annotations

import base64
import binascii
import json
from typing import TYPE_CHECKING, Protocol

from cryptography.exceptions import InvalidKey
from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.asymmetric import ec, ed25519, padding, rsa
from cryptography.hazmat.primitives.asymmetric.utils import decode_dss_signature

if TYPE_CHECKING:
    from collections.abc import Mapping

LIFETIME_SECONDS = 60
_P256_COORDINATE_BYTES = 32


class PrivateKeyError(Exception):
    """A JWK is no private key the SDK can sign with. It never quotes the key."""


class NotJsonError(PrivateKeyError):
    def __init__(self) -> None:
        super().__init__("it is no JSON object")


class MissingMemberError(PrivateKeyError):
    def __init__(self, member: str) -> None:
        super().__init__(f"it has no `{member}` member")
        self.member = member


class NotBase64Error(PrivateKeyError):
    def __init__(self, member: str) -> None:
        super().__init__(f"its `{member}` member is not base64url text")
        self.member = member


class UnsupportedKeyTypeError(PrivateKeyError):
    def __init__(self, kty: str) -> None:
        super().__init__(
            f"its key type `{kty}` is not one the sdk signs with; use `OKP`, `EC` or `RSA`"
        )
        self.kty = kty


class UnsupportedCurveError(PrivateKeyError):
    def __init__(self, crv: str) -> None:
        super().__init__(
            f"its curve `{crv}` is not one the sdk signs with; use `Ed25519` or `P-256`"
        )
        self.crv = crv


class KeyRejectedError(PrivateKeyError):
    def __init__(self) -> None:
        super().__init__("its members do not make a usable private key")


class _Signer(Protocol):
    algorithm: str

    def sign(self, data: bytes) -> bytes: ...


class _Ed25519:
    algorithm = "EdDSA"

    def __init__(self, key: ed25519.Ed25519PrivateKey) -> None:
        self._key = key

    def sign(self, data: bytes) -> bytes:
        return self._key.sign(data)


class _Es256:
    algorithm = "ES256"

    def __init__(self, key: ec.EllipticCurvePrivateKey) -> None:
        self._key = key

    def sign(self, data: bytes) -> bytes:
        r, s = decode_dss_signature(self._key.sign(data, ec.ECDSA(hashes.SHA256())))
        return r.to_bytes(_P256_COORDINATE_BYTES, "big") + s.to_bytes(_P256_COORDINATE_BYTES, "big")


class _Rs256:
    algorithm = "RS256"

    def __init__(self, key: rsa.RSAPrivateKey) -> None:
        self._key = key

    def sign(self, data: bytes) -> bytes:
        return self._key.sign(data, padding.PKCS1v15(), hashes.SHA256())


def _base64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def _text(jwk: Mapping[str, object], member: str) -> str:
    if member not in jwk:
        raise MissingMemberError(member)
    value = jwk[member]
    if not isinstance(value, str):
        raise NotBase64Error(member)
    return value


def _bytes(jwk: Mapping[str, object], member: str) -> bytes:
    text = _text(jwk, member)
    standard = text.replace("-", "+").replace("_", "/")
    try:
        return base64.b64decode(standard + "=" * (-len(standard) % 4), validate=True)
    except binascii.Error:
        raise NotBase64Error(member) from None


def _number(jwk: Mapping[str, object], member: str) -> int:
    return int.from_bytes(_bytes(jwk, member), "big")


def _curve(jwk: Mapping[str, object], supported: str) -> None:
    found = _text(jwk, "crv")
    if found != supported:
        raise UnsupportedCurveError(found)


def _ed25519(jwk: Mapping[str, object]) -> _Signer:
    _curve(jwk, "Ed25519")
    public = _bytes(jwk, "x")
    seed = _bytes(jwk, "d")
    try:
        key = ed25519.Ed25519PrivateKey.from_private_bytes(seed)
    except ValueError:
        raise KeyRejectedError from None
    if key.public_key().public_bytes_raw() != public:
        raise KeyRejectedError
    return _Ed25519(key)


def _es256(jwk: Mapping[str, object]) -> _Signer:
    _curve(jwk, "P-256")
    x, y, d = _bytes(jwk, "x"), _bytes(jwk, "y"), _bytes(jwk, "d")
    try:
        key = ec.derive_private_key(int.from_bytes(d, "big"), ec.SECP256R1())
    except (ValueError, InvalidKey):
        raise KeyRejectedError from None
    point = key.public_key().public_numbers()
    coordinates = (point.x.to_bytes(_P256_COORDINATE_BYTES, "big"), point.y.to_bytes(32, "big"))
    if (x, y) != coordinates:
        raise KeyRejectedError
    return _Es256(key)


def _rs256(jwk: Mapping[str, object]) -> _Signer:
    numbers = {
        member: _number(jwk, member) for member in ("n", "e", "d", "p", "q", "dp", "dq", "qi")
    }
    try:
        key = rsa.RSAPrivateNumbers(
            p=numbers["p"],
            q=numbers["q"],
            d=numbers["d"],
            dmp1=numbers["dp"],
            dmq1=numbers["dq"],
            iqmp=numbers["qi"],
            public_numbers=rsa.RSAPublicNumbers(e=numbers["e"], n=numbers["n"]),
        ).private_key()
    except (ValueError, TypeError):
        raise KeyRejectedError from None
    return _Rs256(key)


class PrivateKey:
    """The private key a client signs its assertions with, as the JWK it was given as.

    Never printed, so no value formatted for a log can carry it.
    """

    def __init__(self, jwk: str, key_id: str | None, signer: _Signer) -> None:
        self._jwk = jwk
        self._key_id = key_id
        self._signer = signer

    @classmethod
    def from_jwk(cls, text: str) -> PrivateKey:
        """The key a JWK holds: Ed25519 (`OKP`), ES256 (`EC`, `P-256`) or RS256 (`RSA`)."""
        try:
            jwk = json.loads(text)
        except ValueError:
            raise NotJsonError from None
        if not isinstance(jwk, dict):
            raise NotJsonError
        kty = _text(jwk, "kty")
        if kty == "OKP":
            signer = _ed25519(jwk)
        elif kty == "EC":
            signer = _es256(jwk)
        elif kty == "RSA":
            signer = _rs256(jwk)
        else:
            raise UnsupportedKeyTypeError(kty)
        key_id = jwk.get("kid")
        return cls(text, key_id if isinstance(key_id, str) else None, signer)

    @property
    def key_id(self) -> str | None:
        """The name the assertions give this key."""
        return self._key_id

    def with_key_id(self, key_id: str) -> PrivateKey:
        """The same key naming itself `key_id`, instead of by the `kid` of its JWK."""
        return PrivateKey(self._jwk, key_id, self._signer)

    def assertion(self, client_id: str, audience: str, now: float, jti: str) -> str:
        """The assertion of `client_id` for `audience`, signed at `now` seconds since the epoch."""
        header: dict[str, str] = {"alg": self._signer.algorithm}
        if self._key_id is not None:
            header["kid"] = self._key_id
        claims = {
            "iss": client_id,
            "sub": client_id,
            "aud": audience,
            "exp": int(now) + LIFETIME_SECONDS,
            "jti": jti,
        }
        signed = f"{_encode(header)}.{_encode(claims)}"
        return f"{signed}.{_base64url(self._signer.sign(signed.encode('ascii')))}"

    def __eq__(self, other: object) -> bool:
        if not isinstance(other, PrivateKey):
            return NotImplemented
        return (self._jwk, self._key_id) == (other._jwk, other._key_id)

    def __hash__(self) -> int:
        return hash((self._jwk, self._key_id))

    def __repr__(self) -> str:
        return "PrivateKey(<redacted>)"


def _encode(value: Mapping[str, object]) -> str:
    return _base64url(json.dumps(value, separators=(",", ":")).encode("utf-8"))
