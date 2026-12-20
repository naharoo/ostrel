"""What a caller needs to reach Ostrel, resolved from code and the environment."""

from __future__ import annotations

from pathlib import Path

import pytest

from ostrel.assertion import PrivateKey
from ostrel.bounds import Bounds
from ostrel.config import (
    AuthMethod,
    ClientId,
    ClientIdError,
    ClientIdMissingError,
    ClientSecret,
    ClientSecretMissingError,
    Config,
    EmptyClientIdError,
    EmptyClientSecretError,
    EmptyEndpointError,
    EmptySettingError,
    Endpoint,
    EndpointMissingError,
    Environment,
    FederationCredentials,
    HostMissingError,
    InvalidBoundsError,
    MalformedClientIdError,
    MalformedEndpointError,
    MalformedEndpointUriError,
    NoAuthMethodError,
    PrivateKeyFileUnreadableError,
    PrivateKeyJwtCredentials,
    PrivateKeyMalformedError,
    PrivateKeyMissingError,
    PrivateKeyTwiceError,
    SchemeMissingError,
    SchemeUnknownError,
    Settings,
    UnknownAuthMethodError,
)
from ostrel.config import ClientSecretCredentials as SecretCredentials
from support.environment import FakeEnvironment
from support.keys import as_text, ed25519_key

ENDPOINT = "http://ostrel.ostrel.svc:7700"
JWK = as_text(ed25519_key()[0])


def with_a_secret() -> FakeEnvironment:
    return (
        FakeEnvironment()
        .with_variable("OSTREL_ENDPOINT", ENDPOINT)
        .with_variable("OSTREL_AUTH", "client_secret")
        .with_variable("OSTREL_CLIENT_ID", "billing")
        .with_variable("OSTREL_CLIENT_SECRET", "s3cr3t")
    )


def signing_environment() -> FakeEnvironment:
    return (
        FakeEnvironment()
        .with_variable("OSTREL_ENDPOINT", ENDPOINT)
        .with_variable("OSTREL_AUTH", "private_key_jwt")
        .with_variable("OSTREL_CLIENT_ID", "partner")
    )


def resolve(environment: FakeEnvironment, settings: Settings | None = None) -> Config:
    return (settings or Settings()).resolve(environment.environment())


def test_the_endpoint_comes_from_the_environment() -> None:
    config = resolve(with_a_secret())
    assert config.endpoint == Endpoint.parse(ENDPOINT)
    assert not config.endpoint.is_tls
    assert config.certificate_authority is None
    assert config.bounds == Bounds()


def test_the_token_endpoint_defaults_to_the_endpoint_serving_it() -> None:
    assert resolve(with_a_secret()).token_endpoint == Endpoint.parse(
        "http://ostrel.ostrel.svc:7700/oauth2/token"
    )


def test_the_token_endpoint_of_an_endpoint_with_a_path_keeps_the_path() -> None:
    environment = with_a_secret().with_variable(
        "OSTREL_ENDPOINT", "https://acme.example.com/ostrel/"
    )
    assert (
        str(resolve(environment).token_endpoint) == "https://acme.example.com/ostrel/oauth2/token"
    )


def test_the_token_endpoint_of_the_environment_replaces_the_default() -> None:
    environment = with_a_secret().with_variable(
        "OSTREL_TOKEN_ENDPOINT", "https://tokens.acme.com/issue"
    )
    assert str(resolve(environment).token_endpoint) == "https://tokens.acme.com/issue"


def test_an_unset_endpoint_is_rejected() -> None:
    environment = FakeEnvironment().with_variable("OSTREL_AUTH", "client_secret")
    with pytest.raises(EndpointMissingError):
        resolve(environment)


def test_a_setting_that_is_set_to_nothing_is_rejected() -> None:
    with pytest.raises(EmptySettingError) as raised:
        resolve(with_a_secret().with_variable("OSTREL_ENDPOINT", ""))
    assert raised.value.key == "OSTREL_ENDPOINT"


