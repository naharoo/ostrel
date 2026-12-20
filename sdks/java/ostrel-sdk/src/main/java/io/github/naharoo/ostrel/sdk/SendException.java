package io.github.naharoo.ostrel.sdk;

/**
 * Why an item of a streaming call was not sent. Unchecked, as the call's own failure is: what to do
 * about it is in {@link #kind()}.
 */
public final class SendException extends RuntimeException {
  private static final long serialVersionUID = 1L;

  /** Why the item was not sent. */
  public enum Kind {
    /** The item is larger than the window the node granted, so no grant can ever cover it. */
    LARGER_THAN_THE_WINDOW,
    /** The call ended, so there is nobody to send to and no credit can arrive. */
    CALL_ENDED,
    /** The sender was half-closed or abandoned already. */
    SENDER_CLOSED,
    /** The thread was interrupted while it waited for credit. */
    INTERRUPTED
  }

  private final transient Kind kind;

  SendException(Kind kind, String message) {
    super(message, null, false, false);
    this.kind = kind;
  }

  /**
   * Why the item was not sent.
   *
   * @return the kind
   */
  public Kind kind() {
    return kind;
  }

  static SendException largerThanTheWindow(long length, long window) {
    return new SendException(
        Kind.LARGER_THAN_THE_WINDOW,
        "an item of "
            + Long.toUnsignedString(length)
            + " bytes is larger than the window of "
            + Long.toUnsignedString(window)
            + " bytes, so no grant can cover it");
  }

  static SendException callEnded(long length) {
    return new SendException(
        Kind.CALL_ENDED,
        "the call ended before the credit for an item of " + length + " bytes arrived");
  }

  static SendException callEndedBeforeClose() {
    return new SendException(Kind.CALL_ENDED, "the call ended, so the sender cannot be closed");
  }

  static SendException senderClosed() {
    return new SendException(Kind.SENDER_CLOSED, "the sender was closed");
  }

  static SendException interrupted(long length) {
    return new SendException(
        Kind.INTERRUPTED,
        "the thread was interrupted while it waited for the credit for an item of "
            + length
            + " bytes");
  }
}
