"""What a caller needs to reach Ostrel: the endpoint, the token endpoint, the credentials a client
authenticates with and the roots its certificate is verified against.

Every setting has an environment variable, and a setting given in code wins over it.
"""

from __future__ import annotations

import enum
import os
import re
from dataclasses import dataclass, replace
from pathlib import Path
from typing import TYPE_CHECKING
from urllib.parse import urlsplit

from ostrel.assertion import PrivateKey, PrivateKeyError
from ostrel.bounds import Bounds, BoundsError

if TYPE_CHECKING:
    from collections.abc import Callable

ENDPOINT = "OSTREL_ENDPOINT"
"""Names the gateway a caller reaches, such as `http://ostrel.ostrel.svc:7700`."""

TOKEN_ENDPOINT = "OSTREL_TOKEN_ENDPOINT"  # noqa: S105
"""Names the token endpoint a client obtains its access tokens from, when it is not the one the
endpoint serves."""

AUTH = "OSTREL_AUTH"
"""Names the method a client authenticates with."""

CLIENT_ASSERTION_FILE = "OSTREL_CLIENT_ASSERTION_FILE"
"""Names the file a federated client's assertion is projected into."""

CLIENT_ID = "OSTREL_CLIENT_ID"
"""Names the client the caller authenticates as."""

CLIENT_SECRET = "OSTREL_CLIENT_SECRET"  # noqa: S105
"""Holds the secret of a client that authenticates with one."""

PRIVATE_KEY = "OSTREL_PRIVATE_KEY"
"""Holds the private JWK of a client that authenticates with `private_key_jwt`."""

PRIVATE_KEY_FILE = "OSTREL_PRIVATE_KEY_FILE"
"""Names the file holding the private JWK of a client that authenticates with `private_key_jwt`."""

KEY_ID = "OSTREL_KEY_ID"
"""Names the key in the assertions of a `private_key_jwt` client, in place of its JWK's `kid`."""

TLS_CA_FILE = "OSTREL_TLS_CA_FILE"
"""Names the file holding the certificate authority that signed the gateway's certificate."""

DEFAULT_CLIENT_ASSERTION_FILE = Path("/var/run/secrets/ostrel/token")
"""Where a platform projects a federated client's assertion unless another file is named."""

TOKEN_PATH = "/oauth2/token"  # noqa: S105
_SCHEME = re.compile(r"^([A-Za-z][A-Za-z0-9+.\-]*)://")
_DEFAULT_PORTS = {"http": 80, "https": 443}


class ConfigError(Exception):
    """A client cannot be configured."""


class EndpointError(Exception):
    """A text is no gateway endpoint."""


class EmptyEndpointError(EndpointError):
    def __init__(self) -> None:
        super().__init__("an endpoint is empty")


class MalformedEndpointUriError(EndpointError):
    def __init__(self) -> None:
        super().__init__("an endpoint is no uri")


class SchemeMissingError(EndpointError):
    def __init__(self) -> None:
        super().__init__("an endpoint must name the scheme `http` or `https`")


class SchemeUnknownError(EndpointError):
    def __init__(self, scheme: str) -> None:
        super().__init__(f"`{scheme}` is no endpoint scheme; use `http` or `https`")
        self.scheme = scheme


class HostMissingError(EndpointError):
    def __init__(self) -> None:
        super().__init__("an endpoint must name a host")


class ClientIdError(Exception):
    """A text is no client id."""


class EmptyClientIdError(ClientIdError):
    def __init__(self) -> None:
        super().__init__("a client id is empty")


class WhitespaceInClientIdError(ClientIdError):
    def __init__(self) -> None:
        super().__init__("a client id contains whitespace")


class EmptyClientSecretError(ValueError):
    def __init__(self) -> None:
        super().__init__("a client secret is empty")


class EndpointMissingError(ConfigError):
    def __init__(self) -> None:
        super().__init__(f"`{ENDPOINT}` is required and names the gateway a caller reaches")


class EmptySettingError(ConfigError):
    def __init__(self, key: str) -> None:
        super().__init__(f"`{key}` is set to nothing")
        self.key = key


