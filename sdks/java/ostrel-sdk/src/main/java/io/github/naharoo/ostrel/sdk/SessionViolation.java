package io.github.naharoo.ostrel.sdk;

/** How the frames a node sends to open a Session break the protocol. */
final class SessionViolation extends Exception {
  private static final long serialVersionUID = 1L;

  enum Kind {
    EMPTY_FRAME,
    FIRST_FRAME_NOT_WELCOME,
    WELCOME_WITHOUT_SESSION_ID,
    WELCOME_HEARTBEAT_INTERVAL,
    WELCOME_LEASE_TTL,
    WELCOME_TWICE,
    NO_ATTEMPT,
    ATTEMPT_UNREADABLE,
    REG_ID_UNREADABLE,
    ATTEMPT_STATE_UNREADABLE,
    UNEXPECTED_FRAME,
    CREDITS
  }

  private final Kind kind;

  SessionViolation(Kind kind, String message) {
    super(message);
    this.kind = kind;
  }

  Kind kind() {
    return kind;
  }
}
