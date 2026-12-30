"""The arguments each command of the vocabulary lists, and the refusal of any other.

A driver that ignores an argument it does not know answers a scenario written for a primitive it has
never implemented, and answers it `ok`. The table is read from `sdks/conformance/vocabulary.md` and
`sdks/conformance/PROTOCOL.md`, which are what a driver is written from; a command whose arguments
change there changes here in the same commit.
"""

from __future__ import annotations

from typing import TYPE_CHECKING, Final

if TYPE_CHECKING:
    from conformance_driver.raw import Command

ENVELOPE: Final = frozenset({"id", "cmd", "trace"})
"""What every line carries, whichever command it is."""

CALL: Final = frozenset(
    {
        "op",
        "payload",
        "opening",
        "first_item",
        "timeout_ms",
        "key",
        "dedup",
        "user_token",
        "target_group",
        "metadata",
        "request_type",
    }
)
"""The arguments a call is built from, shared by the commands that start one."""

ARGUMENTS: Final[dict[str, frozenset[str]]] = {
    "connect": frozenset({"assertion", "client_id"}),
    "advance": frozenset({"ms"}),
    "asleep": frozenset({"wait", "count", "began"}),
    "waits": frozenset(),
    "jitter": frozenset({"draw"}),
    "call": CALL,
    "start": CALL | {"handle"},
    "attach": frozenset({"call_id", "handle", "timeout_ms", "expecting"}),
    "result": frozenset({"handle", "progress"}),
    "cancel": frozenset({"handle", "reason"}),
    "detach": frozenset({"handle"}),
    "cancel_call": frozenset({"call_id", "reason"}),
    "cancel_by_key": frozenset({"op", "key", "reason"}),
    "status": frozenset({"call_id", "with_result"}),
    "start_broadcast": CALL | {"handle"},
    "attach_broadcast": frozenset({"call_id", "handle"}),
    "next_branch": frozenset({"handle"}),
    "collect_broadcast": frozenset({"handle"}),
    "open_stream": CALL | {"pattern", "stream"},
    "send_item": frozenset({"stream", "item"}),
    "close_sender": frozenset({"stream"}),
    "drop_sender": frozenset({"stream"}),
    "next_item": frozenset({"stream"}),
    "stream_response": frozenset({"stream"}),
    "cancel_stream": frozenset({"stream", "reason"}),
    "serve": frozenset({"as", "ops", "group", "capacity", "drain_timeout_ms", "labels", "and"}),
    "ready": frozenset({"serve"}),
    "shutdown": frozenset({"serve"}),
    "served": frozenset({"serve"}),
    "release": frozenset({"gate"}),
    "reports": frozenset({"count"}),
    "warned": frozenset(),
}


def unknown_argument(name: str, command: Command) -> str | None:
    """Why `command` is refused, or `None` when every argument of it is one `name` lists.

    A command the table does not name is left alone: the dispatcher answers it `unknown_command`,
    and that answer must not be pre-empted by one about its arguments.
    """
    listed = ARGUMENTS.get(name)
    if listed is None:
        return None
    unknown = sorted(set(command) - listed - ENVELOPE)
    if not unknown:
        return None
    named = ", ".join(f"`{argument}`" for argument in unknown)
    return f"{named} is not an argument of `{name}`"
