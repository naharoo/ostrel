package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.AttachHeader;
import io.github.naharoo.ostrel.sdk.wire.CallHeader;
import io.github.naharoo.ostrel.sdk.wire.CallStatus;
import io.github.naharoo.ostrel.sdk.wire.CancelRequest;
import io.github.naharoo.ostrel.sdk.wire.GetCallRequest;
import io.github.naharoo.ostrel.sdk.wire.SessionClientFrame;
import java.util.Optional;

/** What a caller does on one gateway listener; the runtime binds each to a connection. */
interface Rpcs {
  /** Opens the {@code Invoke} stream of a call with its header, on the connection {@code link}. */
  Asking<Conversation> invoke(CallHeader header, AccessToken token, Following following, Link link);

  /**
   * Opens the {@code Invoke} stream of a streaming call with its header, on the shared connection.
   * The stream is written to as well as read.
   */
  Asking<Conversation> invokeStreaming(CallHeader header, AccessToken token);

  /** Opens an {@code Attach} stream on the call the header names. */
  Asking<Conversation> attach(AttachHeader header, AccessToken token, Following following);

  /**
   * Opens the {@code Session} of a responder with its {@code Hello}.
   *
   * @param hello the first frame, which every Session starts with
   * @param token what the responder authenticates with
   * @return the stream, once the node answered the rpc
   */
  Asking<? extends SessionLink> session(SessionClientFrame hello, AccessToken token);

  /** Asks that the call the request selects stop. */
  Asking<CallStatus> cancel(CancelRequest request, AccessToken token);

  /** Reads where the call the request names stands. */
  Asking<CallStatus> callStatus(GetCallRequest request, AccessToken token);

  /** Gives the shared connection up if it is the one that failed. */
  void abandon(Optional<Generation> failed);
}
