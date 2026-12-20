package io.github.naharoo.ostrel.sdk;

/** The handlers a responder serves could not be made, which is a fault of the program. */
public final class HandlersException extends RuntimeException {
  private static final long serialVersionUID = 1L;

  /** What is wrong with the handlers. */
  public enum Kind {
    /** An op id of a handler is no op id. */
    OP_UNREADABLE,
    /** The content hash of the contract is no content hash. */
    CONTENT_HASH_UNREADABLE,
    /** No handler is given. */
    NO_HANDLERS,
    /** One op has two handlers. */
    OP_HANDLED_TWICE,
    /** Handlers of two contracts are served together as one. */
    DIFFERENT_CONTRACTS,
    /** A handler of one exchange pattern is made for an op of another. */
    WRONG_PATTERN
  }

  /** What is wrong with the handlers. */
  private final Kind kind;

  HandlersException(Kind kind, String message) {
    super(message, null, false, false);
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
