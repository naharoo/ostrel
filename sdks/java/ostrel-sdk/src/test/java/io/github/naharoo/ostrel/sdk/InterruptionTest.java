package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;

import java.time.Duration;
import java.util.Optional;
import org.junit.jupiter.api.Test;

/** What the SDK stands in for Ostrel with when no final frame decided the call, from one table. */
class InterruptionTest {
  private static void expect(
      Interruption interruption,
      OutcomeCode code,
      Executed executed,
      RejectReason reason,
      String detailCode,
      String detail) {
    Failure failure = Failure.interrupted(interruption);
    assertEquals(code, failure.code(), detail);
    assertEquals(executed, failure.executed(), detail);
    assertEquals(reason, failure.rejectReason(), detail);
    assertEquals(detailCode, failure.detailCode(), detail);
    assertEquals(detail, failure.detail());
    assertEquals(Optional.of(interruption), failure.interruption());
    assertEquals(0, failure.attempts());
    assertEquals("the call ended " + code + ", executed " + executed, failure.message(), detail);
  }

  private static final String BEFORE =
      "the call's stream broke before Ostrel accepted the call, which may have admitted it already";

  @Test
  void aBreakBeforeAcceptanceEndsUnavailableAndNeverSaysTheCallDidNotRun() {
    expect(
        new Interruption.BeforeAccepted(new StreamBroken.Closed()),
        OutcomeCode.UNAVAILABLE,
        Executed.UNKNOWN,
        RejectReason.UNSPECIFIED,
        "",
        BEFORE + ": the gateway closed the call's stream without a final frame");
  }

  @Test
  void aRequestProvedNeverWrittenEndsUnavailableAndSaysTheCallDidNotRun() {
    expect(
        new Interruption.BeforeAccepted(
            new StreamBroken.NeverWritten(RpcCode.UNAVAILABLE, "connection refused")),
        OutcomeCode.UNAVAILABLE,
        Executed.NO,
        RejectReason.UNSPECIFIED,
        "",
        "the request never reached a node, so the call cannot have run: no byte of the request was written, the rpc ended UNAVAILABLE: connection refused");
  }

  @Test
  void everyBreakNamesItsOwnLevel() {
    assertEquals(
        "the gateway ended the call's stream UNAVAILABLE: draining",
        new StreamBroken.Rpc(RpcCode.UNAVAILABLE, "draining").message());
    assertEquals(
        "no node answered within the time an attempt is given",
        new StreamBroken.NoNodeAnswered().message());
    assertEquals(
        "the call's stream carried no frame for 90s, so the gateway serving it is gone",
        new StreamBroken.Silent(Duration.ofSeconds(90)).message());
    assertEquals(
        "the node serving the call moved it elsewhere: rolling",
        new StreamBroken.Moved("rolling").message());
  }

  @Test
  void aReAttachThatCannotBeMadeEndsUnavailableUnknown() {
    expect(
        new Interruption.Reattach(new StreamBroken.Rpc(RpcCode.NOT_FOUND, "no such call")),
        OutcomeCode.UNAVAILABLE,
        Executed.UNKNOWN,
        RejectReason.UNSPECIFIED,
        "",
        "the sdk could not re-attach to the accepted call: the gateway ended the call's stream NOT_FOUND: no such call");
  }

  @Test
  void aDeadlineThatPassedWhileReAttachingEndsDeadlineExceededUnknown() {
    expect(
        new Interruption.DeadlinePassed(),
        OutcomeCode.DEADLINE_EXCEEDED,
        Executed.UNKNOWN,
        RejectReason.UNSPECIFIED,
        "",
        "the call's deadline passed while the sdk was re-attaching to it");
  }

  @Test
  void aBrokenProtocolEndsInternalUnknown() {
    expect(
        new Interruption.Protocol(ProtocolViolation.acceptedTwice()),
        OutcomeCode.INTERNAL,
        Executed.UNKNOWN,
        RejectReason.UNSPECIFIED,
        "",
        "the gateway broke the call protocol: the gateway accepted the call twice");
  }

