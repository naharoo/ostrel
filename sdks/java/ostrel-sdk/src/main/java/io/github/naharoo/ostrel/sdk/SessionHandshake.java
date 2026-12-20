package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.Hello;
import io.github.naharoo.ostrel.sdk.wire.Resume;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import java.util.Optional;

/** The first frame a responder writes to a Session. */
final class SessionHandshake {
  private static final String PROTOCOL = "ostrel.gateway.v1";

  private SessionHandshake() {}

  /**
   * The {@code Hello} of a Session: the name and version the {@code ostrel-sdk} metadata of the rpc
   * carries as one value, and the capabilities its {@code ostrel-capabilities} metadata lists.
   */
  static SessionClientFrame hello(Optional<Resume> resume) {
    Hello.Builder hello =
        Hello.newBuilder()
            .setSdk(SdkName.VALUE)
            .setSdkVersion(Runtime.version())
            .setProtocol(PROTOCOL)
            .addAllCapabilities(Capabilities.RESPONDER);
    resume.ifPresent(hello::setResume);
    return SessionClientFrame.newBuilder().setHello(hello).build();
  }
}
