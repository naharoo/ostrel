package io.github.naharoo.ostrel.sdk;

/**
 * A registration the program declared wrongly, refused before anything is sent: a responder can
 * only narrow what a node sends it, never change what a contract means.
 */
public final class RegistrationException extends RuntimeException {
  private static final long serialVersionUID = 1L;

  /** What is wrong with the registration. */
  public enum Kind {
    /** A fault of one registration of a responder that declares several; the cause names it. */
    IN_REGISTRATION,
    /** No group was named. */
    GROUP_MISSING,
    /** The group is no group name. */
    GROUP,
    /** No capacity was set. */
    CAPACITY_MISSING,
    /** The capacity serves no invocation. */
    CAPACITY,
    /** {@code only} names no op. */
    OPS_EMPTY,
    /** An op named by {@code only} is no op id. */
    OP_UNREADABLE,
    /** An op named by {@code only} has no handler. */
    OP_NOT_HANDLED,
    /** An op is named twice by {@code only}. */
    OP_LISTED_TWICE,
    /** More instance labels than a node accepts. */
    LABELS_TOO_MANY,
    /** An instance label has no name. */
    LABEL_NAME_EMPTY,
    /** An instance label is longer than a node accepts. */
    LABEL_TOO_LONG,
    /** An instance label is declared twice. */
    LABEL_DECLARED_TWICE,
    /** One contract is registered twice in one group. */
    REGISTRATION_REPEATED,
    /** The ops of one registration belong to two contracts. */
    OPS_OF_TWO_CONTRACTS
  }

  /** What is wrong with the registration. */
  private final Kind kind;

  RegistrationException(Kind kind, String message) {
    this(kind, message, null);
  }

  RegistrationException(Kind kind, String message, Throwable cause) {
    super(message, cause, false, false);
    this.kind = kind;
  }

  /**
   * What is wrong.
   *
   * @return the kind
   */
  public Kind kind() {
    return kind;
  }
}