@pytest.mark.parametrize(
    ("text", "error"),
    [
        ("ostrel.ostrel.svc:7700", SchemeMissingError),
        ("http://:7700", HostMissingError),
        ("http://ostrel ostrel.svc", MalformedEndpointUriError),
        ("http://ostrel:port", MalformedEndpointUriError),
        ("http://ostrel/#fragment", MalformedEndpointUriError),
    ],
)
def test_an_endpoint_that_cannot_be_reached_by_its_text_is_rejected(
    text: str, error: type[Exception]
) -> None:
    with pytest.raises(MalformedEndpointError) as raised:
        resolve(with_a_secret().with_variable("OSTREL_ENDPOINT", text))
    assert raised.value.key == "OSTREL_ENDPOINT"
    assert isinstance(raised.value.error, error)


def test_an_endpoint_of_a_scheme_that_is_not_http_is_rejected() -> None:
    with pytest.raises(MalformedEndpointError) as raised:
        resolve(with_a_secret().with_variable("OSTREL_ENDPOINT", "grpc://ostrel.ostrel.svc:7700"))
    assert isinstance(raised.value.error, SchemeUnknownError)
    assert raised.value.error.scheme == "grpc"


def test_an_endpoint_that_is_nothing_is_rejected() -> None:
    with pytest.raises(EmptyEndpointError):
        Endpoint.parse("")


def test_an_https_endpoint_is_the_one_whose_certificate_is_verified() -> None:
    assert Endpoint.parse("https://acme.example.com").is_tls
    assert not Endpoint.parse("http://acme.example.com").is_tls


def test_an_endpoint_reads_back_the_uri_it_was_parsed_from() -> None:
    parsed = Endpoint.parse(ENDPOINT)
    assert (parsed.text, str(parsed)) == (ENDPOINT + "/", ENDPOINT + "/")
    assert (
        Endpoint.parse("https://acme.example.com/a/b?c=d").text
        == "https://acme.example.com/a/b?c=d"
    )
    assert Endpoint.parse("http://acme.example.com?c=d").text == "http://acme.example.com/?c=d"


def test_an_endpoint_names_the_host_and_the_port_a_connection_is_made_to() -> None:
    assert (Endpoint.parse(ENDPOINT).host, Endpoint.parse(ENDPOINT).port) == (
        "ostrel.ostrel.svc",
        7700,
    )
    assert Endpoint.parse("http://acme.example.com").port == 80
    assert Endpoint.parse("https://acme.example.com").port == 443


def test_federation_is_the_method_of_a_client_whose_assertion_is_projected() -> None:
    environment = FakeEnvironment().with_variable("OSTREL_ENDPOINT", ENDPOINT)
    environment.with_file("/var/run/secrets/ostrel/token", "assertion")
    assert resolve(environment).credentials == FederationCredentials(
        assertion_file=Path("/var/run/secrets/ostrel/token"), client_id=None
    )


def test_a_client_with_neither_a_method_nor_a_projected_assertion_is_rejected() -> None:
    environment = FakeEnvironment().with_variable("OSTREL_ENDPOINT", ENDPOINT)
    with pytest.raises(NoAuthMethodError) as raised:
        resolve(environment)
    assert raised.value.assertion_file == Path("/var/run/secrets/ostrel/token")


def test_the_assertion_file_of_the_environment_replaces_the_projected_default() -> None:
    environment = (
        FakeEnvironment()
        .with_variable("OSTREL_ENDPOINT", ENDPOINT)
        .with_variable("OSTREL_CLIENT_ASSERTION_FILE", "/run/other")
        .with_file("/run/other", "assertion")
    )
    assert resolve(environment).credentials == FederationCredentials(Path("/run/other"), None)


def test_a_named_federation_method_needs_no_assertion_yet() -> None:
    environment = (
        FakeEnvironment()
        .with_variable("OSTREL_ENDPOINT", ENDPOINT)
        .with_variable("OSTREL_AUTH", "federation")
    )
    assert isinstance(resolve(environment).credentials, FederationCredentials)


def test_a_federated_client_may_name_its_own_id() -> None:
    environment = (
        FakeEnvironment()
        .with_variable("OSTREL_ENDPOINT", ENDPOINT)
        .with_variable("OSTREL_AUTH", "federation")
        .with_variable("OSTREL_CLIENT_ID", "legacy-batch")
    )
    credentials = resolve(environment).credentials
    assert isinstance(credentials, FederationCredentials)
    assert credentials.client_id == ClientId.parse("legacy-batch")


