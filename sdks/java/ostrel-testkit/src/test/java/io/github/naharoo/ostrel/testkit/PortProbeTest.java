package io.github.naharoo.ostrel.testkit;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.ServerSocket;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.Optional;
import java.util.function.Consumer;
import org.junit.jupiter.api.Test;

class PortProbeTest {
  /** A listener on a port of its own that hands every connection it accepts to `behaviour`. */
  private static final class Listener implements AutoCloseable {
    private final ServerSocket server;

    Listener(Consumer<Socket> behaviour) throws IOException {
      server = new ServerSocket(0);
      Thread acceptor =
          new Thread(() -> {
            while (!server.isClosed()) {
              try {
                Socket connection = server.accept();
                behaviour.accept(connection);
              } catch (IOException closed) {
                return;
              }
            }
          });
      acceptor.setDaemon(true);
      acceptor.start();
    }

    int port() {
      return server.getLocalPort();
    }

    @Override
    public void close() throws IOException {
      server.close();
    }
  }

  private static void readRequest(Socket connection) throws IOException {
    InputStream in = connection.getInputStream();
    byte[] seen = new byte[4];
    int read = 0;
    while (read < seen.length) {
      int n = in.read(seen, read, seen.length - read);
      if (n < 0) {
        return;
      }
      read += n;
    }
  }

  private static void answer(Socket connection, String raw) {
    try (connection) {
      readRequest(connection);
      OutputStream out = connection.getOutputStream();
      out.write(raw.getBytes(StandardCharsets.US_ASCII));
      out.flush();
    } catch (IOException gone) {
      // the probe has gone: nothing to answer
    }
  }

  @Test
  void aPortWhoseNodeAnswersWithAStatusLineIsReached() throws IOException {
    try (Listener node = new Listener(c -> answer(c, "HTTP/1.1 404 Not Found\r\n\r\n"))) {
      assertEquals(Optional.empty(), PortProbe.real().unanswered("127.0.0.1", node.port()));
    }
  }

  @Test
  void aPortThatAcceptsAConnectionAndClosesItWithoutAWordIsNotReached() throws IOException {
    try (Listener forwarderOnly = new Listener(c -> answer(c, ""))) {
      assertTrue(PortProbe.real().unanswered("127.0.0.1", forwarderOnly.port()).isPresent());
    }
  }

  @Test
  void aPortThatAnswersWithSomethingThatIsNotHttpIsNotReached() throws IOException {
    try (Listener other = new Listener(c -> answer(c, "SSH-2.0-OpenSSH\r\n"))) {
      assertEquals(
          Optional.of("answered with something that is not HTTP: SSH-2.0"),
          PortProbe.real().unanswered("127.0.0.1", other.port()));
    }
  }
}
