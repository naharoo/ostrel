"""Private keys as the JWKs a client is given, and the means to check what they sign."""

from __future__ import annotations

import base64
import json

from cryptography.hazmat.primitives.asymmetric import ec, ed25519, rsa
from cryptography.hazmat.primitives.serialization import Encoding, NoEncryption, PrivateFormat


def b64(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def unb64(text: str) -> bytes:
    return base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))


def integer(value: int) -> str:
    return b64(value.to_bytes(max(1, (value.bit_length() + 7) // 8), "big"))


def ed25519_key() -> tuple[dict[str, str], ed25519.Ed25519PrivateKey]:
    key = ed25519.Ed25519PrivateKey.generate()
    seed = key.private_bytes(Encoding.Raw, PrivateFormat.Raw, NoEncryption())
    public = key.public_key().public_bytes_raw()
    return {"kty": "OKP", "crv": "Ed25519", "x": b64(public), "d": b64(seed)}, key


def p256_key() -> tuple[dict[str, str], ec.EllipticCurvePrivateKey]:
    key = ec.generate_private_key(ec.SECP256R1())
    numbers = key.private_numbers()
    point = numbers.public_numbers
    jwk = {
        "kty": "EC",
        "crv": "P-256",
        "x": b64(point.x.to_bytes(32, "big")),
        "y": b64(point.y.to_bytes(32, "big")),
        "d": b64(numbers.private_value.to_bytes(32, "big")),
    }
    return jwk, key


def rsa_key() -> tuple[dict[str, str], rsa.RSAPrivateKey]:
    key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    numbers = key.private_numbers()
    public = numbers.public_numbers
    jwk = {
        "kty": "RSA",
        "n": integer(public.n),
        "e": integer(public.e),
        "d": integer(numbers.d),
        "p": integer(numbers.p),
        "q": integer(numbers.q),
        "dp": integer(numbers.dmp1),
        "dq": integer(numbers.dmq1),
        "qi": integer(numbers.iqmp),
    }
    return jwk, key


def as_text(jwk: dict[str, str], **more: str) -> str:
    return json.dumps({**jwk, **more})
