"""The names of the SDK's timers, as a time source is told them."""

from __future__ import annotations

from ostrel.timing import Wait

KEEPALIVE_SILENCE = Wait("sdk-keepalive-silence")
"""A call stream that carried no frame for three keepalive intervals."""

DETACH_GRACE = Wait("sdk-detach-grace")
"""A detaching caller waiting for the node to close the stream."""

CALL_DEADLINE = Wait("sdk-call-deadline")
"""The deadline of a keyed call that is submitted again."""

RESUBMISSION_WINDOW = Wait("sdk-resubmission-window")
"""The window within which a keyed call is submitted again."""

RESUBMISSION_BACKOFF = Wait("sdk-resubmission-backoff")
"""The wait between two submissions of a keyed call."""

RPC_ATTEMPT = Wait("sdk-rpc-attempt")
"""The bound of a first Invoke, Cancel or GetCall a node accepts and does not answer."""

REATTACH_BACKOFF = Wait("sdk-reattach-backoff")
"""The wait before a re-attach."""

REATTACH_DEADLINE = Wait("sdk-reattach-deadline")
"""The bound of a re-attach by what is left of the call's deadline."""

REATTACH_ATTEMPT = Wait("sdk-reattach-attempt")
"""The bound of one attempt to open a stream on a call that Ostrel accepted."""

SESSION_OPEN = Wait("sdk-session-open")
"""The bound of one attempt to open a responder's session."""

TOKEN_REQUEST = Wait("sdk-token-request")
"""The bound of a request for an access token."""

SESSION_HEARTBEAT = Wait("sdk-session-heartbeat")
"""The heartbeat of a responder's session, at which the node's silence against the lease is read."""

SESSION_PROGRESS = Wait("sdk-session-progress")
"""The gap before a handler's next progress report is sent."""

SESSION_RESULT_RETRY = Wait("sdk-session-result-retry")
"""The backoff before a result the node asked for again is sent again."""

SESSION_DRAIN = Wait("sdk-session-drain")
"""The drain timeout of a registration."""

SESSION_SETTLE = Wait("sdk-session-settle")
"""A drained session waiting for the node to end its side."""

RECONNECT_BACKOFF = Wait("sdk-reconnect-backoff")
"""The wait before a responder opens a new session."""

RECONNECT_DEADLINE = Wait("sdk-reconnect-deadline")
"""The moment a responder that shut down stops waiting for its handlers."""

AUTHORITY_RELOAD = Wait("sdk-authority-reload")
"""The wait between two reads of the certificate authority file of a gateway channel."""

HANDLER_DEADLINE = Wait("sdk-handler-deadline")
"""The time an attempt has left, after which its handler is told its deadline passed."""

CONNECT = Wait("sdk-connect")
"""The bound of one attempt to connect to a node."""
