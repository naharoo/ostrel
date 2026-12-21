package io.github.naharoo.ostrel.testkit;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.Optional;

/**
 * Whether the node answers on a port the host reaches a container by. A connection that is accepted
 * proves only the host's forwarder, which accepts with nothing listening behind it, so a port is
 * reached when a request put to it is answered.
 */
@FunctionalInterface
interface PortProbe {
  /**
   * Puts one request to the port.
   *
   * @param host where the container's ports are published
   * @param port the published port
   * @return empty when the node answered, otherwise what was found instead
   */
  Optional<String> unanswered(String host, int port);

  /**
   * The probe that sends an HTTP request and takes a status line, of any status, as the answer.
   *
   * @return the probe
   */
  static PortProbe real() {
    return (host, port) -> {
      try (Socket socket = new Socket()) {
        socket.connect(new InetSocketAddress(host, port), 500);
        socket.setSoTimeout(500);
        OutputStream out = socket.getOutputStream();
        out.write(
            ("GET / HTTP/1.1\r\nHost: " + host + ":" + port + "\r\nConnection: close\r\n\r\n")
                .getBytes(StandardCharsets.US_ASCII));
        out.flush();
        return reading(socket.getInputStream());
      } catch (IOException failed) {
        return Optional.of(failed.getClass().getSimpleName() + ": " + failed.getMessage());
      }
    };
  }

  private static Optional<String> reading(InputStream in) throws IOException {
    byte[] seen = new byte[HTTP.length()];
    int read = 0;
    while (read < seen.length) {
      int n = in.read(seen, read, seen.length - read);
      if (n < 0) {
        return Optional.of(
            read == 0
                ? "the connection was closed without a reply"
                : "answered with something that is not HTTP: "
                    + new String(seen, 0, read, StandardCharsets.US_ASCII));
      }
      read += n;
    }
    String start = new String(seen, StandardCharsets.US_ASCII);
    return start.equals(HTTP)
        ? Optional.empty()
        : Optional.of("answered with something that is not HTTP: " + start);
  }

  /** What every HTTP/1 status line starts with. */
  String HTTP = "HTTP/1.";
}
