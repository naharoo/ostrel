package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.google.protobuf.Duration;
import io.github.naharoo.ostrel.sdk.wire.AttemptRef;
import io.github.naharoo.ostrel.sdk.wire.SdkStatus;
import io.github.naharoo.ostrel.sdk.wire.SessionServerFrame;
import io.github.naharoo.ostrel.sdk.wire.Welcome;
import java.util.List;
import java.util.Set;
import org.junit.jupiter.api.Test;

class SessionHandshakeTest {
  private static Welcome.Builder welcome() {
    return Welcome.newBuilder()
        .setSessionId("s_1")
        .setNodeId("n_1")
        .setLeaseTtl(Duration.newBuilder().setSeconds(30))
        .setHeartbeatInterval(Duration.newBuilder().setSeconds(10))
        .setSdkStatus(SdkStatus.SUPPORTED);
  }

  private static SessionServerFrame frameOf(Welcome.Builder welcome) {
    return SessionServerFrame.newBuilder().setWelcome(welcome).build();
  }

  @Test
  void aWelcomeIsReadAsTheSessionItOpens() throws SessionViolation {
    Welcomed welcomed =
        Welcomed.of(
            frameOf(
                welcome()
                    .addCapabilities("drain_ack")
                    .addCapabilities("progress")
                    .addGone(
                        AttemptRef.newBuilder().setCallId("c_x").setBranch("b").setAttempt(2))));
    assertEquals("s_1", welcomed.sessionId());
    assertEquals(java.time.Duration.ofSeconds(30), welcomed.leaseTtl());
    assertEquals(java.time.Duration.ofSeconds(10), welcomed.heartbeatInterval());
    assertEquals(Set.of("drain_ack", "progress"), welcomed.nodeCapabilities());
    assertEquals(1, welcomed.gone().size());
    assertEquals("c_x", welcomed.gone().get(0).callId());
    assertEquals(2, welcomed.gone().get(0).attempt());
    assertFalse(welcomed.deprecated());
  }

  @Test
  void aFeatureIsUsedOnlyWhenTheNodeAlsoListsIt() throws SessionViolation {
    Welcomed bare = Welcomed.of(frameOf(welcome()));
    assertFalse(bare.acknowledgesDrain());
    assertFalse(bare.resumes());
    assertFalse(bare.takesProgress());
    Welcomed full =
        Welcomed.of(
            frameOf(
                welcome()
                    .addCapabilities("drain_ack")
                    .addCapabilities("resume")
                    .addCapabilities("progress")));
    assertTrue(full.acknowledgesDrain());
    assertTrue(full.resumes());
    assertTrue(full.takesProgress());
  }

  @Test
  void aNodeThatListsAFeatureTheResponderDoesNotListGetsNoUseOfIt() throws SessionViolation {
    Welcomed welcomed = Welcomed.of(frameOf(welcome().addCapabilities("telepathy")));
    assertEquals(Set.of("telepathy"), welcomed.nodeCapabilities());
    assertFalse(welcomed.acknowledgesDrain());
  }

  @Test
  void aDeprecatedSdkIsSurfacedAndAnUnspecifiedStatusIsNotDeprecated() throws SessionViolation {
    assertTrue(Welcomed.of(frameOf(welcome().setSdkStatus(SdkStatus.DEPRECATED))).deprecated());
    assertFalse(
        Welcomed.of(frameOf(welcome().setSdkStatus(SdkStatus.SDK_STATUS_UNSPECIFIED)))
            .deprecated());
  }

  @Test
  void aFirstFrameThatIsNoWelcomeBreaksTheProtocolNamingTheFrame() {
    SessionServerFrame heartbeat =
        SessionServerFrame.newBuilder()
            .setHeartbeatAck(io.github.naharoo.ostrel.sdk.wire.HeartbeatAck.getDefaultInstance())
            .build();
    SessionViolation violation = assertThrows(SessionViolation.class, () -> Welcomed.of(heartbeat));
    assertEquals(SessionViolation.Kind.FIRST_FRAME_NOT_WELCOME, violation.kind());
    assertEquals(
        "the first frame of a Session is HEARTBEAT_ACK, not a welcome", violation.getMessage());
  }

  @Test
  void aFrameThatCarriesNothingBreaksTheProtocol() {
    SessionViolation violation =
        assertThrows(
            SessionViolation.class, () -> Welcomed.of(SessionServerFrame.getDefaultInstance()));
    assertEquals(SessionViolation.Kind.EMPTY_FRAME, violation.kind());
    assertEquals("a server frame of the Session carries no frame", violation.getMessage());
  }

  @Test
  void aWelcomeWithoutASessionIdBreaksTheProtocol() {
    SessionViolation violation =
        assertThrows(
            SessionViolation.class, () -> Welcomed.of(frameOf(welcome().clearSessionId())));
    assertEquals(SessionViolation.Kind.WELCOME_WITHOUT_SESSION_ID, violation.kind());
    assertEquals("the welcome names no session", violation.getMessage());
  }

  @Test
  void aWelcomeWithNoHeartbeatIntervalOrANoTimeOneBreaksTheProtocol() {
    for (Welcome.Builder broken :
        List.of(
            welcome().clearHeartbeatInterval(),
            welcome().setHeartbeatInterval(Duration.getDefaultInstance()))) {
      SessionViolation violation =
          assertThrows(SessionViolation.class, () -> Welcomed.of(frameOf(broken)));
      assertEquals(SessionViolation.Kind.WELCOME_HEARTBEAT_INTERVAL, violation.kind());
      assertEquals("the welcome names no heartbeat interval above nothing", violation.getMessage());
    }
  }

  @Test
  void aWelcomeWithNoLeaseTtlOrANoTimeOneBreaksTheProtocol() {
    for (Welcome.Builder broken :
        List.of(welcome().clearLeaseTtl(), welcome().setLeaseTtl(Duration.getDefaultInstance()))) {
      SessionViolation violation =
          assertThrows(SessionViolation.class, () -> Welcomed.of(frameOf(broken)));
      assertEquals(SessionViolation.Kind.WELCOME_LEASE_TTL, violation.kind());
      assertEquals("the welcome names no lease ttl above nothing", violation.getMessage());
    }
  }
}
