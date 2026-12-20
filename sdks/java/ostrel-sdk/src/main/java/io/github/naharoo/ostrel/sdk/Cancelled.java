package io.github.naharoo.ostrel.sdk;

/** Why an attempt is being stopped, which a handler that stops cooperates with. */
public sealed interface Cancelled {
  /**
   * The call was cancelled, or the node stopped the attempt for another reason it names.
   *
   * @param reason what the node said, empty when it said nothing
   */
  record Requested(String reason) implements Cancelled {}

  /** The attempt's deadline passed. */
  record DeadlinePassed() implements Cancelled {}

  /**
   * The node no longer holds the attempt: its result was accepted or another attempt won, its lease
   * expired, or the call is over.
   */
  record Gone() implements Cancelled {}

  /** The responder is shutting down and waited as long as it was told to. */
  record DrainTimeout() implements Cancelled {}

  /**
   * The node ended the stream of the call, which no cancel it sent says: an idle timeout, an
   * interruption or a limit the stream broke.
   *
   * @param code how the node ended the call
   * @param detailCode the detail code the node gave, empty when it gave none
   */
  record StreamEnded(OutcomeCode code, String detailCode) implements Cancelled {}

  /**
   * The Session that carried the stream was lost. A stream is never resumed, so the handler's
   * channels are closed and its result is never sent.
   */
  record SessionLost() implements Cancelled {}

  /**
   * What the reason says, for a person.
   *
   * @return the description
   */
  default String describe() {
    return switch (this) {
      case Requested requested ->
          requested.reason().isEmpty()
              ? "the call was cancelled"
              : "the call was cancelled: " + requested.reason();
      case DeadlinePassed deadline -> "the attempt's deadline passed";
      case Gone gone -> "the attempt has ended on the node";
      case DrainTimeout drain -> "the responder's drain timeout passed";
      case StreamEnded ended ->
          ended.detailCode().isEmpty()
              ? "the node ended the stream: " + ended.code()
              : "the node ended the stream: " + ended.code() + " (" + ended.detailCode() + ")";
      case SessionLost lost -> "the session that carried the stream was lost";
    };
  }
}
