package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;

import io.github.naharoo.ostrel.sdk.wire.Hello;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Optional;
import org.junit.jupiter.api.Test;

class CapabilitiesTest {
  @Test
  void aCallThatReadsOneResultListsTheCallerFeatures() {
    assertEquals("attach,cancel_by_key,moved,progress", Capabilities.forCall(Following.RESULT));
  }

  @Test
  void aCallThatFollowsTheBranchesOfABroadcastAddsBroadcast() {
    assertEquals(
        "attach,broadcast,cancel_by_key,moved,progress", Capabilities.forCall(Following.BRANCHES));
  }

  @Test
  void theOpeningOfAStreamingCallListsStreamsAlone() {
    assertEquals("streams", Capabilities.STREAMING_CALL);
  }

  @Test
  void aResponderListsDrainAckProgressResumeAndStreams() {
    assertEquals(List.of("drain_ack", "progress", "resume", "streams"), Capabilities.RESPONDER);
    assertEquals("drain_ack,progress,resume,streams", Capabilities.responderHeader());
  }

  @Test
  void everyListIsSortedBecauseTheNodeMatchesTheEntriesExactly() {
    for (String list :
        List.of(
            Capabilities.forCall(Following.RESULT),
            Capabilities.forCall(Following.BRANCHES),
            Capabilities.STREAMING_CALL,
            Capabilities.responderHeader())) {
      List<String> entries = new ArrayList<>(List.of(list.split(",")));
      List<String> sorted = new ArrayList<>(entries);
      Collections.sort(sorted);
      assertEquals(sorted, entries, list);
    }
  }

  @Test
  void theHelloOfASessionListsExactlyWhatTheSessionHeaderListsAndNamesTheSdkTheHeaderNames() {
    SessionClientFrame frame = SessionHandshake.hello(Optional.empty());
    assertEquals(SessionClientFrame.FrameCase.HELLO, frame.getFrameCase());
    Hello hello = frame.getHello();
    assertEquals(Capabilities.responderHeader(), String.join(",", hello.getCapabilitiesList()));
    assertEquals(SdkIdentity.header(), hello.getSdk() + "/" + hello.getSdkVersion());
    assertEquals("ostrel-java", hello.getSdk());
    assertEquals(Runtime.version(), hello.getSdkVersion());
    assertEquals("ostrel.gateway.v1", hello.getProtocol());
    assertTrue(!hello.hasResume());
  }

  @Test
  void theSdkHeaderIsTheNameAndTheVersionOfThisRuntime() {
    assertEquals("ostrel-java/" + Runtime.version(), SdkIdentity.header());
  }
}
