"""The commands that make calls: start, attach, result, cancel and the broadcast ones."""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

from conformance_driver.raw import Command, call_of, op_of, raw_op, string_of
from conformance_driver.shapes import (
    DriverError,
    Shape,
    branch_shape,
    collected_shape,
    completion_shape,
    failure_shape,
    refusal,
    snapshot_shape,
)
from ostrel.call import CallIdError, CancelReasonError
from ostrel.gateway_rpcs import Following, RpcFailed
from ostrel.outcome import CallFailed

if TYPE_CHECKING:
    from conformance_driver.clock import ManualClock
    from ostrel.client import Ostrel
    from ostrel.conversation import Progress
    from ostrel.handle import Branches, CallHandle, Collected


class Calls:
    """The handles and broadcasts a scenario names, and the commands that use them."""

    def __init__(self, clock: ManualClock) -> None:
        self._clock = clock
        self._handles: dict[str, CallHandle[Any]] = {}
        self._broadcasts: dict[str, Branches[Any] | Collected[Any]] = {}

    async def run(self, ostrel: Ostrel, name: str, command: Command) -> Shape:
        try:
            return await self._dispatch(ostrel, name, command)
        except (CallIdError, CancelReasonError) as error:
            raise refusal("argument", error) from error
        except RpcFailed as error:
            raise refusal("rpc", error) from error

    async def _dispatch(self, ostrel: Ostrel, name: str, command: Command) -> Shape:
        commands = {
            "call": self._call,
            "start": self._start,
            "attach": self._attach,
            "cancel_call": self._cancel_call,
            "cancel_by_key": self._cancel_by_key,
            "status": self._status,
            "start_broadcast": self._start_broadcast,
            "attach_broadcast": self._attach_broadcast,
        }
        if name in commands:
            return await commands[name](ostrel, command)
        handles = {
            "result": self._result,
            "cancel": self._cancel,
            "detach": self._detach,
            "next_branch": self._next_branch,
            "collect_broadcast": self._collect_broadcast,
        }
        if name in handles:
            return await handles[name](command)
        raise refusal("unknown_command", name)

    async def _detach(self, command: Command) -> Shape:
        await self._take(command).detach()
        return {"detached": True}

    async def _cancel_call(self, ostrel: Ostrel, command: Command) -> Shape:
        snapshot = await ostrel.cancel(string_of(command, "call_id"), _text(command, "reason"))
        return {"snapshot": snapshot_shape(snapshot)}

    async def _cancel_by_key(self, ostrel: Ostrel, command: Command) -> Shape:
        snapshot = await ostrel.cancel_by_key(
            raw_op(op_of(command)), string_of(command, "key"), _text(command, "reason")
        )
        return {"snapshot": snapshot_shape(snapshot)}

    async def _status(self, ostrel: Ostrel, command: Command) -> Shape:
        snapshot = await ostrel.call_status(
            string_of(command, "call_id"), include_result=command.get("with_result") is True
        )
        return {"snapshot": snapshot_shape(snapshot)}

    async def _call(self, ostrel: Ostrel, command: Command) -> Shape:
        op, call = call_of(command, self._clock.wall())
        try:
            handle = await ostrel.submit(op, call)
            completion = await handle.completion()
        except CallFailed as failed:
            completion = failed
        return {"completion": completion_shape(completion)}

    async def _start(self, ostrel: Ostrel, command: Command) -> Shape:
        op, call = call_of(command, self._clock.wall())
        name = string_of(command, "handle")
        try:
            handle = await ostrel.submit(op, call)
        except CallFailed as failed:
            raise DriverError(failure_shape(failed)) from failed
        self._handles[name] = handle
        return {
            "started": {
                "call_id": handle.call_id,
                "attached": handle.attached,
                "deprecated": handle.is_deprecated,
            }
        }

    async def _attach(self, ostrel: Ostrel, command: Command) -> Shape:
        expecting = command.get("expecting")
        options: dict[str, Any] = {}
        timeout = command.get("timeout_ms")
        if timeout is not None:
            options["timeout"] = timeout / 1000
        op_id = op_of(command, "expecting") if expecting is not None else "a.b.v1.C/D"
        name = string_of(command, "handle")
        try:
            attachment = await ostrel.attach(
                raw_op(op_id),
                string_of(command, "call_id"),
                expecting=expecting is not None,
                **options,
            )
        except CallFailed as failed:
            raise DriverError(failure_shape(failed)) from failed
        if attachment.handle is None:
            assert attachment.completion is not None
            return {"ended": completion_shape(attachment.completion)}
        handle = attachment.handle
        self._handles[name] = handle
        return {
            "started": {
                "call_id": handle.call_id,
                "attached": handle.attached,
                "deprecated": handle.is_deprecated,
            }
        }

    async def _result(self, command: Command) -> Shape:
        handle = self._take(command)
        reports: list[Shape] = []

        def observe(progress: Progress) -> None:
            reports.append({"percent": progress.percent, "message": progress.message})

        completion = await handle.completion(observe if command.get("progress") is True else None)
        shape: Shape = {"completion": completion_shape(completion)}
        if command.get("progress") is True:
            shape["progress"] = reports
        return shape

    async def _cancel(self, command: Command) -> Shape:
        name = string_of(command, "handle")
        handle = self._handles.get(name)
        if handle is None:
            raise refusal("argument", "no such handle")
        snapshot = await handle.cancel(_text(command, "reason"))
        return {"snapshot": snapshot_shape(snapshot)}

    def _take(self, command: Command) -> CallHandle[Any]:
        handle = self._handles.pop(string_of(command, "handle"), None)
        if handle is None:
            raise refusal("argument", "no such handle")
        return handle

    async def _start_broadcast(self, ostrel: Ostrel, command: Command) -> Shape:
        op, call = call_of(command, self._clock.wall())
        name = string_of(command, "handle")
        try:
            handle = await ostrel.submit(op, call, following=Following.BRANCHES)
        except CallFailed as failed:
            raise DriverError(failure_shape(failed)) from failed
        branches = handle.into_branches()
        self._broadcasts[name] = branches
        return {"started": {"call_id": branches.call_id}}

    async def _attach_broadcast(self, ostrel: Ostrel, command: Command) -> Shape:
        name = string_of(command, "handle")
        try:
            attached = await ostrel.attach_branches(
                raw_op("a.b.v1.C/D"), string_of(command, "call_id"), expecting=False
            )
        except CallFailed as failed:
            raise DriverError(failure_shape(failed)) from failed
        self._broadcasts[name] = attached
        call_id = getattr(attached, "call_id", None)
        return {"started": {"call_id": call_id}}

    async def _next_branch(self, command: Command) -> Shape:
        attached = self._broadcasts.get(string_of(command, "handle"))
        if attached is None or not hasattr(attached, "next_branch"):
            return {"branch": None}
        branch = await attached.next_branch()
        return {"branch": None if branch is None else branch_shape(branch)}

    async def _collect_broadcast(self, command: Command) -> Shape:
        attached = self._broadcasts.pop(string_of(command, "handle"), None)
        if attached is None:
            raise refusal("argument", "no such broadcast")
        collected = await attached.collect() if hasattr(attached, "collect") else attached
        return collected_shape(collected)


def _text(command: Command, name: str) -> str:
    value = command.get(name)
    return value if isinstance(value, str) else ""
