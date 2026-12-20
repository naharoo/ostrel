"""The message a node gave when it refused, read out of what the Python SDK reports.

A fixture prints what the node said and not what its own SDK wrapped it in, so that the four languages of the
matrix print the same line for the same refusal (ADR 1043). A refused call carries the node's message as the
detail of its outcome. A refused Session does not: `ServeError.refused` folds the message into its text and
keeps only the code, so the text is read back here — which is what the comment below is for.
"""

from __future__ import annotations

from ostrel.outcome import CallFailed
from ostrel.responder.serve_error import ServeError, ServeFault

#: What `ServeError.refused` puts before the message of the node. The Rust SDK keeps the message as a field of
#: its own; until the Python SDK does too, a fixture that must print the node's own words reads it back out of
#: the composed text, and this constant is the one place that knows the shape.
_REFUSED_PREFIX = "the node refused the session "


def said_of_call(failed: BaseException) -> str:
    """What a fixture says of a call that did not complete: the node's own message where the outcome carries
    one, and everything the failure says otherwise."""
    if isinstance(failed, CallFailed) and failed.detail:
        return failed.detail
    return str(failed)


def said_of_serving(failed: BaseException) -> str:
    """What a fixture says of a responder that never became ready: the node's own message where the node
    refused the Session, and everything the failure says otherwise."""
    if isinstance(failed, ServeError) and failed.fault is ServeFault.REFUSED:
        text = str(failed)
        if text.startswith(_REFUSED_PREFIX):
            _code, _separator, message = text[len(_REFUSED_PREFIX) :].partition(": ")
            if message:
                return message
    return str(failed)
