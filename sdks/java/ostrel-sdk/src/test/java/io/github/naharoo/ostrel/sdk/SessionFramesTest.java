package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;

import io.github.naharoo.ostrel.sdk.wire.AttemptHeartbeat;
import io.github.naharoo.ostrel.sdk.wire.Register;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import java.util.List;
import org.junit.jupiter.api.Test;

class SessionFramesTest {
  private static final RegId ID = RegistrationsTest.ONE;

  @Test
  void aRegisterDeregisterGrantDrainAndReauthAreWrittenAsTheyAre() {
    Register register = Register.newBuilder().setRegRef("registration").setGroup("g1").build();
    assertEquals(register, SessionFrames.register(register).getRegister());
    assertEquals(ID.value(), SessionFrames.deregister(ID).getDeregister().getRegId());
    assertEquals(ID.value(), SessionFrames.grant(ID, 5).getGrant().getRegId());
    assertEquals(5, SessionFrames.grant(ID, 5).getGrant().getN());
    assertEquals(SessionClientFrame.FrameCase.DRAIN, SessionFrames.drain().getFrameCase());
    assertEquals(
        "the token",
        SessionFrames.reauth(new AccessToken("the token")).getReauth().getAccessToken());
  }

  @Test
  void aHeartbeatListsTheAttemptsInFlightByCallBranchAndNumberWhateverOrderTheyAreGivenIn() {
    AttemptKey late = new AttemptKey(AttemptKeyTest.CALL_B, "", 1);
    AttemptKey branch = new AttemptKey(AttemptKeyTest.CALL_A, "g2", 1);
    AttemptKey second = new AttemptKey(AttemptKeyTest.CALL_A, "", 10);
    AttemptKey first = new AttemptKey(AttemptKeyTest.CALL_A, "", 9);
    List<AttemptHeartbeat> listed =
        SessionFrames.heartbeat(List.of(late, branch, second, first))
            .getHeartbeat()
            .getInFlightList();
    assertEquals(
        List.of(first.toWire(), second.toWire(), branch.toWire(), late.toWire()),
        listed.stream().map(AttemptHeartbeat::getRef).toList());
    assertEquals(false, listed.get(0).hasProgress());
  }

  @Test
  void aHeartbeatOfNoAttemptIsEmpty() {
    assertEquals(0, SessionFrames.heartbeat(List.of()).getHeartbeat().getInFlightCount());
    assertEquals(
        SessionClientFrame.FrameCase.HEARTBEAT, SessionFrames.heartbeat(List.of()).getFrameCase());
  }
}
