"""How many invocations a responder lets a node send it: the capacity of its registration, and the
credits it grants against that capacity."""

from __future__ import annotations

MAX_CAPACITY = 2**32 - 1


class CapacityError(ValueError):
    """A capacity that serves no invocation, or is no count of them."""

    @classmethod
    def zero(cls) -> CapacityError:
        return cls("a capacity of zero serves no invocation")

    @classmethod
    def no_count(cls, capacity: int) -> CapacityError:
        return cls(f"a capacity of {capacity} is no count of invocations")


class CreditsError(Exception):
    """The node sent an invocation the responder granted no credit for."""

    def __init__(self) -> None:
        super().__init__("the node sent an invocation the responder granted no credit for")


class Capacity:
    """How many invocations a registration holds at once."""

    def __init__(self, capacity: int) -> None:
        if capacity == 0:
            raise CapacityError.zero()
        if not 0 < capacity <= MAX_CAPACITY:
            raise CapacityError.no_count(capacity)
        self._capacity = capacity

    def get(self) -> int:
        return self._capacity


class Credits:
    """The credits a node holds for one registration, as far as the responder can know them.

    A credit is a promise to take one invocation, so the responder grants only what its capacity
    leaves free: the credits the node still holds and the attempts in flight together never exceed
    it.
    """

    def __init__(self, capacity: Capacity) -> None:
        self._capacity = capacity
        self._held_by_the_node = 0

    def next_grant(self, in_flight: int) -> int | None:
        """The credits to grant now, which count as held by the node from here on."""
        free = max(self._capacity.get() - in_flight - self._held_by_the_node, 0)
        if free == 0:
            return None
        self._held_by_the_node += free
        return free

    def invoked(self) -> None:
        """The node claimed an invocation, which uses one of its credits."""
        if self._held_by_the_node == 0:
            raise CreditsError
        self._held_by_the_node -= 1

    def new_session(self) -> None:
        """Credits are kept per node: a node that takes over holds none until it is granted some."""
        self._held_by_the_node = 0
