"""What a handler may still send on the channel `down` of a streaming call: the items and bytes
the caller granted and the handler has not used."""

from __future__ import annotations

from dataclasses import dataclass

CEILING = 2**64 - 1
"""The most a grant counts for, which is what the wire holds: a grant past it saturates."""


@dataclass
class ItemCredit:
    items: int
    bytes: int

    def add(self, items: int, size: int) -> None:
        """Adds what the caller granted, saturating."""
        self.items = min(self.items + items, CEILING)
        self.bytes = min(self.bytes + size, CEILING)

    def try_take(self, length: int) -> bool:
        """Uses one item of `length` bytes if the credit covers both, and leaves the credit as it
        was if not."""
        if self.items == 0 or self.bytes < length:
            return False
        self.items -= 1
        self.bytes -= length
        return True