def test_a_client_secret_comes_with_the_client_id_it_belongs_to() -> None:
    credentials = resolve(with_a_secret()).credentials
    assert credentials == SecretCredentials(ClientId.parse("billing"), ClientSecret("s3cr3t"))


def test_a_client_secret_method_without_a_client_id_is_rejected() -> None:
    environment = with_a_secret()
    del environment.variables["OSTREL_CLIENT_ID"]
    with pytest.raises(ClientIdMissingError):
        resolve(environment)


def test_a_client_secret_method_without_a_secret_is_rejected() -> None:
    environment = with_a_secret()
    del environment.variables["OSTREL_CLIENT_SECRET"]
    with pytest.raises(ClientSecretMissingError):
        resolve(environment)


def test_an_auth_method_that_names_nothing_is_rejected_and_says_what_is_accepted() -> None:
    environment = (
        FakeEnvironment()
        .with_variable("OSTREL_ENDPOINT", ENDPOINT)
        .with_variable("OSTREL_AUTH", "mtls")
    )
    with pytest.raises(UnknownAuthMethodError) as raised:
        resolve(environment)
    assert raised.value.value == "mtls"
    for method in ("federation", "client_secret", "private_key_jwt"):
        assert method in str(raised.value)


def test_a_private_key_client_reads_its_key_from_an_environment_variable() -> None:
    config = resolve(signing_environment().with_variable("OSTREL_PRIVATE_KEY", JWK))
    assert config.credentials == PrivateKeyJwtCredentials(
        ClientId.parse("partner"), PrivateKey.from_jwk(JWK)
    )


def test_a_private_key_client_reads_its_key_from_a_file() -> None:
    environment = signing_environment().with_variable(
        "OSTREL_PRIVATE_KEY_FILE", "/keys/partner.jwk"
    )
    environment.with_file("/keys/partner.jwk", JWK)
    credentials = resolve(environment).credentials
    assert isinstance(credentials, PrivateKeyJwtCredentials)
    assert credentials.key == PrivateKey.from_jwk(JWK)


def test_a_key_given_in_code_wins_over_the_environment() -> None:
    chosen = PrivateKey.from_jwk(as_text(ed25519_key()[0]))
    environment = signing_environment().with_variable("OSTREL_PRIVATE_KEY", JWK)
    credentials = resolve(environment, Settings(private_key=chosen)).credentials
    assert isinstance(credentials, PrivateKeyJwtCredentials)
    assert credentials.key == chosen


def test_a_key_file_given_in_code_wins_over_the_environment() -> None:
    environment = signing_environment().with_variable("OSTREL_PRIVATE_KEY", "not a jwk")
    environment.with_file("/keys/chosen.jwk", JWK)
    settings = Settings(private_key_file=Path("/keys/chosen.jwk"))
    credentials = resolve(environment, settings).credentials
    assert isinstance(credentials, PrivateKeyJwtCredentials)
    assert credentials.key == PrivateKey.from_jwk(JWK)


def test_a_key_id_names_the_key_in_the_assertions_it_signs() -> None:
    environment = signing_environment().with_variable("OSTREL_PRIVATE_KEY", JWK)
    environment.with_variable("OSTREL_KEY_ID", "from-the-environment")
    credentials = resolve(environment).credentials
    assert isinstance(credentials, PrivateKeyJwtCredentials)
    assert credentials.key.key_id == "from-the-environment"
    chosen = resolve(environment, Settings(key_id="from-code")).credentials
    assert isinstance(chosen, PrivateKeyJwtCredentials)
    assert chosen.key.key_id == "from-code"


def test_a_private_key_client_with_no_key_is_refused() -> None:
    with pytest.raises(PrivateKeyMissingError):
        resolve(signing_environment())


def test_a_private_key_client_with_a_key_in_a_variable_and_in_a_file_is_refused() -> None:
    environment = signing_environment().with_variable("OSTREL_PRIVATE_KEY", JWK)
    environment.with_variable("OSTREL_PRIVATE_KEY_FILE", "/keys/partner.jwk")
    with pytest.raises(PrivateKeyTwiceError):
        resolve(environment)


