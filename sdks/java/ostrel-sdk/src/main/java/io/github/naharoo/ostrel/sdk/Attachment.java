package io.github.naharoo.ostrel.sdk;

import com.google.protobuf.MessageLite;
import java.util.Optional;
import java.util.function.Consumer;

/**
 * A wait on a call that another stream or process started.
 *
 * @param <Res> the response message of the op
 */
public final class Attachment<Res extends MessageLite> {
  private final Started started;
  private final CallHandle.Resolver<Res> resolver;
  private final Consumer<ProgressReport> observer;
  private Completion completion;

  Attachment(
      Started started, CallHandle.Resolver<Res> resolver, Consumer<ProgressReport> observer) {
    this.started = started;
    this.resolver = resolver;
    this.observer = observer;
  }

  /**
   * Waits for the call to end. The result is the same however often it is asked.
   *
   * @return the response
   * @throws CallException if the call ended without a response, or was not one of this op
   */
  public synchronized Res result() {
    if (completion == null) {
      completion =
          switch (started) {
            case Started.Running running -> running.running().result(observer);
            case Started.Finished finished -> finished.completion();
          };
    }
    Optional<CallId> callId =
        started instanceof Started.Running running
            ? Optional.of(running.running().call().callId())
            : Optional.empty();
    return resolver.resolve(completion, callId);
  }
}
