package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.SessionServerFrame;
import java.util.Optional;

/** What the actor of a responder is told: everything that happens to it arrives as one of these. */
sealed interface Event {
  /**
   * What the node's stream of {@code session} delivered: a frame, or the end of the stream.
   *
   * @param session the Session the event belongs to, which a later Session does not take for its
   *     own
   * @param event the frame or the end
   */
  record Frame(Object session, StreamEvent<SessionServerFrame> event) implements Event {}

  /**
   * A timer came due.
   *
   * @param timer the timer
   * @param generation the setting of the timer that came due, which a timer set again outdates
   */
  record Due(Timer timer, long generation) implements Event {}

  /** The program asked the responder to shut down. */
  record ShutdownRequested() implements Event {}

  /** An attempt has something the responder must look at: an end, progress or an item. */
  record Wake() implements Event {}

  /**
   * The answer to a request for the client's current token.
   *
   * @param ticket the request it answers
   * @param token the token, if there is one
   */
  record TokenFetched(Object ticket, Optional<AccessToken> token) implements Event {}

  /**
   * The answer to the opening of a Session.
   *
   * @param ticket the opening it answers, which one that was given up is not taken for
   * @param link the Session, if it was opened
   * @param failed why it was not
   */
  record Opened(Object ticket, Optional<SessionLink> link, Optional<RpcFailed> failed)
      implements Event {}

  /**
   * The opening of a Session failed in a way no rpc status says, which ends the responder.
   *
   * @param ticket the opening
   * @param cause what it failed with
   */
  record Crashed(Object ticket, Throwable cause) implements Event {}
}
