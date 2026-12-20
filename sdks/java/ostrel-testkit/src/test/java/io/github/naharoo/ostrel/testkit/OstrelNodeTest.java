package io.github.naharoo.ostrel.testkit;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertThrows;

import io.github.naharoo.ostrel.sdk.ClientId;
import io.github.naharoo.ostrel.sdk.ClientSecret;
import io.github.naharoo.ostrel.sdk.Config;
import io.github.naharoo.ostrel.sdk.Credentials;
import io.github.naharoo.ostrel.sdk.Ostrel;
import java.util.Map;
import org.junit.jupiter.api.Test;

class OstrelNodeTest {
  private static final class FakeStarter implements NodeStarter {
    NodeSource seen;
    RunningNode given;
    NodeLaunchError refusal;

    FakeStarter(RunningNode given) {
      this.given = given;
    }

    FakeStarter(NodeLaunchError refusal) {
      this.refusal = refusal;
    }

    @Override
    public RunningNode start(NodeSource source) {
      seen = source;
      if (refusal != null) {
        throw refusal;
      }
      return given;
    }
  }

  private static final class FakeRunning implements RunningNode {
    final Endpoints endpoints;
    int stopped;

    FakeRunning(Endpoints endpoints) {
      this.endpoints = endpoints;
    }

    @Override
    public Endpoints endpoints() {
      return endpoints;
    }

    @Override
    public void stop() {
      stopped++;
    }
  }

  private static final Endpoints ENDPOINTS = new Endpoints("127.0.0.1", 41000, 41001);

  @Test
  void startsFromTheBinaryStarterWhenOstrelBinIsNamed() {
    FakeStarter binary = new FakeStarter(new FakeRunning(ENDPOINTS));
    FakeStarter container = new FakeStarter((RunningNode) null);
    Starters starters = new Starters(binary, container);

    OstrelNode node = OstrelNode.start(Map.of("OSTREL_BIN", "/opt/ostrel"), starters, "0.1.0");

    assertEquals(new NodeSource.Binary("/opt/ostrel", "OSTREL_BIN=/opt/ostrel"), node.source());
    assertEquals(binary.seen, node.source());
  }

  @Test
  void startsFromTheContainerStarterWhenNoBinaryIsNamed() {
    FakeStarter binary = new FakeStarter((RunningNode) null);
    FakeStarter container = new FakeStarter(new FakeRunning(ENDPOINTS));
    Starters starters = new Starters(binary, container);

    OstrelNode node = OstrelNode.start(Map.of("OSTREL_IMAGE", "ostrel:dev"), starters, "0.1.0");

    assertEquals(new NodeSource.Image("ostrel:dev", "OSTREL_IMAGE=ostrel:dev"), node.source());
    assertEquals(container.seen, node.source());
  }

  @Test
  void aStarterThatRefusesFailsWithTheNodeStartErrorNamingTheSourceAndWhy() {
    NodeLaunchError refusal = new NodeLaunchError("it exited with status 3 before it was ready");
    Starters starters = new Starters(new FakeStarter(refusal), new FakeStarter(refusal));

    NodeStartError error =
        assertThrows(
            NodeStartError.class,
            () -> OstrelNode.start(Map.of("OSTREL_BIN", "/opt/ostrel"), starters, "0.1.0"));

    assertEquals(
        "the node could not be started from OSTREL_BIN=/opt/ostrel: it exited with status 3 before it was ready",
        error.getMessage());
  }

  @Test
  void theConfiguredClientIsForTheClientNamedAtTheDataEndpoint() {
    FakeRunning running = new FakeRunning(ENDPOINTS);
    Starters starters = new Starters(new FakeStarter(running), new FakeStarter(running));
    OstrelNode node = OstrelNode.start(Map.of("OSTREL_BIN", "/opt/ostrel"), starters, "0.1.0");

    Config config = node.config("billing");

    assertEquals("http://127.0.0.1:41000/", config.endpoint().text());
    assertEquals(
        new Credentials.ClientSecretCredentials(ClientId.parse("billing"), ClientSecret.of("dev")),
        config.credentials());
  }

  @Test
  void theDefaultClientIdIsDevAndConnectGivesAClient() {
    FakeRunning running = new FakeRunning(ENDPOINTS);
    Starters starters = new Starters(new FakeStarter(running), new FakeStarter(running));
    OstrelNode node = OstrelNode.start(Map.of("OSTREL_BIN", "/opt/ostrel"), starters, "0.1.0");

    assertEquals(
        new Credentials.ClientSecretCredentials(ClientId.parse("dev"), ClientSecret.of("dev")),
        node.config().credentials());
    try (Ostrel client = node.connect()) {
      assertNotNull(client);
    }
  }

  @Test
  void stoppingStopsTheRunningNodeAndStoppingAgainDoesNothing() {
    FakeRunning running = new FakeRunning(ENDPOINTS);
    Starters starters = new Starters(new FakeStarter(running), new FakeStarter(running));
    OstrelNode node = OstrelNode.start(Map.of("OSTREL_BIN", "/opt/ostrel"), starters, "0.1.0");

    node.stop();
    node.stop();

    assertEquals(1, running.stopped);
  }
}
