package io.github.naharoo.ostrel.sdk;

import java.util.Objects;

/**
 * How a handler ends when it does not answer with the response of its op: an error the op declares,
 * an error it does not, or the report that it stopped because its call was cancelled. Anything else
 * a handler throws is a panic, which the runtime reports as a failure of the handler.
 */
public final class HandlerException extends Exception {
  private static final long serialVersionUID = 1L;

  /** How the handler ended. */
  public enum Kind {
    /** An error the op declares. */
    DECLARED,
    /** An error the op does not declare. */
    UNDECLARED,
    /** The handler stopped because its call was cancelled. */
    CANCELLED
  }

  /** What the failure is. */
  private final Kind kind;

  private final transient DeclaredReply error;

  /** Whether the node may run the attempt again. */
  private final boolean retryable;

  /** What the failure says. */
  private final String text;

  private HandlerException(
      Kind kind, DeclaredReply error, boolean retryable, String text, Throwable cause) {
    super(text, cause, false, false);
    this.kind = kind;
    this.error = error;
    this.retryable = retryable;
    this.text = text;
  }

  /**
   * An error the op declares: one of the error records of the op.
   *
   * @param error the error
   * @return the exception
   */
  public static HandlerException declared(DeclaredReply error) {
    return new HandlerException(
        Kind.DECLARED, Objects.requireNonNull(error, "error"), false, "", null);
  }

  /**
   * An error the op does not declare, such as a database that refused a connection. The call ends
   * {@code RESPONDER_FAILED}, and the caller and the node are told only that the handler failed
   * with an error the op does not declare: the description goes to the responder's own log.
   *
   * @param description what went wrong
   * @return the exception
   */
  public static HandlerException undeclared(String description) {
    return new HandlerException(Kind.UNDECLARED, null, false, description, null);
  }

  /**
   * An error the op does not declare, with the throwable that caused it.
   *
   * @param cause what went wrong
   * @return the exception
   */
  public static HandlerException undeclared(Throwable cause) {
    return new HandlerException(Kind.UNDECLARED, null, false, String.valueOf(cause), cause);
  }

  /**
   * The report that the handler stopped because its call was cancelled, whatever errors the op
   * declares. It is sent as it is, also when nothing cancelled the attempt: the node decides what a
   * cancellation nobody asked for ends the call with.
   *
   * @return the exception
   */
  public static HandlerException cancelled() {
    return new HandlerException(Kind.CANCELLED, null, false, "", null);
  }

  /**
   * Vouches that the handler committed nothing, so the attempt may be tried again. A cancellation
   * and an undeclared error carry no vouching, so both stay as they are.
   *
   * @return a copy that says so
   */
  public HandlerException retryable() {
    return kind == Kind.DECLARED ? new HandlerException(kind, error, true, text, null) : this;
  }

  /**
   * A human-readable message the node sanitizes before a caller sees it. A cancellation and an
   * undeclared error carry none.
   *
   * @param message the message
   * @return a copy that carries it
   */
  public HandlerException withMessage(String message) {
    return kind == Kind.DECLARED
        ? new HandlerException(kind, error, retryable, message, null)
        : this;
  }

  /**
   * How the handler ended.
   *
   * @return the kind
   */
  public Kind kind() {
    return kind;
  }

  DeclaredReply error() {
    return error;
  }

  boolean isRetryable() {
    return retryable;
  }

  /** The message of a declared error, and the description of an undeclared one. */
  String text() {
    return text;
  }
}
