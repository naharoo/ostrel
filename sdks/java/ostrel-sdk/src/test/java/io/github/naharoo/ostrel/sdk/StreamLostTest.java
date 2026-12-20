package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;

import java.util.Optional;
import org.junit.jupiter.api.Test;

/** What a caller is told when the stream of a streaming call breaks after Ostrel accepted it. */
class StreamLostTest {
  private static final StreamBroken CLOSED = new StreamBroken.Closed();

  @Test
  void aStreamThatBrokeEndsTheCallStreamInterruptedWithTheExecutionUnknown() {
    Failure failure = Failure.interrupted(new Interruption.StreamLost(CLOSED));

    assertEquals(OutcomeCode.STREAM_INTERRUPTED, failure.code());
    assertEquals(Executed.UNKNOWN, failure.executed());
    assertEquals(RejectReason.UNSPECIFIED, failure.rejectReason());
    assertEquals(Optional.of(new Interruption.StreamLost(CLOSED)), failure.interruption());
  }

  @Test
  void theMessageSaysTheCallIsNeverRecoveredAndThenWhatBrokeIt() {
    Failure failure = Failure.interrupted(new Interruption.StreamLost(CLOSED));

    assertEquals(
        "the call's stream broke, and a streaming call is never recovered: "
            + "the gateway closed the call's stream without a final frame",
        failure.detail());
    assertFalse(failure.detail().isEmpty());
  }

  @Test
  void aFinalFrameThatCarriesAPayloadOnACallThatAnswersInItemsIsABrokenProtocol() {
    assertEquals(
        "the final frame of a call that answers in items carries a payload",
        ProtocolViolation.payloadOnAStreamEnd().message());
  }
}
