"""The access token every call carries: fetched before the first call, renewed at two thirds."""

from __future__ import annotations

import json
from dataclasses import dataclass, field
from pathlib import Path

import pytest

from ostrel.assertion import PrivateKey
from ostrel.config import (
    ClientId,
    ClientSecret,
    ClientSecretCredentials,
    Endpoint,
    FederationCredentials,
    PrivateKeyJwtCredentials,
)
from ostrel.timing import Time
from ostrel.token import (
    AccessToken,
    AssertionEmptyError,
    AssertionNotTextError,
    AssertionUnreadableError,
    ClientTokens,
    EndpointAnswer,
    EndpointUnreachableError,
    MalformedTokenResponseError,
    NoAudienceError,
    RefusedError,
    TokenError,
    TokenForm,
    TokenSource,
    UnexpectedStatusError,
)
from support.aio import async_test
from support.keys import as_text, ed25519_key, unb64
from support.manual_time import ManualTime

BILLING = ClientId.parse("billing")
TOKEN_ENDPOINT = Endpoint.parse("https://ostrel.example/oauth2/token")
ASSERTION_FILE = Path("/var/run/secrets/ostrel/token")


def issued(access: str = "tok-1", lifetime: int = 90) -> EndpointAnswer:
    return EndpointAnswer(
        200, json.dumps({"access_token": access, "expires_in": lifetime}).encode()
    )


@dataclass
class Endpoints:
    """A token endpoint a test answers by hand: every request it was asked and what to say to it."""

    answers: list[EndpointAnswer | TokenError] = field(default_factory=list)
    asked: list[TokenForm] = field(default_factory=list)
    files: dict[Path, bytes] = field(default_factory=dict)
    reads: list[Path] = field(default_factory=list)

    async def ask(self, form: TokenForm) -> EndpointAnswer:
        self.asked.append(form)
        answer = self.answers.pop(0)
        if isinstance(answer, TokenError):
            raise answer
        return answer

    async def read_file(self, path: Path) -> bytes:
        self.reads.append(path)
        if path not in self.files:
            raise FileNotFoundError(2, "No such file or directory", str(path))
        return self.files[path]

    def source(self) -> TokenSource:
        return TokenSource(read_file=self.read_file, ask=self.ask)


def secret_tokens(endpoints: Endpoints, source: ManualTime | None = None) -> ClientTokens:
    credentials = ClientSecretCredentials(BILLING, ClientSecret("s3cr3t"))
    return ClientTokens(credentials, endpoints.source(), Time(source or ManualTime()))


@async_test
async def test_a_client_secret_asks_for_a_token_with_the_fields_of_the_grant() -> None:
    endpoints = Endpoints([issued()])
    token = await secret_tokens(endpoints).token()
    assert token.expose() == "tok-1"
    assert endpoints.asked[0].fields == (
        ("grant_type", "client_credentials"),
        ("client_id", "billing"),
        ("client_secret", "s3cr3t"),
    )


@async_test
async def test_a_federated_client_sends_the_assertion_a_platform_projected_trimmed() -> None:
    endpoints = Endpoints([issued()], files={ASSERTION_FILE: b"  header.claims.signature \n"})
    credentials = FederationCredentials(ASSERTION_FILE, None)
    await ClientTokens(credentials, endpoints.source(), Time(ManualTime())).token()
    assert endpoints.asked[0].fields == (
        ("grant_type", "client_credentials"),
        ("client_assertion_type", "urn:ietf:params:oauth:client-assertion-type:jwt-bearer"),
        ("client_assertion", "header.claims.signature"),
    )


@async_test
async def test_a_federated_client_that_names_itself_sends_its_id_after_the_assertion() -> None:
    endpoints = Endpoints([issued()], files={ASSERTION_FILE: b"a.b.c"})
    credentials = FederationCredentials(ASSERTION_FILE, BILLING)
    await ClientTokens(credentials, endpoints.source(), Time(ManualTime())).token()
    assert endpoints.asked[0].fields[-1] == ("client_id", "billing")


@async_test
async def test_the_assertion_file_is_read_again_at_every_request() -> None:
    endpoints = Endpoints([issued("one", 3), issued("two", 3)], files={ASSERTION_FILE: b"first"})
    source = ManualTime()
    tokens = ClientTokens(
        FederationCredentials(ASSERTION_FILE, None), endpoints.source(), Time(source)
    )
    await tokens.token()
    endpoints.files[ASSERTION_FILE] = b"second"
    source.advance(2.0)
    assert (await tokens.token()).expose() == "two"
    assert [dict(form.fields)["client_assertion"] for form in endpoints.asked] == [
        "first",
        "second",
    ]
    assert endpoints.reads == [ASSERTION_FILE, ASSERTION_FILE]


