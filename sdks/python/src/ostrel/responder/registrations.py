"""The registrations of a responder, which one Session carries together: what each asks the node
for, the credits each has granted, which attempts run for which, and what the node has made of
each."""

from __future__ import annotations

import enum
from dataclasses import dataclass
from typing import TYPE_CHECKING

from ostrel.responder.credits import Credits, CreditsError
from ostrel.responder.registration import Draft, Registration, RegistrationError, RegistrationFault

if TYPE_CHECKING:
    from collections.abc import Callable, Sequence

    from ostrel.gateway.v1 import gateway_pb2 as pb
    from ostrel.responder.handlers import Handler, Handlers
    from ostrel.responder.ids import AttemptRef
    from ostrel.timing import Moment

_REG_REF = "registration"


class ChargeFault(enum.Enum):
    UNREQUESTED = enum.auto()
    UNROUTABLE = enum.auto()
    UNKNOWN = enum.auto()


class ChargeError(Exception):
    """Why an invocation cannot be charged to a registration."""

    def __init__(self, fault: ChargeFault, message: str) -> None:
        super().__init__(message)
        self.fault = fault


class _Binding(enum.Enum):
    UNBOUND = enum.auto()
    """The node holds nothing of it yet."""
    BOUND = enum.auto()
    """The node held it in the last Session and has not said it holds it in this one."""
    CONFIRMED = enum.auto()


@dataclass
class _Held:
    registration: Registration
    handlers: dict[str, Handler]
    credits: Credits
    binding: _Binding = _Binding.UNBOUND
    reg_id: str | None = None

    def register(self, reg_ref: str) -> pb.Register:
        wire = self.registration.to_wire(self.reg_id)
        wire.reg_ref = reg_ref
        return wire


def _reg_ref_of(index: int) -> str:
    """The first registration keeps the reference a lone registration always had, so what a
    responder of one registration writes does not depend on the others being possible."""
    return _REG_REF if index == 0 else f"{_REG_REF}-{index}"


