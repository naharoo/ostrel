package io.github.naharoo.ostrel.sdk;

/** Why an invocation cannot be charged to a registration. */
final class ChargeException extends Exception {
  private static final long serialVersionUID = 1L;

  /** What is wrong. */
  enum Kind {
    /** The node used a credit nothing granted. */
    UNREQUESTED,
    /** The invocation names no registration and the responder holds several. */
    UNROUTABLE,
    /** The invocation names a registration this responder does not hold in this Session. */
    UNKNOWN
  }

  private final Kind kind;
  private final transient RegId regId;
  private final transient SessionViolation violation;

  private ChargeException(Kind kind, String message, RegId regId, SessionViolation violation) {
    super(message, violation, false, false);
    this.kind = kind;
    this.regId = regId;
    this.violation = violation;
  }

  static ChargeException unrequested(SessionViolation violation) {
    return new ChargeException(Kind.UNREQUESTED, violation.getMessage(), null, violation);
  }

  static ChargeException unroutable() {
    return new ChargeException(
        Kind.UNROUTABLE,
        "the invocation names no registration, and the responder holds several",
        null,
        null);
  }

  static ChargeException unknown(RegId regId) {
    return new ChargeException(
        Kind.UNKNOWN,
        "the invocation names `" + regId + "`, which this responder does not hold",
        regId,
        null);
  }

  Kind kind() {
    return kind;
  }

  /** The registration an {@link Kind#UNKNOWN} invocation names. */
  RegId regId() {
    return regId;
  }

  /** The violation of an {@link Kind#UNREQUESTED} invocation. */
  SessionViolation violation() {
    return violation;
  }
}