@async_test
async def test_an_assertion_that_cannot_be_used_is_reported_with_the_file() -> None:
    credentials = FederationCredentials(ASSERTION_FILE, None)
    endpoints = Endpoints()
    with pytest.raises(AssertionUnreadableError) as unreadable:
        await ClientTokens(credentials, endpoints.source(), Time(ManualTime())).token()
    assert unreadable.value.path == ASSERTION_FILE
    assert "No such file" in str(unreadable.value)
    endpoints.files[ASSERTION_FILE] = b"\xff\xfe"
    with pytest.raises(AssertionNotTextError):
        await ClientTokens(credentials, endpoints.source(), Time(ManualTime())).token()
    endpoints.files[ASSERTION_FILE] = b" \n\t"
    with pytest.raises(AssertionEmptyError):
        await ClientTokens(credentials, endpoints.source(), Time(ManualTime())).token()
    assert endpoints.asked == []


@async_test
async def test_a_private_key_client_signs_an_assertion_for_its_endpoint_at_every_request() -> None:
    jwk, key = ed25519_key()
    endpoints = Endpoints([issued("one", 3), issued("two", 3)])
    jtis = iter(["jti-1", "jti-2"])
    source = ManualTime()
    credentials = PrivateKeyJwtCredentials(BILLING, PrivateKey.from_jwk(as_text(jwk)))
    tokens = ClientTokens(
        credentials,
        endpoints.source(),
        Time(source),
        token_endpoint=TOKEN_ENDPOINT,
        new_jti=lambda: next(jtis),
    )
    await tokens.token()
    source.advance(2.0)
    await tokens.token()
    for form, jti, at in zip(endpoints.asked, ("jti-1", "jti-2"), (0.0, 2.0), strict=True):
        fields = dict(form.fields)
        assert fields["client_assertion_type"] == (
            "urn:ietf:params:oauth:client-assertion-type:jwt-bearer"
        )
        assert fields["client_id"] == "billing"
        head, body, signature = fields["client_assertion"].split(".")
        key.public_key().verify(unb64(signature), f"{head}.{body}".encode("ascii"))
        claims = json.loads(unb64(body))
        assert (claims["iss"], claims["sub"], claims["aud"], claims["jti"]) == (
            "billing",
            "billing",
            str(TOKEN_ENDPOINT),
            jti,
        )
        assert claims["exp"] == int(source.wall() - 2.0 + at) + 60


@async_test
async def test_a_private_key_client_that_was_told_no_token_endpoint_has_no_audience() -> None:
    jwk, _key = ed25519_key()
    credentials = PrivateKeyJwtCredentials(BILLING, PrivateKey.from_jwk(as_text(jwk)))
    with pytest.raises(NoAudienceError):
        await ClientTokens(credentials, Endpoints().source(), Time(ManualTime())).token()


@async_test
async def test_a_token_is_held_until_two_thirds_of_its_lifetime_have_passed() -> None:
    endpoints = Endpoints([issued("one", 90), issued("two", 90)])
    source = ManualTime()
    tokens = secret_tokens(endpoints, source)
    assert (await tokens.token()).expose() == "one"
    source.advance(59.9)
    assert (await tokens.token()).expose() == "one"
    assert len(endpoints.asked) == 1
    source.advance(0.1)
    assert (await tokens.token()).expose() == "two"
    assert len(endpoints.asked) == 2


@async_test
async def test_the_wall_clock_a_caller_gave_measures_the_renewal_instead_of_the_counted_time() -> (
    None
):
    endpoints = Endpoints([issued("one", 90), issued("two", 90)])
    source = ManualTime()
    wall = [1_000.0]
    credentials = ClientSecretCredentials(BILLING, ClientSecret("s3cr3t"))
    tokens = ClientTokens(credentials, endpoints.source(), Time(source).with_wall(lambda: wall[0]))
    await tokens.token()
    source.advance(1_000.0)
    assert (await tokens.token()).expose() == "one"
    wall[0] = 1_059.9
    assert (await tokens.token()).expose() == "one"
    wall[0] = 1_060.0
    assert (await tokens.token()).expose() == "two"


