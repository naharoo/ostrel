"""The warnings the SDK logs that say the node serves its release as deprecated, counted for the
`warned` command."""

from __future__ import annotations

import logging


class DeprecationWarnings(logging.Handler):
    """Counts the records at warning level or above whose message says `deprecated`."""

    def __init__(self) -> None:
        super().__init__(level=logging.WARNING)
        self.count = 0

    def emit(self, record: logging.LogRecord) -> None:
        if "deprecated" in record.getMessage():
            self.count += 1