class Registrations:
    """Every registration of one responder, in the order the program declared them."""

    def __init__(self, held: list[_Held]) -> None:
        self._held = held
        self._owners: dict[AttemptRef, int] = {}

    @classmethod
    def of(cls, declared: Sequence[tuple[Draft, Handlers]]) -> Registrations:
        """The registrations the program declared, each with the handlers it serves, which are
        refused unless they are one registration per contract and group. The first registration at
        fault is refused, named by its position from one."""
        held: list[_Held] = []
        for index, (draft, handlers) in enumerate(declared):
            try:
                registration = Registration.of(draft, handlers)
            except RegistrationError as source:
                raise RegistrationError.in_registration(index + 1, draft.group, source) from None
            for earlier, other in enumerate(held):
                if (
                    other.registration.contract == registration.contract
                    and other.registration.group == registration.group
                ):
                    raise RegistrationError(
                        RegistrationFault.REGISTRATION_REPEATED,
                        f"the contract `{registration.contract}` is registered twice in the group "
                        f"`{registration.group}`, by registrations {earlier + 1} and {index + 1}",
                    )
            served = {
                op: handler
                for op in registration.ops
                if (handler := handlers.handler(op)) is not None
            }
            held.append(_Held(registration, served, Credits(registration.capacity)))
        return cls(held)

    def __len__(self) -> int:
        return len(self._held)

    def fresh_registers(self) -> list[pb.Register]:
        """The `Register` frames of a node that holds none of them: every registration forgets the
        id a node gave it."""
        for held in self._held:
            held.binding = _Binding.UNBOUND
            held.reg_id = None
        return self._registers_where(lambda held: held.reg_id is None)

    def unbound_registers(self) -> list[pb.Register]:
        """The `Register` frames of the registrations a node that resumed the last Session does
        not hold."""
        return self._registers_where(lambda held: held.reg_id is None)

    def resumed(self) -> list[pb.Register]:
        """The registrations a node that resumes the last Session re-binds, each named by its id."""
        return self._registers_where(lambda held: held.reg_id is not None)

    def _registers_where(self, wanted: Callable[[_Held], bool]) -> list[pb.Register]:
        return [
            held.register(_reg_ref_of(index))
            for index, held in enumerate(self._held)
            if wanted(held)
        ]

    def confirm(self, reg_ref: str, reg_id: str) -> int | None:
        """The node holds the registration it knows as `reg_ref` under `reg_id`. Answers which
        registration that is, or none when none was asked for under that reference."""
        index = self._index_of(reg_ref)
        if index is None:
            return None
        held = self._held[index]
        held.binding = _Binding.CONFIRMED
        held.reg_id = reg_id
        return index

    def _index_of(self, reg_ref: str) -> int | None:
        for index in range(len(self._held)):
            if _reg_ref_of(index) == reg_ref:
                return index
        return None

    def all_confirmed(self) -> bool:
        return all(held.binding is _Binding.CONFIRMED for held in self._held)

    def new_session(self) -> None:
        """A node holds credits per Session: a new one holds none, and has confirmed none of the
        registrations it is asked to re-bind."""
        for held in self._held:
            held.credits.new_session()
            if held.binding is _Binding.CONFIRMED:
                held.binding = _Binding.BOUND

    def grants(self, in_flight: Sequence[AttemptRef]) -> list[tuple[str, int]]:
        """The credits to grant each registration now, given the attempts in flight, which count
        against the registration that took each of them. Nothing is granted until the node holds
        every registration, so that a refusal of one is known before any invocation of another is
        served."""
        self._owners = {
            attempt: owner for attempt, owner in self._owners.items() if attempt in in_flight
        }
        if not self.all_confirmed():
            return []
        granted: list[tuple[str, int]] = []
        for index, held in enumerate(self._held):
            running = sum(1 for attempt in in_flight if self._owners.get(attempt) == index)
            grant = held.credits.next_grant(running)
            if grant is not None and held.reg_id is not None:
                granted.append((held.reg_id, grant))
        return granted

    def charge(self, reg_id: str | None, attempt: AttemptRef | None) -> int:
        """An invocation used a credit of the registration it names, or of the only registration
        the responder holds when it names none. Answers which registration that is. A registration
        the node has not confirmed in this Session holds no credit, so naming one is naming a
        registration not held."""
        if reg_id is not None:
            index = self._confirmed_index(reg_id)
        elif len(self._held) == 1:
            index = 0
        else:
            raise ChargeError(
                ChargeFault.UNROUTABLE,
                "the invocation names no registration, and the responder holds several",
            )
        try:
            self._held[index].credits.invoked()
        except CreditsError as error:
            raise ChargeError(ChargeFault.UNREQUESTED, str(error)) from None
        if attempt is not None:
            self._owners[attempt] = index
        return index

    def _confirmed_index(self, reg_id: str) -> int:
        for index, held in enumerate(self._held):
            if held.binding is _Binding.CONFIRMED and held.reg_id == reg_id:
                return index
        raise ChargeError(
            ChargeFault.UNKNOWN,
            f"the invocation names `{reg_id}`, which this responder does not hold",
        )

    def handler(self, index: int, op: str) -> Handler | None:
        """The handler of `op` in the registration at `index`, if that registration serves it."""
        if not 0 <= index < len(self._held):
            return None
        return self._held[index].handlers.get(op)

    def holds(self, reg_id: str) -> bool:
        return any(held.reg_id == reg_id for held in self._held)

    def reg_ids(self) -> list[str]:
        """The ids the node gave the registrations it holds, in declaration order."""
        return [held.reg_id for held in self._held if held.reg_id is not None]

    def drain_deadlines(self, asked: Moment) -> list[tuple[int, Moment]]:
        """When each registration stops waiting for its handlers, once a drain was asked for."""
        return [
            (index, asked + held.registration.drain_timeout)
            for index, held in enumerate(self._held)
        ]

    def longest_drain_timeout(self) -> float:
        """How long a responder that shuts down waits at most: what the one that waits longest
        does."""
        return max((held.registration.drain_timeout for held in self._held), default=0.0)

    def refused(self, reg_ref: str) -> tuple[str, str] | None:
        """The contract and group of the registration the node knows as `reg_ref`."""
        index = self._index_of(reg_ref)
        if index is None:
            return None
        registration = self._held[index].registration
        return registration.contract, registration.group

    def owned_by(self, indices: Sequence[int], attempt: AttemptRef) -> bool:
        """Whether the attempt is one of those taken for a registration among `indices`."""
        owner = self._owners.get(attempt)
        return owner is not None and owner in indices

    def group(self, index: int) -> str | None:
        if not 0 <= index < len(self._held):
            return None
        return self._held[index].registration.group

    def confirmed_ids(self) -> list[str]:
        """The ids of the registrations the node confirmed in the Session that is open."""
        return [
            held.reg_id
            for held in self._held
            if held.binding is _Binding.CONFIRMED and held.reg_id is not None
        ]