def test_a_key_file_that_cannot_be_read_is_reported_with_the_file_and_the_reason() -> None:
    environment = signing_environment().with_variable("OSTREL_PRIVATE_KEY_FILE", "/keys/gone.jwk")
    with pytest.raises(PrivateKeyFileUnreadableError) as raised:
        resolve(environment)
    assert raised.value.path == Path("/keys/gone.jwk")
    assert "No such file" in str(raised.value)
    environment.unreadable.add("/keys/gone.jwk")
    with pytest.raises(PrivateKeyFileUnreadableError) as unreadable:
        resolve(environment)
    assert "Permission denied" in str(unreadable.value)


def test_a_key_in_a_variable_that_is_no_jwk_is_reported_with_the_variable() -> None:
    with pytest.raises(PrivateKeyMalformedError) as raised:
        resolve(signing_environment().with_variable("OSTREL_PRIVATE_KEY", "nonsense"))
    assert raised.value.origin == "`OSTREL_PRIVATE_KEY`"


def test_a_key_in_a_file_that_is_no_jwk_is_reported_with_the_file() -> None:
    environment = signing_environment().with_variable("OSTREL_PRIVATE_KEY_FILE", "/keys/bad.jwk")
    environment.with_file("/keys/bad.jwk", "nonsense")
    with pytest.raises(PrivateKeyMalformedError) as raised:
        resolve(environment)
    assert raised.value.origin == "`/keys/bad.jwk`"


def test_a_key_variable_set_to_nothing_is_a_mistake() -> None:
    with pytest.raises(EmptySettingError) as raised:
        resolve(signing_environment().with_variable("OSTREL_PRIVATE_KEY", ""))
    assert raised.value.key == "OSTREL_PRIVATE_KEY"


def test_a_private_key_client_needs_the_id_of_the_client_it_belongs_to() -> None:
    environment = signing_environment().with_variable("OSTREL_PRIVATE_KEY", JWK)
    del environment.variables["OSTREL_CLIENT_ID"]
    with pytest.raises(ClientIdMissingError):
        resolve(environment)


def test_a_configuration_prints_nothing_of_the_key_or_the_secret_it_holds() -> None:
    keyed = repr(resolve(signing_environment().with_variable("OSTREL_PRIVATE_KEY", JWK)))
    assert "PrivateKey(<redacted>)" in keyed
    assert JWK not in keyed
    secret = repr(resolve(with_a_secret()))
    assert "ClientSecret(<redacted>)" in secret
    assert "s3cr3t" not in secret


def test_the_certificate_authority_comes_from_the_environment() -> None:
    environment = with_a_secret().with_variable("OSTREL_TLS_CA_FILE", "/etc/ca.pem")
    assert resolve(environment).certificate_authority == Path("/etc/ca.pem")


def test_every_setting_of_the_environment_loses_to_the_one_given_in_code() -> None:
    environment = (
        with_a_secret()
        .with_variable("OSTREL_TOKEN_ENDPOINT", "https://tokens.acme.com/issue")
        .with_variable("OSTREL_TLS_CA_FILE", "/etc/ca.pem")
    )
    settings = Settings(
        endpoint=Endpoint.parse("https://chosen.acme.com:8443"),
        token_endpoint=Endpoint.parse("https://chosen.acme.com:8443/tokens"),
        auth=AuthMethod.CLIENT_SECRET,
        client_id=ClientId.parse("chosen"),
        client_secret=ClientSecret("chosen-secret"),
        certificate_authority=Path("/etc/chosen.pem"),
        bounds=Bounds(connect=3.0),
    )
    config = resolve(environment, settings)
    assert str(config.endpoint) == "https://chosen.acme.com:8443/"
    assert str(config.token_endpoint) == "https://chosen.acme.com:8443/tokens"
    assert config.credentials == SecretCredentials(
        ClientId.parse("chosen"), ClientSecret("chosen-secret")
    )
    assert config.certificate_authority == Path("/etc/chosen.pem")
    assert config.bounds == Bounds(connect=3.0)


def test_a_secret_given_in_code_authenticates_without_an_environment() -> None:
    settings = Settings(
        endpoint=Endpoint.parse(ENDPOINT),
        auth=AuthMethod.CLIENT_SECRET,
        client_id=ClientId.parse("billing"),
        client_secret=ClientSecret("s3cr3t"),
    )
    assert resolve(FakeEnvironment(), settings).credentials == SecretCredentials(
        ClientId.parse("billing"), ClientSecret("s3cr3t")
    )


