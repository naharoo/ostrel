"""Access tokens a test hands out by hand: `tok-1`, then `tok-2` for the next one asked for."""

from __future__ import annotations

import json
from dataclasses import dataclass, field
from typing import TYPE_CHECKING

from ostrel.config import ClientId, ClientSecret, ClientSecretCredentials
from ostrel.token import ClientTokens, EndpointAnswer, TokenError, TokenForm, TokenSource

if TYPE_CHECKING:
    from pathlib import Path

    from ostrel.timing import Time


@dataclass
class IssuedTokens:
    """A token endpoint that answers a new token to every request, or fails them all."""

    failure: TokenError | None = None
    text: str | None = None
    lifetime: int = 900
    asked: list[TokenForm] = field(default_factory=list)

    async def ask(self, form: TokenForm) -> EndpointAnswer:
        self.asked.append(form)
        if self.failure is not None:
            raise self.failure
        body = {"access_token": self.text or f"tok-{len(self.asked)}", "expires_in": self.lifetime}
        return EndpointAnswer(200, json.dumps(body).encode())

    async def read_file(self, path: Path) -> bytes:
        raise FileNotFoundError(path)

    def tokens(self, time: Time) -> ClientTokens:
        credentials = ClientSecretCredentials(ClientId.parse("billing"), ClientSecret("s3cr3t"))
        source = TokenSource(read_file=self.read_file, ask=self.ask)
        return ClientTokens(credentials, source, time)
