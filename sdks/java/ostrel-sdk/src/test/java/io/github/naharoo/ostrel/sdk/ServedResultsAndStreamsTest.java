package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;

import com.google.protobuf.ByteString;
import io.github.naharoo.ostrel.sdk.wire.AttemptRef;
import io.github.naharoo.ostrel.sdk.wire.CancelInvocation;
import io.github.naharoo.ostrel.sdk.wire.Outcome;
import io.github.naharoo.ostrel.sdk.wire.ResultAck;
import io.github.naharoo.ostrel.sdk.wire.SessionCredits;
import io.github.naharoo.ostrel.sdk.wire.SessionHalfClose;
import io.github.naharoo.ostrel.sdk.wire.SessionItem;
import io.github.naharoo.ostrel.sdk.wire.SessionServerFrame;
import io.github.naharoo.ostrel.sdk.wire.StreamEnd;
import org.junit.jupiter.api.Test;

class ServedResultsAndStreamsTest {
  private static final AttemptKey ATTEMPT = new AttemptKey(Invoking.CALL, "", 1);
  private static final AttemptRef REF = EngineFixture.ref(Invoking.CALL, 1);

  private static Served read(SessionServerFrame.Builder frame) throws SessionViolation {
    return Served.of(frame.build());
  }

  @Test
  void aResultAckSaysWhetherTheNodeAcceptedTheResultAndWantsItAgain() throws SessionViolation {
    assertEquals(
        new Served.ResultAck(ATTEMPT, true, false),
        read(
            SessionServerFrame.newBuilder()
                .setResultAck(ResultAck.newBuilder().setRef(REF).setAccepted(true))));
    assertEquals(
        new Served.ResultAck(ATTEMPT, false, true),
        read(
            SessionServerFrame.newBuilder()
                .setResultAck(ResultAck.newBuilder().setRef(REF).setRetry(true))));
  }

  @Test
  void aCancelNamesTheAttemptAndWhy() throws SessionViolation {
    assertEquals(
        new Served.Cancel(ATTEMPT, "no longer wanted"),
        read(
            SessionServerFrame.newBuilder()
                .setCancel(
                    CancelInvocation.newBuilder().setRef(REF).setReason("no longer wanted"))));
  }

  @Test
  void theFramesOfAStreamNameTheAttemptAndCarryWhatTheCallerSent() throws SessionViolation {
    assertEquals(
        new Served.StreamItem(ATTEMPT, 4, ByteString.copyFromUtf8("p")),
        read(
            SessionServerFrame.newBuilder()
                .setItem(
                    SessionItem.newBuilder()
                        .setRef(REF)
                        .setSeq(4)
                        .setPayload(ByteString.copyFromUtf8("p")))));
    assertEquals(
        new Served.StreamCredits(ATTEMPT, 3, 90),
        read(
            SessionServerFrame.newBuilder()
                .setStreamCredits(
                    SessionCredits.newBuilder().setRef(REF).setItems(3).setBytes(90))));
    assertEquals(
        new Served.StreamHalfClose(ATTEMPT, 5),
        read(
            SessionServerFrame.newBuilder()
                .setHalfClose(SessionHalfClose.newBuilder().setRef(REF).setSeq(5))));
  }

  @Test
  void aStreamEndSaysHowTheNodeEndedTheCallAndAnEndWithNoOutcomeOrAnUnknownCodeIsInterrupted()
      throws SessionViolation {
    assertEquals(
        new Served.StreamEnd(ATTEMPT, OutcomeCode.DEADLINE_EXCEEDED, "IDLE"),
        read(
            SessionServerFrame.newBuilder()
                .setStreamEnd(
                    StreamEnd.newBuilder()
                        .setRef(REF)
                        .setOutcome(
                            Outcome.newBuilder()
                                .setCode(
                                    io.github.naharoo.ostrel.sdk.wire.OutcomeCode.DEADLINE_EXCEEDED)
                                .setDetailCode("IDLE")))));
    assertEquals(
        new Served.StreamEnd(ATTEMPT, OutcomeCode.STREAM_INTERRUPTED, ""),
        read(SessionServerFrame.newBuilder().setStreamEnd(StreamEnd.newBuilder().setRef(REF))));
    assertEquals(
        new Served.StreamEnd(ATTEMPT, OutcomeCode.STREAM_INTERRUPTED, "X"),
        read(
            SessionServerFrame.newBuilder()
                .setStreamEnd(
                    StreamEnd.newBuilder()
                        .setRef(REF)
                        .setOutcome(Outcome.newBuilder().setCodeValue(99).setDetailCode("X")))));
  }

  @Test
  void aFrameOfAnAttemptThatNamesNoneOrAnUnreadableOneIsAViolation() {
    for (SessionServerFrame.Builder frame :
        java.util.List.of(
            SessionServerFrame.newBuilder().setResultAck(ResultAck.getDefaultInstance()),
            SessionServerFrame.newBuilder().setCancel(CancelInvocation.getDefaultInstance()),
            SessionServerFrame.newBuilder().setItem(SessionItem.getDefaultInstance()),
            SessionServerFrame.newBuilder().setStreamCredits(SessionCredits.getDefaultInstance()),
            SessionServerFrame.newBuilder().setHalfClose(SessionHalfClose.getDefaultInstance()),
            SessionServerFrame.newBuilder().setStreamEnd(StreamEnd.getDefaultInstance()))) {
      SessionViolation violation =
          assertThrows(SessionViolation.class, () -> Served.of(frame.build()));
      assertEquals(SessionViolation.Kind.NO_ATTEMPT, violation.kind());
      assertEquals("a frame of the session names no attempt", violation.getMessage());
    }
    SessionViolation unreadable =
        assertThrows(
            SessionViolation.class,
            () ->
                Served.of(
                    SessionServerFrame.newBuilder()
                        .setResultAck(
                            ResultAck.newBuilder().setRef(AttemptRef.newBuilder().setCallId("x")))
                        .build()));
    assertEquals(SessionViolation.Kind.ATTEMPT_UNREADABLE, unreadable.kind());
    assertEquals("the session names `x//0`, which is no attempt", unreadable.getMessage());
  }
}
