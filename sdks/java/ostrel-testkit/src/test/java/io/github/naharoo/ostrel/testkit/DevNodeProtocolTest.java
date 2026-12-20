package io.github.naharoo.ostrel.testkit;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.util.List;
import java.util.Optional;
import org.junit.jupiter.api.Test;

class DevNodeProtocolTest {
  private static String bound(String port, String address) {
    return bound(port, address, null);
  }

  private static String bound(String port, String address, String listener) {
    return "{\"msg\":\"this node bound a port\",\"port\":\""
        + port
        + "\",\"address\":\""
        + address
        + "\""
        + (listener == null ? "" : ",\"listener\":\"" + listener + "\"")
        + "}";
  }

  private static final String READY = "{\"msg\":\"this node is ready\"}";

  @Test
  void bindsTheOneDataListenerTheControlPortAndTheOpsPortToPortZeroOnLoopback() {
    assertEquals(
        """
        cluster:
          name: dev
        backend:
          kind: memory
        listeners:
          - name: dev
            kind: grpc
            bind: 127.0.0.1:0
        control:
          bind: 127.0.0.1:0
        ops:
          bind: 127.0.0.1:0
        """,
        DevNodeProtocol.binaryConfig());
  }

  @Test
  void theBoundPortsAreTheOnesOfTheControlPortAndOfTheListenerDevOnceBothAreSaid() {
    Optional<DevNodeProtocol.BoundPorts> ports =
        DevNodeProtocol.boundPorts(
            List.of(
                bound("ops", "127.0.0.1:41001"),
                bound("control", "127.0.0.1:41002"),
                bound("listener", "127.0.0.1:41003", "dev")));

    assertEquals(Optional.of(new DevNodeProtocol.BoundPorts(41003, 41002)), ports);
  }

  @Test
  void areNotKnownWhileTheControlPortIsStillUnsaid() {
    assertEquals(
        Optional.empty(),
        DevNodeProtocol.boundPorts(List.of(bound("listener", "127.0.0.1:41003", "dev"))));
  }

  @Test
  void areNotKnownWhileTheDataListenerIsStillUnsaid() {
    assertEquals(
        Optional.empty(), DevNodeProtocol.boundPorts(List.of(bound("control", "127.0.0.1:41002"))));
  }

  @Test
  void ignoreAListenerOfAnotherNameOtherLinesAndLinesThatAreNoJson() {
    Optional<DevNodeProtocol.BoundPorts> ports =
        DevNodeProtocol.boundPorts(
            List.of(
                "not json",
                "null",
                "7",
                "[1]",
                READY,
                bound("listener", "127.0.0.1:41009", "other"),
                bound("control", "127.0.0.1:41002"),
                bound("listener", "127.0.0.1:41003", "dev")));

    assertEquals(Optional.of(new DevNodeProtocol.BoundPorts(41003, 41002)), ports);
  }

  @Test
  void readThePortOfAnIpv6AddressToo() {
    Optional<DevNodeProtocol.BoundPorts> ports =
        DevNodeProtocol.boundPorts(
            List.of(bound("control", "[::1]:41002"), bound("listener", "[::1]:41003", "dev")));

    assertEquals(Optional.of(new DevNodeProtocol.BoundPorts(41003, 41002)), ports);
  }

  @Test
  void areNotKnownFromALineWhoseAddressHasNoPort() {
    assertEquals(
        Optional.empty(),
        DevNodeProtocol.boundPorts(
            List.of(bound("control", "localhost"), bound("listener", "127.0.0.1:41003", "dev"))));
  }

  @Test
  void theReadyLineIsRecognisedAmongOthers() {
    assertTrue(DevNodeProtocol.isReady(READY));
    assertFalse(DevNodeProtocol.isReady(bound("control", "127.0.0.1:41002")));
    assertFalse(DevNodeProtocol.isReady("not json"));
  }

  @Test
  void theContainerCommandPublishesBothPortsAsTheImageNamesThem() {
    assertEquals(
        List.of("dev", "--data-bind", "0.0.0.0:7700", "--control-bind", "0.0.0.0:7790"),
        DevNodeProtocol.containerCommand());
  }
}
