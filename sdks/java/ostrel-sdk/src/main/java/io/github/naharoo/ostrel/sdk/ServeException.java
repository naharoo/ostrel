package io.github.naharoo.ostrel.sdk;

import java.util.List;
import java.util.Optional;

/** Why a responder ended, or never started. */
public final class ServeException extends RuntimeException {
  private static final long serialVersionUID = 1L;

  /** What ended the responder. */
  public enum Kind {
    /** The handlers could not be made. */
    HANDLERS,
    /** A registration was declared wrongly. */
    REGISTRATION,
    /** The client has no access token and cannot get one. */
    NO_TOKEN,
    /** The node refused the Session for good. */
    REFUSED,
    /** The node refused the registration of a responder that has one. */
    REGISTRATION_REFUSED,
    /** The node refused one registration of a responder that has several. */
    ONE_REGISTRATION_REFUSED,
    /** The node broke the Session protocol. */
    VIOLATED,
    /** The responder stopped before the node accepted every registration. */
    STOPPED_BEFORE_READY
  }

  /** Why the responder ended. */
  private final Kind kind;

  private final transient RejectReason reason;
  private final transient List<String> violations;

  private ServeException(
      Kind kind, String message, Throwable cause, RejectReason reason, List<String> violations) {
    super(message, cause, false, false);
    this.kind = kind;
    this.reason = reason;
    this.violations = violations;
  }

  static ServeException handlers(HandlersException cause) {
    return new ServeException(Kind.HANDLERS, cause.getMessage(), cause, null, List.of());
  }

  static ServeException registration(RegistrationException cause) {
    return new ServeException(Kind.REGISTRATION, cause.getMessage(), cause, null, List.of());
  }

  static ServeException noToken(TokenException cause) {
    return new ServeException(
        Kind.NO_TOKEN,
        "the responder has no access token: " + cause.getMessage(),
        cause,
        null,
        List.of());
  }

  static ServeException refused(RpcCode code, String message) {
    return new ServeException(
        Kind.REFUSED,
        "the node refused the session " + code + ": " + message,
        null,
        null,
        List.of());
  }

  static ServeException registrationRefused(RejectReason reason, List<String> violations) {
    return new ServeException(
        Kind.REGISTRATION_REFUSED,
        "the node refused the registration " + reason + ": " + String.join(", ", violations),
        null,
        reason,
        List.copyOf(violations));
  }

  static ServeException oneRegistrationRefused(
      Registrations.Refused which, RejectReason reason, List<String> violations) {
    return new ServeException(
        Kind.ONE_REGISTRATION_REFUSED,
        "the node refused the registration of `"
            + which.contractPackage()
            + "` in the group `"
            + which.group()
            + "` "
            + reason
            + ": "
            + String.join(", ", violations),
        null,
        reason,
        List.copyOf(violations));
  }

  static ServeException violated(SessionViolation violation) {
    return new ServeException(
        Kind.VIOLATED,
        "the node broke the session protocol: " + violation.getMessage(),
        violation,
        null,
        List.of());
  }

  static ServeException stoppedBeforeReady() {
    return new ServeException(
        Kind.STOPPED_BEFORE_READY,
        "the responder stopped before the node accepted every registration",
        null,
        null,
        List.of());
  }

  /**
   * What ended the responder.
   *
   * @return the kind
   */
  public Kind kind() {
    return kind;
  }

  /**
   * Why the node refused a registration, when it did.
   *
   * @return the reason, or empty
   */
  public Optional<RejectReason> rejectReason() {
    return Optional.ofNullable(reason);
  }

  /**
   * The status the node refused the session with, when it did.
   *
   * @return the status name, or empty
   */
  public Optional<String> code() {
    return Optional.empty();
  }

  /**
   * What the node said when it refused the session, as it said it. {@link #getMessage()} is the
   * sentence built from it.
   *
   * @return the node's words, or empty
   */
  public Optional<String> nodeMessage() {
    return Optional.empty();
  }

  /**
   * The contract package of the one registration the node refused, when it refused one of several.
   *
   * @return the contract package, or empty
   */
  public Optional<String> contract() {
    return Optional.empty();
  }

  /**
   * The group of the one registration the node refused, when it refused one of several.
   *
   * @return the group, or empty
   */
  public Optional<String> group() {
    return Optional.empty();
  }

  /**
   * What the node found wrong with a registration it refused.
   *
   * @return the violations, in the order the node named them
   */
  public List<String> violations() {
    return violations;
  }
}
