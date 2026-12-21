package io.github.naharoo.ostrel.sdk;

/**
 * How the gateway's frames fail to form a call a caller can follow.
 *
 * @param message what was wrong
 */
record ProtocolViolation(String message) {
  /** The kinds of server frame a call stream carries, so a frame out of place can be named. */
  enum FrameKind {
    ACCEPTED("an accepted call"),
    ITEM("an item"),
    CREDITS("credits"),
    PROGRESS("progress"),
    BRANCH("a branch result"),
    FINAL("a final frame"),
    MOVED("a moved call"),
    KEEPALIVE("a keepalive");

    private final String text;

    FrameKind(String text) {
      this.text = text;
    }

    String text() {
      return text;
    }
  }

  static ProtocolViolation emptyFrame() {
    return new ProtocolViolation("a server frame of the call's stream carries no frame");
  }

  static ProtocolViolation unexpectedFrame(FrameKind frame) {
    return new ProtocolViolation(
        "the call's stream carried " + frame.text() + ", which a call of its kind is never sent");
  }

  static ProtocolViolation beforeAccepted(FrameKind frame) {
    return new ProtocolViolation(
        "the call's stream carried " + frame.text() + " before Ostrel accepted the call");
  }

  static ProtocolViolation progressOutOfRange(long percent) {
    return new ProtocolViolation(
        "the call reports progress of " + percent + " percent, which is more than a hundred");
  }

  static ProtocolViolation branchWithoutOutcome(String group) {
    return new ProtocolViolation("the branch `" + group + "` of the call carries no outcome");
  }

  static ProtocolViolation branchRepeated(String group) {
    return new ProtocolViolation("one stream of the call carried the branch `" + group + "` twice");
  }

  static ProtocolViolation branchChanged(String group) {
    return new ProtocolViolation(
        "a stream of the call carried the branch `" + group + "` with another result than before");
  }

  static ProtocolViolation branchNotInFinal(String group) {
    return new ProtocolViolation(
        "the call's stream carried the branch `"
            + group
            + "`, which its final frame does not list");
  }

  static ProtocolViolation branchDiffersFromFinal(String group) {
    return new ProtocolViolation(
        "the call's final frame lists the branch `"
            + group
            + "` with another result than its frame");
  }

  static ProtocolViolation acceptedAfterBranch() {
    return new ProtocolViolation("the gateway accepted the call after it sent a branch of it");
  }

  static ProtocolViolation payloadOnAStreamEnd() {
    return new ProtocolViolation(
        "the final frame of a call that answers in items carries a payload");
  }

  static ProtocolViolation acceptedTwice() {
    return new ProtocolViolation("the gateway accepted the call twice");
  }

  static ProtocolViolation attachedAnotherCall(String callId) {
    return new ProtocolViolation(
        "the gateway attached the caller to `" + callId + "`, which is another call");
  }

  static ProtocolViolation completedBeforeAccepted() {
    return new ProtocolViolation("the call's stream completed the call before Ostrel accepted it");
  }

  static ProtocolViolation acceptedNotACallId(String callId) {
    return new ProtocolViolation("the call `" + callId + "` the gateway accepted is no call id");
  }

  static ProtocolViolation acceptedWithoutDeadline() {
    return new ProtocolViolation("the call the gateway accepted carries no deadline");
  }

  static ProtocolViolation acceptedDeadlineNotATime() {
    return new ProtocolViolation(
        "the deadline of the call the gateway accepted is no point in time");
  }

  static ProtocolViolation finalWithoutOutcome() {
    return new ProtocolViolation("its final frame carries no outcome");
  }

  static ProtocolViolation appErrorWithoutError() {
    return new ProtocolViolation("its final frame reports an error the op declares and no error");
  }

  static ProtocolViolation outcomeUnreadable() {
    return new ProtocolViolation("its final frame reports an outcome this sdk cannot read");
  }

  static ProtocolViolation statusCallNotACallId(String callId) {
    return new ProtocolViolation(
        "the gateway reports the status of a call whose id `" + callId + "` is no call id");
  }

  static ProtocolViolation statusOpNotAnOpId(String op) {
    return new ProtocolViolation(
        "the call `" + op + "` the gateway reports the status of is of no op id");
  }

  static ProtocolViolation statusDeadlineNotATime() {
    return new ProtocolViolation(
        "the deadline of the call the gateway reports the status of is no point in time");
  }

  static ProtocolViolation statusStateUnreadable() {
    return new ProtocolViolation("the gateway reports a call in a state this sdk cannot read");
  }
}
