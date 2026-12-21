package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;

import org.junit.jupiter.api.Test;

class CancelledTest {
  @Test
  void eachReasonSaysWhyTheAttemptIsBeingStoppedInWordsAPersonReads() {
    assertEquals("the call was cancelled", new Cancelled.Requested("").describe());
    assertEquals(
        "the call was cancelled: no longer wanted",
        new Cancelled.Requested("no longer wanted").describe());
    assertEquals("the attempt's deadline passed", new Cancelled.DeadlinePassed().describe());
    assertEquals("the attempt has ended on the node", new Cancelled.Gone().describe());
    assertEquals("the responder's drain timeout passed", new Cancelled.DrainTimeout().describe());
    assertEquals(
        "the node ended the stream: STREAM_INTERRUPTED",
        new Cancelled.StreamEnded(OutcomeCode.STREAM_INTERRUPTED, "").describe());
    assertEquals(
        "the node ended the stream: DEADLINE_EXCEEDED (IDLE)",
        new Cancelled.StreamEnded(OutcomeCode.DEADLINE_EXCEEDED, "IDLE").describe());
    assertEquals(
        "the session that carried the stream was lost", new Cancelled.SessionLost().describe());
  }

  @Test
  void aForwardedTokenIsNeverPrinted() {
    ForwardedToken token = new ForwardedToken("secret-value");
    assertEquals("ForwardedToken(<redacted>)", token.toString());
    assertEquals("secret-value", token.expose());
    assertEquals(new ForwardedToken("secret-value"), token);
    assertEquals(new ForwardedToken("secret-value").hashCode(), token.hashCode());
  }
}