class MalformedEndpointError(ConfigError):
    def __init__(self, key: str, error: EndpointError) -> None:
        super().__init__(f"`{key}` is no endpoint: {error}")
        self.key = key
        self.error = error


class MalformedClientIdError(ConfigError):
    def __init__(self, key: str, error: ClientIdError) -> None:
        super().__init__(f"`{key}` is no client id: {error}")
        self.key = key
        self.error = error


class InvalidBoundsError(ConfigError):
    def __init__(self, error: BoundsError) -> None:
        super().__init__(str(error))
        self.error = error


class UnknownAuthMethodError(ConfigError):
    def __init__(self, value: str) -> None:
        super().__init__(
            f"`{AUTH}` is `{value}`, which is no client authentication method; use "
            "`federation`, `client_secret` or `private_key_jwt`"
        )
        self.value = value


class NoAuthMethodError(ConfigError):
    def __init__(self, assertion_file: Path) -> None:
        super().__init__(
            f"no client authentication method: set `{AUTH}`, or project a client assertion "
            f"into `{assertion_file}`"
        )
        self.assertion_file = assertion_file


class PrivateKeyMissingError(ConfigError):
    def __init__(self) -> None:
        super().__init__(
            f"`private_key_jwt` needs the client's private JWK, in `{PRIVATE_KEY}` "
            f"or `{PRIVATE_KEY_FILE}`"
        )


class PrivateKeyTwiceError(ConfigError):
    def __init__(self) -> None:
        super().__init__(f"`{PRIVATE_KEY}` and `{PRIVATE_KEY_FILE}` are both set; set one of them")


class PrivateKeyFileUnreadableError(ConfigError):
    def __init__(self, path: Path, error: OSError) -> None:
        super().__init__(
            f"cannot read the private key from `{path}`: {error.strerror or type(error).__name__}"
        )
        self.path = path


class PrivateKeyMalformedError(ConfigError):
    def __init__(self, origin: str, error: PrivateKeyError) -> None:
        super().__init__(f"the private key in {origin} is unusable: {error}")
        self.origin = origin
        self.error = error


class ClientIdMissingError(ConfigError):
    def __init__(self) -> None:
        super().__init__(
            f"`{AuthMethod.CLIENT_SECRET.value}` and `{AuthMethod.PRIVATE_KEY_JWT.value}` "
            f"need the id of the client they belong to, in `{CLIENT_ID}`"
        )


class ClientSecretMissingError(ConfigError):
    def __init__(self) -> None:
        super().__init__(f"`client_secret` needs the client's secret, in `{CLIENT_SECRET}`")


@dataclass(frozen=True)
class Endpoint:
    """The address of a gateway listener, or of the token endpoint it serves: an absolute `http` or
    `https` URI."""

    text: str
    is_tls: bool
    host: str
    port: int

    @classmethod
    def parse(cls, text: str) -> Endpoint:
        if not text:
            raise EmptyEndpointError
        if any(character.isspace() or character == "#" for character in text):
            raise MalformedEndpointUriError
        matched = _SCHEME.match(text)
        if matched is None:
            raise SchemeMissingError
        scheme = matched.group(1).lower()
        if scheme not in _DEFAULT_PORTS:
            raise SchemeUnknownError(matched.group(1))
        try:
            parts = urlsplit(text)
            host = parts.hostname
            port = parts.port
        except ValueError:
            raise MalformedEndpointUriError from None
        if not host:
            raise HostMissingError
        rebuilt = f"{scheme}://{parts.netloc}{parts.path or '/'}"
        if parts.query:
            rebuilt += f"?{parts.query}"
        return cls(rebuilt, scheme == "https", host, port or _DEFAULT_PORTS[scheme])

    def serving_tokens(self) -> Endpoint:
        """The token endpoint this endpoint serves, which a client uses unless given another."""
        return Endpoint.parse(f"{self.text.rstrip('/')}{TOKEN_PATH}")

    def __str__(self) -> str:
        return self.text


@dataclass(frozen=True)
class ClientId:
    """Identifies the client a caller authenticates as, e.g.
    `system:serviceaccount:payments:billing-worker`."""

    text: str

    @classmethod
    def parse(cls, text: str) -> ClientId:
        if not text:
            raise EmptyClientIdError
        if any(character.isspace() for character in text):
            raise WhitespaceInClientIdError
        return cls(text)

    def __str__(self) -> str:
        return self.text


