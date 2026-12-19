"""The access token every call of a client carries.

Fetched from the token endpoint before the first call, and renewed once two thirds of its lifetime
have passed.
"""

from __future__ import annotations

import json
import uuid
from dataclasses import dataclass
from typing import TYPE_CHECKING

from ostrel.config import (
    ClientSecretCredentials,
    FederationCredentials,
)

if TYPE_CHECKING:
    from collections.abc import Awaitable, Callable
    from pathlib import Path

    from ostrel.config import ClientId, Credentials, Endpoint
    from ostrel.timing import Time

CLIENT_CREDENTIALS = "client_credentials"
JWT_BEARER = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer"
_REFUSALS = (400, 401)
_ISSUED = 200
_SERVER_ERRORS = 500
_RENEW_AFTER = 2 / 3
_UNREADABLE = "it cannot be read as one"
_NO_ACCESS_TOKEN = "it names no access token"  # noqa: S105
_EMPTY_ACCESS_TOKEN = "its access token is empty"  # noqa: S105
_NO_LIFETIME = "it says nothing about how long its token lives, so the sdk cannot renew it"
_ZERO_LIFETIME = "its access token lives for no time at all"


class AccessToken:
    """The token a client sends with every call. Never printed."""

    def __init__(self, token: str) -> None:
        self._token = token

    def expose(self) -> str:
        """The token itself, for the one header that carries it."""
        return self._token

    def __eq__(self, other: object) -> bool:
        if not isinstance(other, AccessToken):
            return NotImplemented
        return self._token == other._token

    def __hash__(self) -> int:
        return hash(self._token)

    def __repr__(self) -> str:
        return "AccessToken(<redacted>)"


@dataclass(frozen=True)
class TokenForm:
    """The form a token request posts. It prints the names of its fields and none of the values."""

    fields: tuple[tuple[str, str], ...]

    def __repr__(self) -> str:
        return f"TokenForm({[name for name, _value in self.fields]})"


@dataclass(frozen=True)
class EndpointAnswer:
    """What the token endpoint answered."""

    status: int
    body: bytes


@dataclass(frozen=True)
class TokenSource:
    """The two things a client reads from outside: its assertion file, and the token endpoint."""

    read_file: Callable[[Path], Awaitable[bytes]]
    ask: Callable[[TokenForm], Awaitable[EndpointAnswer]]


class TokenError(Exception):
    """No token could be had."""

    def is_transient(self) -> bool:
        """Whether asking again later may succeed."""
        return False


class AssertionUnreadableError(TokenError):
    def __init__(self, path: Path, error: OSError) -> None:
        super().__init__(
            f"cannot read the client assertion from `{path}`: "
            f"{error.strerror or type(error).__name__}"
        )
        self.path = path


class AssertionNotTextError(TokenError):
    def __init__(self, path: Path) -> None:
        super().__init__(f"the client assertion in `{path}` is not text")
        self.path = path


class AssertionEmptyError(TokenError):
    def __init__(self, path: Path) -> None:
        super().__init__(f"the client assertion in `{path}` is empty")
        self.path = path


class NoAudienceError(TokenError):
    def __init__(self) -> None:
        super().__init__("the client signs its assertions for a token endpoint, and was told none")


class EndpointUnreachableError(TokenError):
    def __init__(self, detail: str) -> None:
        super().__init__(f"the token endpoint cannot be reached: {detail}")
        self.detail = detail

    def is_transient(self) -> bool:
        return True


class RefusedError(TokenError):
    def __init__(self, detail: str) -> None:
        super().__init__(f"the token endpoint refused the client's credentials: {detail}")
        self.detail = detail


class UnexpectedStatusError(TokenError):
    def __init__(self, status: int) -> None:
        super().__init__(f"the token endpoint answered {status}, which is no token response")
        self.status = status

    def is_transient(self) -> bool:
        return self.status >= _SERVER_ERRORS


class MalformedTokenResponseError(TokenError):
    def __init__(self, reason: str) -> None:
        super().__init__(f"the token endpoint's answer is no token response: {reason}")


def _renews_after(lifetime: float) -> float:
    return lifetime * _RENEW_AFTER


@dataclass
class _Held:
    token: AccessToken
    renew_at: float


