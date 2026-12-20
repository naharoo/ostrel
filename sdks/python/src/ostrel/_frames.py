"""Frame-level handling of the bytes a node sends, before the HTTP/2 library reads them."""

from __future__ import annotations

_HEADER_SIZE = 9
_GOAWAY = 0x7


class GoawayFilter:
    """Removes GOAWAY frames from a byte stream and reports that one passed.

    The HTTP/2 library closes the whole connection state on a GOAWAY and then rejects the response
    of every call still in flight. A GOAWAY only asks for no new calls, so the connection layer
    takes it off the stream and keeps that knowledge itself.
    """

    def __init__(self) -> None:
        self._pending = bytearray()

    def feed(self, data: bytes) -> tuple[bytes, bool]:
        """The bytes of `data` that are no GOAWAY, and whether a GOAWAY was in it.

        A frame is passed on once it is whole, so a frame split across reads is held back.
        """
        self._pending.extend(data)
        passed = bytearray()
        goaway = False
        while len(self._pending) >= _HEADER_SIZE:
            total = _HEADER_SIZE + int.from_bytes(self._pending[:3], "big")
            if len(self._pending) < total:
                break
            frame = bytes(self._pending[:total])
            del self._pending[:total]
            if frame[3] == _GOAWAY:
                goaway = True
            else:
                passed.extend(frame)
        return bytes(passed), goaway
