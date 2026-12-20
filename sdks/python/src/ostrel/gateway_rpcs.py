"""The rpcs of the gateway: authenticated, bounded, sent again only when proven never written."""

from __future__ import annotations

import enum
from dataclasses import dataclass
from typing import TYPE_CHECKING, NoReturn, TypeVar

from ostrel import metadata, waits
from ostrel.call import duration_of
from ostrel.conversation import Conversation
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.outcome import Interruption, ProtocolBroken, ProtocolViolation, RpcCode, StreamBreak
from ostrel.rpc import RpcError, open_call, unary_call
from ostrel.snapshot import CallSnapshot, snapshot_of
from ostrel.timing import Elapsed
from ostrel.token import TokenError
from ostrel.transport import ConnectFailed

if TYPE_CHECKING:
    from collections.abc import Awaitable, Callable

    from google.protobuf.message import Message

    from ostrel.backoff import ReconnectBackoff
    from ostrel.bounds import Bounds
    from ostrel.pool import Pool
    from ostrel.timing import Time, Wait
    from ostrel.token import AccessToken, ClientTokens
    from ostrel.transport import CallStream, Connection

INVOKE = "/ostrel.gateway.v1.Gateway/Invoke"
ATTACH = "/ostrel.gateway.v1.Gateway/Attach"
SESSION = "/ostrel.gateway.v1.Gateway/Session"
CANCEL = "/ostrel.gateway.v1.Gateway/Cancel"
GET_CALL = "/ostrel.gateway.v1.Gateway/GetCall"
READ_ASKINGS = 3
"""How many times a read rpc is asked when no node answers."""

T = TypeVar("T")


@dataclass
class OpenedSession:
    """A responder's Session the node accepted: its stream, and the connection it is on."""

    stream: CallStream
    generation: int | None


class Following(enum.Enum):
    """What a call stream is read for, which is what the caller tells the gateway it can read."""

    RESULT = metadata.CAPABILITIES
    BRANCHES = metadata.BROADCAST_CAPABILITIES
    STREAMS = metadata.STREAM_CAPABILITIES


class RpcFailed(Exception):  # noqa: N818
    """An rpc that failed, as a caller can tell what is known of it."""

    def __init__(
        self,
        *,
        refusal: tuple[RpcCode, str] | None = None,
        token_error: TokenError | None = None,
        no_node_answered: bool = False,
        violation: ProtocolViolation | None = None,
        unwritten: str | None = None,
    ) -> None:
        super().__init__(refusal or token_error or violation or unwritten or "no node answered")
        self.unwritten = unwritten
        self.refusal = refusal
        self.token_error = token_error
        self.no_node_answered = no_node_answered
        self.violation = violation

    def before_accepted(self) -> Interruption:
        """What a call that failed before it was accepted ended with."""
        if self.token_error is not None:
            return Interruption.unauthenticated(self.token_error)
        if self.refusal is not None:
            return Interruption.before_accepted(StreamBreak.rpc(*self.refusal))
        if self.violation is not None:
            return Interruption.protocol(self.violation)
        if self.unwritten is not None:
            return Interruption.before_accepted(StreamBreak.never_written(self.unwritten))
        return Interruption.before_accepted(StreamBreak.no_node_answered())

    def on_attach(self) -> Interruption:
        """What an attach that failed ended with."""
        if self.token_error is not None:
            return Interruption.attach_unauthenticated(self.token_error)
        return self.before_accepted()


@dataclass
class _Renewed:
    done: bool = False


@dataclass
class _Attempt(Exception):  # noqa: N818
    """What went wrong with one attempt of an rpc."""

    token_error: TokenError | None = None
    error: RpcError | None = None

    def failed_sending(self, *, proves: bool) -> RpcFailed:
        """The failure of the last sending of an `Invoke`, every earlier one of which was proven
        never written when `proves`: when this one was too, no node can have run the call. A
        status a node or a proxy in front of it wrote, which renewing the token answers, was read
        by something and proves nothing for the sendings after it."""
        if proves and self.error is not None and self.error.never_written:
            return RpcFailed(unwritten=self.error.message)
        return self.failed()

    def failed(self) -> RpcFailed:
        if self.token_error is not None:
            return RpcFailed(token_error=self.token_error)
        if self.error is not None:
            return RpcFailed(refusal=(self.error.code, self.error.message))
        return RpcFailed(no_node_answered=True)


