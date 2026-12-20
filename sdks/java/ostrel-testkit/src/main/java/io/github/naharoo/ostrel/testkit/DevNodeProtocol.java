package io.github.naharoo.ostrel.testkit;

import java.util.List;
import java.util.Optional;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * What a dev node says and takes: the config a binary runs on, its log lines and the ports its
 * container publishes.
 */
final class DevNodeProtocol {
  static final int CONTAINER_DATA_PORT = 7700;
  static final int CONTAINER_CONTROL_PORT = 7790;

  private static final String DATA_LISTENER = "dev";
  private static final String READY_MESSAGE = "this node is ready";
  private static final String BOUND_MESSAGE = "this node bound a port";
  private static final Pattern PORT_OF_ADDRESS = Pattern.compile(":(\\d+)$");

  private DevNodeProtocol() {}

  /**
   * The config of a dev node whose ports are all left to it: each is bound on loopback at port
   * zero.
   */
  static String binaryConfig() {
    return """
    cluster:
      name: dev
    backend:
      kind: memory
    listeners:
      - name: %s
        kind: grpc
        bind: 127.0.0.1:0
    control:
      bind: 127.0.0.1:0
    ops:
      bind: 127.0.0.1:0
    """
        .formatted(DATA_LISTENER);
  }

  /**
   * The `docker`/Testcontainers command that runs the dev node of an image on both its published
   * ports.
   */
  static List<String> containerCommand() {
    return List.of(
        "dev",
        "--data-bind",
        "0.0.0.0:" + CONTAINER_DATA_PORT,
        "--control-bind",
        "0.0.0.0:" + CONTAINER_CONTROL_PORT);
  }

  /**
   * The log line a node is waited on for, once it has bound every port and every condition of its
   * readiness holds.
   */
  static String readyMessage() {
    return READY_MESSAGE;
  }

  /** Whether `line` is the node saying it is ready. */
  static boolean isReady(String line) {
    return READY_MESSAGE.equals(field(line, "msg"));
  }

  /**
   * The ports a node said it bound, once it has said both the control port and the data listener;
   * not before.
   */
  static Optional<BoundPorts> boundPorts(List<String> lines) {
    Integer data = null;
    Integer control = null;
    for (String line : lines) {
      if (!BOUND_MESSAGE.equals(field(line, "msg"))) {
        continue;
      }
      String port = field(line, "port");
      String address = field(line, "address");
      if (port == null || address == null) {
        continue;
      }
      Matcher matched = PORT_OF_ADDRESS.matcher(address);
      if (!matched.find()) {
        continue;
      }
      int number = Integer.parseInt(matched.group(1));
      if ("control".equals(port)) {
        control = number;
      } else if ("listener".equals(port) && DATA_LISTENER.equals(field(line, "listener"))) {
        data = number;
      }
    }
    return data == null || control == null
        ? Optional.empty()
        : Optional.of(new BoundPorts(data, control));
  }

  private static String field(String line, String name) {
    Matcher matched = Pattern.compile("\"" + name + "\"\\s*:\\s*\"([^\"]*)\"").matcher(line);
    return matched.find() ? matched.group(1) : null;
  }

  /**
   * The ports a dev node chose for the data listener `dev` and for its control port.
   *
   * @param data the data listener's port
   * @param control the control port
   */
  record BoundPorts(int data, int control) {}
}