@async_test
async def test_a_token_a_node_refused_is_dropped_so_the_next_call_asks_again() -> None:
    endpoints = Endpoints([issued("one"), issued("two")])
    tokens = secret_tokens(endpoints)
    await tokens.token()
    tokens.renew()
    assert (await tokens.token()).expose() == "two"


@async_test
async def test_an_endpoint_that_refuses_the_credentials_says_why() -> None:
    body = json.dumps({"error": "invalid_client", "error_description": "no such client"}).encode()
    for status in (400, 401):
        with pytest.raises(RefusedError) as raised:
            await secret_tokens(Endpoints([EndpointAnswer(status, body)])).token()
        assert raised.value.detail == "invalid_client: no such client"
        assert not raised.value.is_transient()
    bare = json.dumps({"error": "invalid_grant", "error_description": ""}).encode()
    with pytest.raises(RefusedError) as raised:
        await secret_tokens(Endpoints([EndpointAnswer(400, bare)])).token()
    assert raised.value.detail == "invalid_grant"


@async_test
async def test_a_refusal_that_is_no_error_response_is_an_unexpected_status() -> None:
    for body in (
        b"",
        b"not json",
        b'{"error": 7}',
        b'{"error": "invalid_client", "error_description": 5}',
        b"{}",
        b"[]",
    ):
        with pytest.raises(UnexpectedStatusError) as raised:
            await secret_tokens(Endpoints([EndpointAnswer(401, body)])).token()
        assert raised.value.status == 401


@async_test
async def test_only_a_server_error_or_an_unreachable_endpoint_is_transient() -> None:
    with pytest.raises(UnexpectedStatusError) as server:
        await secret_tokens(Endpoints([EndpointAnswer(503, b"")])).token()
    assert server.value.is_transient()
    with pytest.raises(UnexpectedStatusError) as other:
        await secret_tokens(Endpoints([EndpointAnswer(302, b"")])).token()
    assert not other.value.is_transient()
    unreachable = EndpointUnreachableError("connection refused")
    with pytest.raises(EndpointUnreachableError) as raised:
        await secret_tokens(Endpoints([unreachable])).token()
    assert raised.value.is_transient()
    assert "connection refused" in str(raised.value)
    assert not NoAudienceError().is_transient()


@pytest.mark.parametrize(
    ("body", "reason"),
    [
        (b"not json", "cannot be read"),
        (b"[1]", "cannot be read"),
        (b"{}", "names no access token"),
        (b'{"access_token": ""}', "empty"),
        (b'{"access_token": "t"}', "how long"),
        (b'{"access_token": "t", "expires_in": 0}', "no time at all"),
        (b'{"access_token": "t", "expires_in": null}', "how long"),
        (b'{"access_token": null, "expires_in": 5}', "names no access token"),
        (b'{"access_token": "t", "expires_in": -5}', "cannot be read"),
        (b'{"access_token": "t", "expires_in": 3.5}', "cannot be read"),
        (b'{"access_token": "t", "expires_in": 90.0}', "cannot be read"),
        (b'{"access_token": "t", "expires_in": true}', "cannot be read"),
        (b'{"access_token": "t", "expires_in": "soon"}', "cannot be read"),
        (b'{"access_token": "t", "expires_in": 18446744073709551616}', "cannot be read"),
        (b'{"access_token": 7, "expires_in": 5}', "cannot be read"),
    ],
)
@async_test
async def test_a_response_that_is_no_token_response_says_what_is_wrong_with_it(
    body: bytes, reason: str
) -> None:
    with pytest.raises(MalformedTokenResponseError) as raised:
        await secret_tokens(Endpoints([EndpointAnswer(200, body)])).token()
    assert reason in str(raised.value)
    assert not raised.value.is_transient()


def test_a_token_and_a_form_print_nothing_they_carry() -> None:
    assert repr(AccessToken("tok-1")) == "AccessToken(<redacted>)"
    form = TokenForm((("client_id", "billing"), ("client_secret", "s3cr3t")))
    assert "s3cr3t" not in repr(form)
    assert "client_secret" in repr(form)


def test_tokens_are_equal_when_the_text_is_and_hash_alike() -> None:
    assert AccessToken("a") == AccessToken("a")
    assert AccessToken("a") != AccessToken("b")
    assert AccessToken("a") != "a"
    assert len({AccessToken("a"), AccessToken("a")}) == 1