class ClientSecret:
    """The secret of a client that authenticates with one. Never printed, so it cannot reach a log
    through a configuration that was formatted for debugging."""

    def __init__(self, secret: str) -> None:
        if not secret:
            raise EmptyClientSecretError
        self._secret = secret

    def expose(self) -> str:
        """The secret itself, for the one request that sends it."""
        return self._secret

    def __eq__(self, other: object) -> bool:
        if not isinstance(other, ClientSecret):
            return NotImplemented
        return self._secret == other._secret

    def __hash__(self) -> int:
        return hash(self._secret)

    def __repr__(self) -> str:
        return "ClientSecret(<redacted>)"

    __str__ = __repr__


class AuthMethod(enum.Enum):
    """How a client authenticates at the token endpoint."""

    FEDERATION = "federation"
    """A client assertion a platform projects into a file, signed by a trusted external issuer."""

    CLIENT_SECRET = "client_secret"  # noqa: S105
    """The client's own secret."""

    PRIVATE_KEY_JWT = "private_key_jwt"
    """An assertion the client signs with its own key."""

    @classmethod
    def parse(cls, text: str) -> AuthMethod:
        for method in cls:
            if method.value == text:
                return method
        raise UnknownAuthMethodError(text)


@dataclass(frozen=True)
class FederationCredentials:
    """A client assertion read from `assertion_file` at every token request, since a platform
    reprojects it before it expires."""

    assertion_file: Path
    client_id: ClientId | None


@dataclass(frozen=True)
class ClientSecretCredentials:
    client_id: ClientId
    secret: ClientSecret


@dataclass(frozen=True)
class PrivateKeyJwtCredentials:
    """An assertion the client signs with `key` at every token request, for the token endpoint."""

    client_id: ClientId
    key: PrivateKey


Credentials = FederationCredentials | ClientSecretCredentials | PrivateKeyJwtCredentials


@dataclass(frozen=True)
class Environment:
    """Where the settings that were not given in code are read from."""

    var: Callable[[str], str | None]
    file_exists: Callable[[Path], bool]
    read_file: Callable[[Path], str]

    @classmethod
    def process(cls) -> Environment:
        """The environment of this process: its variables and its files."""
        return cls(
            var=os.environ.get,
            file_exists=lambda path: path.exists(),
            read_file=lambda path: path.read_text(encoding="utf-8"),
        )

    def setting(self, key: str) -> str | None:
        """The value of a setting's variable. A variable set to nothing is a mistake rather than
        an unset setting."""
        value = self.var(key)
        if value is None:
            return None
        if not value:
            raise EmptySettingError(key)
        return value

    def endpoint(self, key: str) -> Endpoint | None:
        value = self.setting(key)
        if value is None:
            return None
        try:
            return Endpoint.parse(value)
        except EndpointError as error:
            raise MalformedEndpointError(key, error) from error

    def client_id(self, key: str) -> ClientId | None:
        value = self.setting(key)
        if value is None:
            return None
        try:
            return ClientId.parse(value)
        except ClientIdError as error:
            raise MalformedClientIdError(key, error) from error


@dataclass(frozen=True)
class Config:
    """The configuration of one client, with every setting resolved."""

    endpoint: Endpoint
    token_endpoint: Endpoint
    credentials: Credentials
    certificate_authority: Path | None
    """The file holding the certificate authority that signed the gateway's certificate, which
    replaces the system roots. Only a TLS endpoint verifies a certificate at all."""
    bounds: Bounds

    @classmethod
    def new(cls, endpoint: Endpoint, credentials: Credentials) -> Config:
        """A configuration built in code: the token endpoint is the one the gateway endpoint serves,
        and no certificate authority replaces the system roots."""
        return cls(endpoint, endpoint.serving_tokens(), credentials, None, Bounds())

    @classmethod
    def from_env(cls) -> Config:
        """The configuration of this process, every setting from its environment variable."""
        return Settings().resolve(Environment.process())

    def with_bounds(self, bounds: Bounds) -> Config:
        return replace(self, bounds=bounds)

    def with_token_endpoint(self, token_endpoint: Endpoint) -> Config:
        return replace(self, token_endpoint=token_endpoint)

    def with_certificate_authority(self, file: Path) -> Config:
        return replace(self, certificate_authority=file)


