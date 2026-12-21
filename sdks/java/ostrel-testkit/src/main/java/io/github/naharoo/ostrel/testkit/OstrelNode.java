package io.github.naharoo.ostrel.testkit;

import io.github.naharoo.ostrel.sdk.ClientId;
import io.github.naharoo.ostrel.sdk.ClientSecret;
import io.github.naharoo.ostrel.sdk.Config;
import io.github.naharoo.ostrel.sdk.Credentials.ClientSecretCredentials;
import io.github.naharoo.ostrel.sdk.Endpoint;
import io.github.naharoo.ostrel.sdk.Ostrel;
import io.github.naharoo.ostrel.sdk.Runtime;
import java.util.Map;
import java.util.concurrent.atomic.AtomicBoolean;

/** A dev node a test started, which it stops: the test kit of the Java SDK. */
public final class OstrelNode implements AutoCloseable {
  private static final String DEFAULT_CLIENT_ID = "dev";
  private static final String DEFAULT_SECRET = "dev";

  private final NodeSource source;
  private final RunningNode running;
  private final AtomicBoolean stopped = new AtomicBoolean();

  private OstrelNode(NodeSource source, RunningNode running) {
    this.source = source;
    this.running = running;
  }

  /**
   * Starts a dev node from `OSTREL_BIN`, `OSTREL_IMAGE` or the released image of this runtime.
   *
   * @return the node
   * @throws NodeStartError if it could not be started
   */
  public static OstrelNode start() {
    return start(System.getenv(), Starters.real(), Runtime.version());
  }

  /**
   * As {@link #start()}, taking `OSTREL_BIN` and `OSTREL_IMAGE` from `environment` instead of this
   * process's own.
   *
   * @param environment where `OSTREL_BIN` and `OSTREL_IMAGE` are read from
   * @return the node
   * @throws NodeStartError if it could not be started
   */
  public static OstrelNode start(Map<String, String> environment) {
    return start(environment, Starters.real(), Runtime.version());
  }

  static OstrelNode start(Map<String, String> environment, Starters starters, String version) {
    NodeSource source = NodeSources.resolve(environment, version);
    NodeStarter starter =
        source instanceof NodeSource.Binary ? starters.binary() : starters.container();
    try {
      return new OstrelNode(source, starter.start(source));
    } catch (NodeLaunchError failure) {
      throw new NodeStartError(source, failure);
    }
  }

  /**
   * Where this node was taken from.
   *
   * @return the source
   */
  public NodeSource source() {
    return source;
  }

  /**
   * The configuration of a client or a Responder that reaches this node as the client `dev`.
   *
   * @return the configuration
   */
  public Config config() {
    return config(DEFAULT_CLIENT_ID);
  }

  /**
   * The configuration of a client or a Responder that reaches this node as `clientId`; a dev node
   * takes any id, with any secret.
   *
   * @param clientId the client
   * @return the configuration
   */
  public Config config(String clientId) {
    Endpoints endpoints = running.endpoints();
    Endpoint endpoint =
        Endpoint.parse("http://" + authority(endpoints.host(), endpoints.dataPort()));
    return Config.of(
        endpoint,
        new ClientSecretCredentials(ClientId.parse(clientId), ClientSecret.of(DEFAULT_SECRET)));
  }

  /**
   * A client connected to this node, as the client `dev`.
   *
   * @return the client
   */
  public Ostrel connect() {
    return connect(DEFAULT_CLIENT_ID);
  }

  /**
   * A client connected to this node, as `clientId`; a dev node takes any id, with any secret.
   *
   * @param clientId the client
   * @return the client
   */
  public Ostrel connect(String clientId) {
    return Ostrel.connect(config(clientId));
  }

  /**
   * Pushes `contract` through the control port of this node, as `ostrel contract push` does.
   *
   * @param contract the contract
   * @throws ContractRefused if the node refuses it
   * @throws ControlPortUnreachableError if the control port cannot be reached
   */
  public void push(Contract contract) {
    Endpoints endpoints = running.endpoints();
    new ControlPort("http://" + authority(endpoints.host(), endpoints.controlPort()))
        .push(contract);
  }

  /** Stops this node; stopping it again does nothing. */
  public void stop() {
    if (stopped.compareAndSet(false, true)) {
      running.stop();
    }
  }

  @Override
  public void close() {
    stop();
  }

  private static String authority(String host, int port) {
    return (host.contains(":") ? "[" + host + "]" : host) + ":" + port;
  }
}