  @Test
  void aCallerWithNoTokenNeverRanItsCallButCannotKnowWhatAnAttachedOneDid() {
    TokenException token = TokenException.endpointUnreachable("down");
    expect(
        new Interruption.Unauthenticated(token),
        OutcomeCode.REJECTED,
        Executed.NO,
        RejectReason.UNAUTHENTICATED,
        "",
        "the caller has no access token: the token endpoint cannot be reached: down");
    expect(
        new Interruption.AttachUnauthenticated(token),
        OutcomeCode.UNAVAILABLE,
        Executed.UNKNOWN,
        RejectReason.UNSPECIFIED,
        "",
        "the sdk could not attach to the accepted call: the caller has no access token: the token endpoint cannot be reached: down");
  }

  @Test
  void aRequestTheSdkRefusedToSendNeverRanItsCall() {
    expect(
        new Interruption.InvalidRequest("the timeout is nothing"),
        OutcomeCode.REJECTED,
        Executed.NO,
        RejectReason.INVALID_ARGUMENT,
        "",
        "the sdk refused the request before sending it: the timeout is nothing");
  }

  @Test
  void aResultTheSdkCannotReadAndAnErrorTheOpDoesNotDeclareWereProducedByAHandlerThatRan() {
    expect(
        new Interruption.UnreadableResponse("bad tag", Executed.YES),
        OutcomeCode.INTERNAL,
        Executed.YES,
        RejectReason.UNSPECIFIED,
        "INVALID_RESPONSE",
        "the result the responder sent cannot be read: bad tag");
    expect(
        new Interruption.UnreadableResponse("bad tag", Executed.UNKNOWN),
        OutcomeCode.INTERNAL,
        Executed.UNKNOWN,
        RejectReason.UNSPECIFIED,
        "INVALID_RESPONSE",
        "the result the responder sent cannot be read: bad tag");
    expect(
        new Interruption.UndeclaredError("acme.Surprise", Executed.YES),
        OutcomeCode.RESPONDER_FAILED,
        Executed.YES,
        RejectReason.UNSPECIFIED,
        "UNDECLARED_ERROR",
        "the responder reported `acme.Surprise`, which the op does not declare");
  }

  @Test
  void everyProtocolViolationNamesWhatWasWrong() {
    assertEquals(
        "a server frame of the call's stream carries no frame",
        ProtocolViolation.emptyFrame().message());
    assertEquals(
        "the call's stream carried a keepalive, which a call of its kind is never sent",
        ProtocolViolation.unexpectedFrame(ProtocolViolation.FrameKind.KEEPALIVE).message());
    assertEquals(
        "the call's stream carried progress before Ostrel accepted the call",
        ProtocolViolation.beforeAccepted(ProtocolViolation.FrameKind.PROGRESS).message());
    assertEquals(
        "the call reports progress of 300 percent, which is more than a hundred",
        ProtocolViolation.progressOutOfRange(300).message());
    assertEquals(
        "the gateway attached the caller to `c_x`, which is another call",
        ProtocolViolation.attachedAnotherCall("c_x").message());
    assertEquals(
        "the call's stream completed the call before Ostrel accepted it",
        ProtocolViolation.completedBeforeAccepted().message());
    assertEquals(
        "the call `nope` the gateway accepted is no call id",
        ProtocolViolation.acceptedNotACallId("nope").message());
    assertEquals(
        "the call the gateway accepted carries no deadline",
        ProtocolViolation.acceptedWithoutDeadline().message());
    assertEquals(
        "the deadline of the call the gateway accepted is no point in time",
        ProtocolViolation.acceptedDeadlineNotATime().message());
    assertEquals(
        "the gateway reports a call in a state this sdk cannot read",
        ProtocolViolation.statusStateUnreadable().message());
    assertEquals(
        "the gateway reports the status of a call whose id `x` is no call id",
        ProtocolViolation.statusCallNotACallId("x").message());
    assertEquals(
        "the call `y` the gateway reports the status of is of no op id",
        ProtocolViolation.statusOpNotAnOpId("y").message());
    assertEquals(
        "the deadline of the call the gateway reports the status of is no point in time",
        ProtocolViolation.statusDeadlineNotATime().message());
  }
}
