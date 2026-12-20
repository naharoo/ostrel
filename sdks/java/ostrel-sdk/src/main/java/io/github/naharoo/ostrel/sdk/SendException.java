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
    INTERRUPTED,
    /** The handler that sends was stopped. */
    STOPPED,
    /** The item is larger than the op allows. */
    ITEM_TOO_LARGE,
    /** The op allows no more items than were sent. */
    TOO_MANY_ITEMS
  }

  private final transient Kind kind;
  private final transient Cancelled cancelled;

  SendException(Kind kind, String message) {
    this(kind, message, null);
  }

  private SendException(Kind kind, String message, Cancelled cancelled) {
    super(message, null, false, false);
    this.kind = kind;
    this.cancelled = cancelled;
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

  static SendException stopped(Cancelled why) {
    return new SendException(Kind.STOPPED, why.describe(), why);
  }

  static SendException itemTooLarge(long size, long limit) {
    return new SendException(
        Kind.ITEM_TOO_LARGE,
        "an item of "
            + Long.toUnsignedString(size)
            + " bytes is over the "
            + Long.toUnsignedString(limit)
            + " the op allows");
  }

  static SendException tooManyItems(long limit) {
    return new SendException(
        Kind.TOO_MANY_ITEMS,
        "the op allows " + Long.toUnsignedString(limit) + " items and all were sent");
  }

  /**
   * Why the handler was stopped.
   *
   * @return the reason, when the kind is {@link Kind#STOPPED}
   */
  public java.util.Optional<Cancelled> cancelled() {
    return java.util.Optional.ofNullable(cancelled);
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
