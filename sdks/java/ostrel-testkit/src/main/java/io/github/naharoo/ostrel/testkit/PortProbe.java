package io.github.naharoo.ostrel.testkit;

import java.io.IOException;
import java.net.InetSocketAddress;
import java.net.Socket;

/** Whether a port the host reaches a container by accepts a connection right now. */
@FunctionalInterface
interface PortProbe {
  /**
   * Tries one connection.
   *
   * @param host where the container's ports are published
   * @param port the published port
   * @return whether the connection was accepted
   */
  boolean accepts(String host, int port);

  /**
   * The probe that opens a TCP connection.
   *
   * @return the probe
   */
  static PortProbe real() {
    return (host, port) -> {
      try (Socket socket = new Socket()) {
        socket.connect(new InetSocketAddress(host, port), 500);
        return true;
      } catch (IOException refused) {
        return false;
      }
    };
  }
}
