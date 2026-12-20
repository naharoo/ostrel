package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertInstanceOf;
import static org.junit.jupiter.api.Assertions.assertThrows;

import io.github.naharoo.ostrel.sdk.wire.AttemptState;
import io.github.naharoo.ostrel.sdk.wire.Drained;
import io.github.naharoo.ostrel.sdk.wire.GoAway;
import io.github.naharoo.ostrel.sdk.wire.HeartbeatAck;
import io.github.naharoo.ostrel.sdk.wire.ReAuthOk;
import io.github.naharoo.ostrel.sdk.wire.RegState;
import io.github.naharoo.ostrel.sdk.wire.RegisterFailed;
import io.github.naharoo.ostrel.sdk.wire.Registered;
import io.github.naharoo.ostrel.sdk.wire.SessionServerFrame;
import java.time.Duration;
import java.util.List;
import java.util.Optional;
import org.junit.jupiter.api.Test;

class ServedTest {
  private static final String ID = RegistrationsTest.ONE.value();

  private static SessionViolation violated(SessionServerFrame frame) {
    return assertThrows(SessionViolation.class, () -> Served.of(frame));
  }

  @Test
  void aRegisteredSaysWhichRegistrationTheNodeHoldsUnderWhichId() throws SessionViolation {
    Served served =
        Served.of(
            SessionServerFrame.newBuilder()
                .setRegistered(Registered.newBuilder().setRegRef("registration-1").setRegId(ID))
                .build());
    assertEquals(new Served.Registered("registration-1", RegistrationsTest.ONE), served);
  }

  @Test
  void aRegisteredWithAnIdThatIsNoRegistrationIdIsAViolation() {
    SessionViolation violation =
        violated(
            SessionServerFrame.newBuilder()
                .setRegistered(Registered.newBuilder().setRegRef("registration").setRegId("nope"))
                .build());
    assertEquals(SessionViolation.Kind.REG_ID_UNREADABLE, violation.kind());
    assertEquals("the session names `nope`, which is no registration", violation.getMessage());
  }

  @Test
  void aRefusedRegistrationSaysWhyAndWhatIsWrong() throws SessionViolation {
    Served served =
        Served.of(
            SessionServerFrame.newBuilder()
                .setRegisterFailed(
                    RegisterFailed.newBuilder()
                        .setRegRef("registration")
                        .setReason(
                            io.github.naharoo.ostrel.sdk.wire.RejectReason.INCOMPATIBLE_CONTRACT)
                        .addViolations("one")
                        .addViolations("two"))
                .build());
    assertEquals(
        new Served.RegisterFailed(
            "registration", RejectReason.INCOMPATIBLE_CONTRACT, List.of("one", "two")),
        served);
  }

  @Test
  void aHeartbeatAckSaysWhichRegistrationsAreLiveAndWhatBecameOfEachAttempt()
      throws SessionViolation {
    String call = AttemptKeyTest.CALL_A;
    Served served =
        Served.of(
            SessionServerFrame.newBuilder()
                .setHeartbeatAck(
                    HeartbeatAck.newBuilder()
                        .addRegistrations(RegState.newBuilder().setRegId(ID).setLive(false))
                        .addAttempts(state(call, 1, AttemptState.State.RUNNING, ""))
                        .addAttempts(
                            state(call, 2, AttemptState.State.CANCEL_REQUESTED, "caller left"))
                        .addAttempts(state(call, 3, AttemptState.State.GONE, "")))
                .build());
    assertEquals(
        new Served.HeartbeatAck(
            List.of(new Served.RegLive(RegistrationsTest.ONE, false)),
            List.of(
                new Served.AttemptReport(
                    new AttemptKey(call, "", 1), Served.AttemptStatus.RUNNING, ""),
                new Served.AttemptReport(
                    new AttemptKey(call, "", 2),
                    Served.AttemptStatus.CANCEL_REQUESTED,
                    "caller left"),
                new Served.AttemptReport(
                    new AttemptKey(call, "", 3), Served.AttemptStatus.GONE, ""))),
        served);
  }

  private static AttemptState.Builder state(
      String call, int attempt, AttemptState.State state, String reason) {
    return AttemptState.newBuilder()
        .setRef(new AttemptKey(call, "", attempt).toWire())
        .setState(state)
        .setCancelReason(reason);
  }