def test_a_client_id_that_is_nothing_or_has_whitespace_is_rejected() -> None:
    with pytest.raises(EmptyClientIdError):
        ClientId.parse("")
    with pytest.raises(ClientIdError):
        ClientId.parse("two words")
    assert ClientId.parse("system:serviceaccount:payments:billing-worker").text == (
        "system:serviceaccount:payments:billing-worker"
    )


def test_a_client_id_of_the_environment_that_is_no_client_id_is_rejected() -> None:
    with pytest.raises(MalformedClientIdError) as raised:
        resolve(with_a_secret().with_variable("OSTREL_CLIENT_ID", "two words"))
    assert raised.value.key == "OSTREL_CLIENT_ID"


def test_a_client_secret_that_is_nothing_is_rejected_and_never_prints_itself() -> None:
    with pytest.raises(EmptyClientSecretError):
        ClientSecret("")
    secret = ClientSecret("s3cr3t")
    assert (repr(secret), str(secret)) == ("ClientSecret(<redacted>)", "ClientSecret(<redacted>)")
    assert secret.expose() == "s3cr3t"


def test_an_auth_method_reads_back_the_name_it_was_named_by() -> None:
    for name in ("federation", "client_secret", "private_key_jwt"):
        assert AuthMethod.parse(name).value == name


def test_a_process_with_no_endpoint_in_its_environment_configures_no_client() -> None:
    environment = Environment.process()
    assert environment.var("OSTREL_ENDPOINT_THAT_NO_ONE_SETS") is None
    assert environment.file_exists(Path(__file__))
    assert not environment.file_exists(Path("/var/run/secrets/ostrel/token"))
    assert "Config" in environment.read_file(Path(__file__))


def test_a_config_built_in_code_asks_the_endpoint_for_tokens_and_has_no_certificate_authority() -> (
    None
):
    credentials = SecretCredentials(ClientId.parse("billing"), ClientSecret("s3cr3t"))
    config = Config.new(Endpoint.parse("https://ostrel.example:7700"), credentials)
    assert str(config.token_endpoint) == "https://ostrel.example:7700/oauth2/token"
    assert config.certificate_authority is None
    assert config.bounds == Bounds()
    other = config.with_token_endpoint(Endpoint.parse("https://t.example/x"))
    assert str(other.token_endpoint) == "https://t.example/x"
    assert config.with_certificate_authority(Path("/ca.pem")).certificate_authority == Path(
        "/ca.pem"
    )
    assert config.with_bounds(Bounds(attempt=1.0)).bounds == Bounds(attempt=1.0)


def test_bounds_that_cannot_hold_are_refused_when_the_configuration_is_resolved() -> None:
    with pytest.raises(InvalidBoundsError) as raised:
        resolve(with_a_secret(), Settings(bounds=Bounds(attempt=0.0)))
    assert "attempt" in str(raised.value)


def test_an_endpoint_a_client_id_and_a_secret_print_as_what_they_are() -> None:
    assert str(Endpoint.parse(ENDPOINT)) == ENDPOINT + "/"
    assert str(ClientId.parse("billing")) == "billing"


def test_a_secret_is_equal_to_the_secret_of_the_same_text_and_to_nothing_else() -> None:
    assert ClientSecret("a") == ClientSecret("a")
    assert ClientSecret("a") != ClientSecret("b")
    assert ClientSecret("a") != "a"
    assert len({ClientSecret("a"), ClientSecret("a")}) == 1


def test_a_process_whose_environment_names_no_endpoint_configures_no_client() -> None:
    with pytest.raises(EndpointMissingError):
        Config.from_env()


def test_an_assertion_file_given_in_code_wins_over_the_environment() -> None:
    environment = FakeEnvironment().with_variable("OSTREL_ENDPOINT", ENDPOINT)
    environment.with_variable("OSTREL_CLIENT_ASSERTION_FILE", "/run/env").with_file(
        "/run/code", "a"
    )
    credentials = resolve(
        environment, Settings(client_assertion_file=Path("/run/code"))
    ).credentials
    assert credentials == FederationCredentials(Path("/run/code"), None)