@dataclass(frozen=True, kw_only=True)
class Settings:
    """The settings given in code, each winning over the variable of the same setting."""

    endpoint: Endpoint | None = None
    token_endpoint: Endpoint | None = None
    auth: AuthMethod | None = None
    client_assertion_file: Path | None = None
    client_id: ClientId | None = None
    client_secret: ClientSecret | None = None
    private_key: PrivateKey | None = None
    private_key_file: Path | None = None
    key_id: str | None = None
    certificate_authority: Path | None = None
    bounds: Bounds | None = None

    def resolve(self, environment: Environment | None = None) -> Config:
        """The configuration these settings and `environment` describe together."""
        environment = environment or Environment.process()
        endpoint = self.endpoint or environment.endpoint(ENDPOINT)
        if endpoint is None:
            raise EndpointMissingError
        token_endpoint = (
            self.token_endpoint or environment.endpoint(TOKEN_ENDPOINT) or endpoint.serving_tokens()
        )
        authority = self.certificate_authority
        if authority is None and (named := environment.setting(TLS_CA_FILE)) is not None:
            authority = Path(named)
        bounds = self.bounds or Bounds()
        try:
            bounds.check()
        except BoundsError as error:
            raise InvalidBoundsError(error) from error
        return Config(endpoint, token_endpoint, self._credentials(environment), authority, bounds)

    def _credentials(self, environment: Environment) -> Credentials:
        assertion_file = self.client_assertion_file
        if assertion_file is None:
            named_file = environment.setting(CLIENT_ASSERTION_FILE)
            assertion_file = Path(named_file) if named_file else DEFAULT_CLIENT_ASSERTION_FILE
        method = self.auth
        if method is None:
            named = environment.setting(AUTH)
            if named is not None:
                method = AuthMethod.parse(named)
            elif environment.file_exists(assertion_file):
                method = AuthMethod.FEDERATION
            else:
                raise NoAuthMethodError(assertion_file)
        client_id = self.client_id or environment.client_id(CLIENT_ID)
        if method is AuthMethod.FEDERATION:
            return FederationCredentials(assertion_file, client_id)
        if client_id is None:
            raise ClientIdMissingError
        if method is AuthMethod.CLIENT_SECRET:
            return ClientSecretCredentials(client_id, self._client_secret(environment))
        return PrivateKeyJwtCredentials(client_id, self._private_key(environment))

    def _client_secret(self, environment: Environment) -> ClientSecret:
        if self.client_secret is not None:
            return self.client_secret
        value = environment.setting(CLIENT_SECRET)
        if value is None:
            raise ClientSecretMissingError
        return ClientSecret(value)

    def _private_key(self, environment: Environment) -> PrivateKey:
        if self.private_key is not None:
            key = self.private_key
        elif self.private_key_file is not None:
            key = _key_in_file(environment, self.private_key_file)
        else:
            text = environment.setting(PRIVATE_KEY)
            named_file = environment.setting(PRIVATE_KEY_FILE)
            if text is not None and named_file is not None:
                raise PrivateKeyTwiceError
            if text is not None:
                try:
                    key = PrivateKey.from_jwk(text)
                except PrivateKeyError as error:
                    raise PrivateKeyMalformedError(f"`{PRIVATE_KEY}`", error) from error
            elif named_file is not None:
                key = _key_in_file(environment, Path(named_file))
            else:
                raise PrivateKeyMissingError
        key_id = self.key_id or environment.setting(KEY_ID)
        return key.with_key_id(key_id) if key_id is not None else key


def _key_in_file(environment: Environment, path: Path) -> PrivateKey:
    try:
        text = environment.read_file(path)
    except OSError as error:
        raise PrivateKeyFileUnreadableError(path, error) from error
    try:
        return PrivateKey.from_jwk(text)
    except PrivateKeyError as error:
        raise PrivateKeyMalformedError(f"`{path}`", error) from error
