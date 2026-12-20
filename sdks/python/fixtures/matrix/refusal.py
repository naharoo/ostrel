"""The message a node gave when it refused, read out of what the Python SDK reports.

A fixture prints what the node said and not what its own SDK wrapped it in, so that the four languages of the
matrix print the same line for the same refusal (ADR 1043). A refused call carries the node's message as the
detail of its outcome, and a refused Session as `ServeError.message`; nothing here reads prose.
"""

from __future__ import annotations

from ostrel.outcome import CallFailed
from ostrel.responder.serve_error import ServeError

def said_of_call(failed: BaseException) -> str:
    """What a fixture says of a call that did not complete: the node's own message where the outcome carries
    one, and everything the failure says otherwise."""
    if isinstance(failed, CallFailed) and failed.detail:
        return failed.detail
    return str(failed)


def said_of_serving(failed: BaseException) -> str:
    """What a fixture says of a responder that never became ready: the node's own message where the node
    refused the Session, and everything the failure says otherwise."""
    if isinstance(failed, ServeError) and failed.message:
        return failed.message
    return str(failed)