class ClientTokens:
    """The access token of one client: fetched when first asked for, held, and fetched again at
    two thirds of its lifetime."""

    def __init__(
        self,
        credentials: Credentials,
        source: TokenSource,
        time: Time,
        *,
        token_endpoint: Endpoint | None = None,
        new_jti: Callable[[], str] = lambda: str(uuid.uuid4()),
    ) -> None:
        self._credentials = credentials
        self._source = source
        self._time = time
        self._token_endpoint = token_endpoint
        self._new_jti = new_jti
        self._given_wall = time.given_wall()
        self._wall_at_start = time.wall()
        self._started = time.now()
        self._held: _Held | None = None

    async def token(self) -> AccessToken:
        """The token to send now, fetched unless the one held has not reached its renewal."""
        if self._held is not None and self._now() < self._held.renew_at:
            return self._held.token
        token, lifetime = await self._fetch()
        self._held = _Held(token, self._now() + _renews_after(lifetime))
        return token

    def renew(self) -> None:
        """Drops the held token, so the next call asks for another."""
        self._held = None

    def _now(self) -> float:
        if self._given_wall is not None:
            return self._given_wall()
        return self._wall_at_start + (self._time.now() - self._started)

    async def _fetch(self) -> tuple[AccessToken, float]:
        form = await self._grant()
        return _issued_token(await self._source.ask(form))

    async def _grant(self) -> TokenForm:
        credentials = self._credentials
        if isinstance(credentials, FederationCredentials):
            assertion = await self._assertion(credentials.assertion_file)
            return _federated(assertion, credentials.client_id)
        if isinstance(credentials, ClientSecretCredentials):
            return TokenForm(
                (
                    ("grant_type", CLIENT_CREDENTIALS),
                    ("client_id", credentials.client_id.text),
                    ("client_secret", credentials.secret.expose()),
                )
            )
        if self._token_endpoint is None:
            raise NoAudienceError
        assertion = credentials.key.assertion(
            credentials.client_id.text, str(self._token_endpoint), self._now(), self._new_jti()
        )
        return TokenForm(
            (
                ("grant_type", CLIENT_CREDENTIALS),
                ("client_assertion_type", JWT_BEARER),
                ("client_assertion", assertion),
                ("client_id", credentials.client_id.text),
            )
        )

    async def _assertion(self, path: Path) -> str:
        try:
            contents = await self._source.read_file(path)
        except OSError as error:
            raise AssertionUnreadableError(path, error) from error
        try:
            assertion = contents.decode("utf-8").strip()
        except UnicodeDecodeError:
            raise AssertionNotTextError(path) from None
        if not assertion:
            raise AssertionEmptyError(path)
        return assertion


def _federated(assertion: str, client_id: ClientId | None) -> TokenForm:
    fields = [
        ("grant_type", CLIENT_CREDENTIALS),
        ("client_assertion_type", JWT_BEARER),
        ("client_assertion", assertion),
    ]
    if client_id is not None:
        fields.append(("client_id", client_id.text))
    return TokenForm(tuple(fields))


def _json_object(body: bytes) -> dict[str, object] | None:
    try:
        parsed = json.loads(body)
    except ValueError:
        return None
    return parsed if isinstance(parsed, dict) else None


_U64_MAX = 2**64 - 1


def _is_text_or_absent(value: object) -> bool:
    return value is None or isinstance(value, str)


def _issued_token(answer: EndpointAnswer) -> tuple[AccessToken, float]:
    if answer.status in _REFUSALS:
        raise _refusal(answer.body) or UnexpectedStatusError(answer.status)
    if answer.status != _ISSUED:
        raise UnexpectedStatusError(answer.status)
    body = _json_object(answer.body)
    if body is None:
        raise MalformedTokenResponseError(_UNREADABLE)
    token = body.get("access_token")
    lifetime = body.get("expires_in")
    if (
        not isinstance(token, str | None)
        or isinstance(lifetime, bool)
        or not isinstance(lifetime, int | None)
        or (lifetime is not None and not 0 <= lifetime <= _U64_MAX)
    ):
        raise MalformedTokenResponseError(_UNREADABLE)
    if token is None:
        raise MalformedTokenResponseError(_NO_ACCESS_TOKEN)
    if not token:
        raise MalformedTokenResponseError(_EMPTY_ACCESS_TOKEN)
    if lifetime is None:
        raise MalformedTokenResponseError(_NO_LIFETIME)
    if lifetime == 0:
        raise MalformedTokenResponseError(_ZERO_LIFETIME)
    return AccessToken(token), float(lifetime)


def _refusal(body: bytes) -> RefusedError | None:
    refused = _json_object(body)
    error = None if refused is None else refused.get("error")
    description = None if refused is None else refused.get("error_description")
    if not (_is_text_or_absent(error) and _is_text_or_absent(description)):
        return None
    if not isinstance(error, str):
        return None
    if description:
        return RefusedError(f"{error}: {description}")
    return RefusedError(error)
