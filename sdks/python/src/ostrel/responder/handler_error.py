"""What a handler raises when it does not answer with the response of its op.

A declared error of the op is raised as the exception the op's stub defines. These two are the
others: an error the op does not declare, which the node is told only that it happened, and the
report that the handler stopped because its call was cancelled. Any other exception is a panic.
"""

from __future__ import annotations


class HandlerCancelled(Exception):  # noqa: N818
    """The handler stopped because its call was cancelled, whatever errors the op declares.

    It is sent as it is, also when nothing cancelled the attempt: the node decides what a
    cancellation nobody asked for ends the call with.
    """

    def __init__(self) -> None:
        super().__init__("the handler stopped because its call was cancelled")


class UndeclaredError(Exception):
    """An error the op does not declare, such as a database that refused a connection.

    The call ends `RESPONDER_FAILED`, and the caller and the node are told only that the handler
    failed with an error the op does not declare: the error and its causes go to the responder's
    own log.
    """

    def description(self) -> str:
        """The message and the messages of its causes, for the log."""
        parts = [str(self)]
        cause = self.__cause__
        while cause is not None:
            parts.append(str(cause) or type(cause).__name__)
            cause = cause.__cause__
        return ": ".join(parts)
