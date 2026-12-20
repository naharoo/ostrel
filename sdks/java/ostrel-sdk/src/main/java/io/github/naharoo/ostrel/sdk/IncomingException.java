package io.github.naharoo.ostrel.sdk;

import java.util.Optional;

/** Why the items a handler reads ended in an error rather than at the end the caller sent. */
public final class IncomingException extends RuntimeException {
  private static final long serialVersionUID = 1L;

  /** What went wrong. */
  public enum Kind {
    /** An item of the caller does not decode. */
    UNDECODABLE,
    /** An item came where another was due. */
    OUT_OF_ORDER,
    /** The caller sent an item after it half-closed, or half-closed twice at different places. */
    AFTER_HALF_CLOSE,
    /** The handler was stopped. */
    STOPPED
  }

  private final transient Kind kind;
  private final transient Cancelled cancelled;

  private IncomingException(Kind kind, String message, Cancelled cancelled) {
    super(message, null, false, false);
    this.kind = kind;
    this.cancelled = cancelled;
  }

  static IncomingException undecodable(String why) {
    return new IncomingException(
        Kind.UNDECODABLE, "an item of the caller does not decode: " + why, null);
  }

  static IncomingException outOfOrder(long expected, long got) {
    return new IncomingException(
        Kind.OUT_OF_ORDER,
        "the caller's item "
            + Long.toUnsignedString(got)
            + " came where item "
            + Long.toUnsignedString(expected)
            + " was due",
        null);
  }

  static IncomingException afterHalfClose() {
    return new IncomingException(
        Kind.AFTER_HALF_CLOSE, "the caller sent an item after it half-closed", null);
  }

  static IncomingException stopped(Cancelled why) {
    return new IncomingException(Kind.STOPPED, why.describe(), why);
  }

  /**
   * What went wrong.
   *
   * @return the kind
   */
  public Kind kind() {
    return kind;
  }

  /**
   * Why the handler was stopped.
   *
   * @return the reason, when the kind is {@link Kind#STOPPED}
   */
  public Optional<Cancelled> cancelled() {
    return Optional.ofNullable(cancelled);
  }
}