  @Test
  void aHeartbeatAckThatNamesNoAttemptAnUnreadableOneOrAStateThatIsNoneIsAViolation() {
    SessionViolation none =
        violated(
            SessionServerFrame.newBuilder()
                .setHeartbeatAck(
                    HeartbeatAck.newBuilder()
                        .addAttempts(
                            AttemptState.newBuilder().setState(AttemptState.State.RUNNING)))
                .build());
    assertEquals(SessionViolation.Kind.NO_ATTEMPT, none.kind());
    assertEquals("a frame of the session names no attempt", none.getMessage());

    SessionViolation unreadable =
        violated(
            SessionServerFrame.newBuilder()
                .setHeartbeatAck(
                    HeartbeatAck.newBuilder()
                        .addAttempts(state("c_x", 1, AttemptState.State.RUNNING, "")))
                .build());
    assertEquals(SessionViolation.Kind.ATTEMPT_UNREADABLE, unreadable.kind());
    assertEquals("the session names `c_x//1`, which is no attempt", unreadable.getMessage());

    SessionViolation unspecified =
        violated(
            SessionServerFrame.newBuilder()
                .setHeartbeatAck(
                    HeartbeatAck.newBuilder()
                        .addAttempts(
                            state(
                                AttemptKeyTest.CALL_A,
                                1,
                                AttemptState.State.STATE_UNSPECIFIED,
                                "")))
                .build());
    assertEquals(SessionViolation.Kind.ATTEMPT_STATE_UNREADABLE, unspecified.kind());
    assertEquals(
        "a HeartbeatAck reports an attempt in a state this sdk cannot read",
        unspecified.getMessage());

    SessionViolation badReg =
        violated(
            SessionServerFrame.newBuilder()
                .setHeartbeatAck(
                    HeartbeatAck.newBuilder().addRegistrations(RegState.newBuilder().setRegId("x")))
                .build());
    assertEquals(SessionViolation.Kind.REG_ID_UNREADABLE, badReg.kind());
  }

  @Test
  void aGoAwayMayNameHowLongToWaitAndADrainedReAuthedAndWelcomeAreRead() throws SessionViolation {
    assertEquals(
        new Served.GoAway(Optional.of(Duration.ofMillis(1500))),
        Served.of(
            SessionServerFrame.newBuilder()
                .setGoAway(
                    GoAway.newBuilder()
                        .setReconnectAfter(Durations.toProto(Duration.ofMillis(1500))))
                .build()));
    assertEquals(
        new Served.GoAway(Optional.empty()),
        Served.of(SessionServerFrame.newBuilder().setGoAway(GoAway.getDefaultInstance()).build()));
    assertEquals(
        new Served.Drained(),
        Served.of(
            SessionServerFrame.newBuilder().setDrained(Drained.getDefaultInstance()).build()));
    assertEquals(
        new Served.ReAuthed(),
        Served.of(
            SessionServerFrame.newBuilder().setReauthOk(ReAuthOk.getDefaultInstance()).build()));
    SessionServerFrame welcome =
        SessionServerFrame.newBuilder()
            .setWelcome(
                io.github.naharoo.ostrel.sdk.wire.Welcome.newBuilder()
                    .setSessionId("s1")
                    .setLeaseTtl(Durations.toProto(Duration.ofSeconds(6)))
                    .setHeartbeatInterval(Durations.toProto(Duration.ofSeconds(2))))
            .build();
    assertEquals(
        "s1", assertInstanceOf(Served.Welcome.class, Served.of(welcome)).welcomed().sessionId());
  }

  @Test
  void aFrameThatCarriesNothingIsAViolation() {
    SessionViolation violation = violated(SessionServerFrame.getDefaultInstance());
    assertEquals(SessionViolation.Kind.EMPTY_FRAME, violation.kind());
  }

  @Test
  void aFrameThisRuntimeDoesNotServeYetIsAViolationNamingIt() {
    SessionViolation violation =
        violated(
            SessionServerFrame.newBuilder()
                .setInvocation(io.github.naharoo.ostrel.sdk.wire.Invocation.getDefaultInstance())
                .build());
    assertEquals(SessionViolation.Kind.UNEXPECTED_FRAME, violation.kind());
    assertEquals(
        "the session carried INVOCATION, which this responder cannot serve yet",
        violation.getMessage());
  }
}
