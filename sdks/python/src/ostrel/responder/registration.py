"""What a responder asks the node to register it for, checked against the handlers it has before
anything is sent: a responder can only narrow what a node sends it, never change what a contract
means."""

from __future__ import annotations

import enum
from dataclasses import dataclass, field
from typing import TYPE_CHECKING

from ostrel.call import group_fault, is_op_id
from ostrel.gateway.v1 import gateway_pb2 as pb
from ostrel.responder.credits import Capacity, CapacityError
from ostrel.responder.handlers import contract_of, op_key
from ostrel.responder.labels import InstanceLabels, InstanceLabelsError

if TYPE_CHECKING:
    from ostrel.responder.handlers import Handlers

REG_REF = "registration"
"""The reference a responder correlates the answer to its registration by."""

DEFAULT_DRAIN_TIMEOUT = 30.0
"""How long a draining responder waits for its handlers unless told otherwise, in seconds."""


@dataclass
class Draft:
    """What the builder of a responder was given, before any of it is checked."""

    group: str | None = None
    only: list[str] | None = None
    capacity: int | None = None
    drain_timeout: float = DEFAULT_DRAIN_TIMEOUT
    labels: list[tuple[str, str]] = field(default_factory=list)


class RegistrationFault(enum.Enum):
    IN_REGISTRATION = enum.auto()
    GROUP_MISSING = enum.auto()
    GROUP = enum.auto()
    CAPACITY_MISSING = enum.auto()
    CAPACITY = enum.auto()
    OPS_EMPTY = enum.auto()
    OP_UNREADABLE = enum.auto()
    OP_NOT_HANDLED = enum.auto()
    OP_LISTED_TWICE = enum.auto()
    LABELS = enum.auto()
    REGISTRATION_REPEATED = enum.auto()
    OPS_OF_TWO_CONTRACTS = enum.auto()


class RegistrationError(ValueError):
    """A registration the node would have to refuse, found before anything was sent."""

    def __init__(
        self,
        fault: RegistrationFault,
        message: str,
        *,
        position: int | None = None,
        group: str | None = None,
        source: RegistrationError | None = None,
    ) -> None:
        super().__init__(message)
        self.fault = fault
        self.position = position
        """For a fault of one registration among several: its place, counted from one."""
        self.group = group
        self.source = source

    @classmethod
    def in_registration(
        cls, position: int, group: str | None, source: RegistrationError
    ) -> RegistrationError:
        named = "" if group is None else f" (group `{group}`)"
        return cls(
            RegistrationFault.IN_REGISTRATION,
            f"registration {position}{named}: {source}",
            position=position,
            group=group,
            source=source,
        )


def _fail(fault: RegistrationFault, message: str) -> RegistrationError:
    return RegistrationError(fault, message)


class Registration:
    """The registration of a responder: the ops it serves in its group, how many invocations it
    takes on at once, and what it says about itself."""

    def __init__(self, draft: Draft, handlers: Handlers) -> None:
        if draft.group is None:
            raise _fail(
                RegistrationFault.GROUP_MISSING, "a responder serves in a group, and none was named"
            )
        reason = group_fault(draft.group)
        if reason is not None:
            raise _fail(RegistrationFault.GROUP, f"`{draft.group}` is no group name: {reason}")
        if draft.capacity is None:
            raise _fail(
                RegistrationFault.CAPACITY_MISSING, "a responder needs a capacity, and none was set"
            )
        try:
            capacity = Capacity(draft.capacity)
        except CapacityError as error:
            raise _fail(
                RegistrationFault.CAPACITY, f"the capacity is no capacity: {error}"
            ) from None
        ops = (
            sorted(handlers.ops(), key=op_key)
            if draft.only is None
            else _narrowed(draft.only, handlers)
        )
        contract = contract_of(ops[0])
        for op in ops:
            if contract_of(op) != contract:
                raise _fail(
                    RegistrationFault.OPS_OF_TWO_CONTRACTS,
                    "the ops of one registration belong to two contracts, "
                    f"`{contract}` and `{contract_of(op)}`",
                )
        try:
            self.labels = InstanceLabels.declared(draft.labels)
        except InstanceLabelsError as error:
            raise _fail(RegistrationFault.LABELS, str(error)) from None
        self.contract = contract
        self.group = draft.group
        self.ops = ops
        self.capacity = capacity
        self.drain_timeout = draft.drain_timeout
        self._descriptor_set = handlers.descriptor_set
        self._content_hash = handlers.content_hash

    @classmethod
    def of(cls, draft: Draft, handlers: Handlers) -> Registration:
        return cls(draft, handlers)

    def to_wire(self, reg_id: str | None) -> pb.Register:
        """The `Register` frame, which names the registration by `reg_id` when a resume keeps it."""
        return pb.Register(
            reg_ref=REG_REF,
            reg_id=reg_id or "",
            group=self.group,
            ops=self.ops,
            capacity=self.capacity.get(),
            descriptor_set=self._descriptor_set,
            descriptor_hash=self._content_hash,
            labels=self.labels.to_wire(),
        )


def _narrowed(only: list[str], handlers: Handlers) -> list[str]:
    """The ops `only` names, which must each have a handler and be named once, in op id order:
    the order of `op_key` (package, service, method), which is the order Rust's `OpId` sorts by."""
    if not only:
        raise _fail(RegistrationFault.OPS_EMPTY, "`only` names no op")
    ops: list[str] = []
    for op in only:
        if not is_op_id(op):
            raise _fail(RegistrationFault.OP_UNREADABLE, f"`{op}` is no op id")
        if handlers.handler(op) is None:
            raise _fail(RegistrationFault.OP_NOT_HANDLED, f"the handlers serve no op `{op}`")
        if op in ops:
            raise _fail(RegistrationFault.OP_LISTED_TWICE, f"`only` names the op `{op}` twice")
        ops.append(op)
    return sorted(ops, key=op_key)