def _with_time_left(header: pb.CallHeader, spent: float) -> pb.CallHeader | None:
    if not header.HasField("timeout"):
        return header
    left = header.timeout.seconds + header.timeout.nanos / 1e9 - spent
    if left <= 0:
        return None
    resent = pb.CallHeader()
    resent.CopyFrom(header)
    resent.timeout.CopyFrom(duration_of(left))
    return resent


class Gateway:
    """The client of the gateway's rpcs, over one pool of connections and one source of tokens."""

    def __init__(
        self,
        pool: Pool,
        tokens: ClientTokens,
        time: Time,
        bounds: Bounds,
        backoff: ReconnectBackoff,
    ) -> None:
        self._pool = pool
        self._tokens = tokens
        self.time = time
        self.bounds = bounds
        self.backoff = backoff

    def now(self) -> float:
        """The wall clock, in seconds since the epoch."""
        return self.time.wall()

    async def authenticate(self) -> None:
        """Fetches the first token, so that a client that has none fails when it starts."""
        await self._tokens.token()

    async def hold_token(self) -> None:
        """Returns once there is a token, or raises why there is none."""
        try:
            await self._tokens.token()
        except TokenError as error:
            raise RpcFailed(token_error=error) from error

    async def abandon(self, generation: int | None) -> None:
        """Gives up the connection of `generation`, which no node answered on."""
        await self._pool.abandon(generation)

    async def invoke(self, header: pb.CallHeader, following: Following) -> Conversation:
        """Opens a call, once more on a connection of its own if it is proven never written."""
        started = self.time.now()
        renewed = _Renewed()
        try:
            return await self._invoke(header, following, renewed, fresh=False)
        except _Attempt as first:
            if first.error is None or not first.error.never_written:
                raise first.failed() from None
            remaining = _with_time_left(header, self.time.now() - started)
            if remaining is None:
                raise first.failed_sending(proves=not renewed.done) from None
            try:
                return await self._invoke(remaining, following, renewed, fresh=True)
            except _Attempt as second:
                raise second.failed_sending(proves=not renewed.done) from None

    async def invoke_streaming(self, header: pb.CallHeader) -> Conversation:
        """Opens the Invoke of a streaming call, which is sent once and never again: the token is
        renewed once if the gateway refuses it, and no other failure is tried past."""
        try:
            return await self._invoke(header, Following.STREAMS, _Renewed(), fresh=False)
        except _Attempt as failure:
            raise failure.failed() from None

    async def attach(
        self, header: pb.AttachHeader, following: Following, *, bound: float | None = None
    ) -> Conversation:
        """Joins a call that is running or has ended, an attempt given up after `bound`."""
        renewed = _Renewed()
        first = pb.AttachClientFrame(header=header)
        try:
            stream, generation, owned = await self._asked(
                renewed,
                lambda token: self._open(
                    ATTACH, first, token, following.value, fresh=False, bound=bound
                ),
            )
        except _Attempt as failure:
            raise failure.failed() from None
        return Conversation.of_attach(stream, self.time, generation=generation, owned=owned)

    async def session(self, hello: pb.SessionClientFrame, bound: float) -> OpenedSession:
        """Opens a responder's Session with its `Hello`, an attempt given up after `bound`."""
        renewed = _Renewed()
        capabilities = ",".join(metadata.RESPONDER_CAPABILITIES)
        try:
            stream, generation, _owned = await self._asked(
                renewed,
                lambda token: self._open(
                    SESSION,
                    hello,
                    token,
                    capabilities,
                    fresh=False,
                    bound=bound,
                    wait=waits.SESSION_OPEN,
                ),
            )
        except _Attempt as failure:
            raise failure.failed() from None
        return OpenedSession(stream, generation)

    async def current_token(self) -> AccessToken:
        """The access token the client holds now, fetched when the held one is past its renewal."""
        return await self._tokens.token()

    def renew_token(self) -> None:
        """Drops the held token, so that the next rpc asks for another."""
        self._tokens.renew()

    async def cancel(self, request: pb.CancelRequest) -> CallSnapshot:
        """Cancels a call and says how it stands."""
        answer = await self._read(CANCEL, request, pb.CancelResponse)
        if not answer.HasField("status"):
            message = "a cancel answered no call status"
            raise RpcFailed(refusal=(RpcCode.INTERNAL, message))
        return self._snapshot(answer.status)

    async def call_status(self, request: pb.GetCallRequest) -> CallSnapshot:
        """Reads how a call stands."""
        return self._snapshot(await self._read(GET_CALL, request, pb.CallStatus))

    @staticmethod
    def _snapshot(status: pb.CallStatus) -> CallSnapshot:
        try:
            return snapshot_of(status)
        except ProtocolBroken as broken:
            raise RpcFailed(violation=broken.violation) from broken

    async def _invoke(
        self, header: pb.CallHeader, following: Following, renewed: _Renewed, *, fresh: bool
    ) -> Conversation:
        await self._token()
        bound = self.bounds.attempt
        if header.HasField("timeout"):
            bound = min(header.timeout.seconds + header.timeout.nanos / 1e9, bound)
        first = pb.InvokeClientFrame(header=header)
        stream, generation, owned = await self._asked(
            renewed,
            lambda token: self._open(
                INVOKE, first, token, following.value, fresh=fresh, bound=bound
            ),
        )
        return Conversation.of_invoke(stream, self.time, generation=generation, owned=owned)

    async def _read(self, path: str, request: Message, reply: type[T]) -> T:
        await self._token()
        renewed = _Renewed()
        for _ in range(READ_ASKINGS):
            try:
                return await self._asked(
                    renewed, lambda token: self._unary(path, request, reply, token)
                )
            except _Attempt as failure:
                if failure.token_error is not None or failure.error is not None:
                    raise failure.failed() from None
        raise RpcFailed(no_node_answered=True)

    async def _asked(self, renewed: _Renewed, ask: Callable[[AccessToken], Awaitable[T]]) -> T:
        while True:
            token = await self._token()
            try:
                return await ask(token)
            except _Attempt as failure:
                refused = failure.error
                if (
                    refused is not None
                    and refused.code is RpcCode.UNAUTHENTICATED
                    and not renewed.done
                ):
                    renewed.done = True
                    self._tokens.renew()
                    continue
                raise

    async def _token(self) -> AccessToken:
        try:
            return await self._tokens.token()
        except TokenError as error:
            raise _Attempt(token_error=error) from error

    async def _connect(self, *, fresh: bool) -> tuple[Connection, int | None]:
        try:
            if fresh:
                return await self._pool.fresh(), None
            return await self._pool.connection()
        except ConnectFailed as error:
            raise _Attempt(
                error=RpcError(
                    RpcCode.UNAVAILABLE, str(error), never_written=True, from_transport=True
                )
            ) from error

    async def _bounded(
        self,
        bound: float | None,
        generation: int | None,
        owned: Connection | None,
        work: Awaitable[T],
        wait: Wait = waits.RPC_ATTEMPT,
    ) -> T:
        try:
            if bound is None:
                return await work
            return await self.time.timeout(wait, bound, work)
        except Elapsed:
            await self._give_up(generation, owned)
        except RpcError as error:
            if owned is not None:
                await owned.aclose()
            raise _Attempt(error=error) from error

    async def _give_up(self, generation: int | None, owned: Connection | None) -> NoReturn:
        if owned is not None:
            await owned.aclose()
        await self._pool.abandon(generation)
        raise _Attempt

    async def _open(  # noqa: PLR0913
        self,
        path: str,
        first: Message,
        token: AccessToken,
        capabilities: str,
        *,
        fresh: bool,
        bound: float | None,
        wait: Wait = waits.RPC_ATTEMPT,
    ) -> tuple[CallStream, int | None, Connection | None]:
        meta = self._metadata(token, capabilities)
        connection, generation = await self._connect(fresh=fresh)
        owned = connection if fresh else None
        stream = await self._bounded(
            bound, generation, owned, open_call(connection, path, first, meta), wait
        )
        return stream, generation, owned

    async def _unary(self, path: str, request: Message, reply: type[T], token: AccessToken) -> T:
        meta = self._metadata(token, metadata.CAPABILITIES)
        connection, generation = await self._connect(fresh=False)
        return await self._bounded(
            self.bounds.attempt,
            generation,
            None,
            unary_call(connection, path, request, reply, meta),  # type: ignore[type-var]
        )

    @staticmethod
    def _metadata(token: AccessToken, capabilities: str) -> dict[str, str]:
        try:
            return metadata.identified(token, capabilities)
        except metadata.TokenNotMetadataError as error:
            raise _Attempt(error=RpcError(RpcCode.INVALID_ARGUMENT, str(error))) from error
