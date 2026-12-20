package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.InstanceLabels.Label;
import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CompletionException;

/**
 * A responder that is built and not yet running: the handlers it serves, and the settings that can
 * only narrow what a node sends it. Nothing is sent before {@link #start}.
 *
 * <p>A responder of several contracts declares one registration per contract with {@link
 * #andServe}; one Session carries them. Each setting below narrows the registration declared last.
 */
public final class Serve {
  private final Gateway gateway;
  private final List<Draft> drafts = new ArrayList<>();
  private final List<Handlers> handlers = new ArrayList<>();
  private final List<Label> responderLabels = new ArrayList<>();

  Serve(Gateway gateway, Handlers first) {
    this.gateway = gateway;
    andServe(first);
  }

  /**
   * Declares one more registration, of the handlers of another contract, which the settings that
   * follow narrow instead of the one before. It needs a group and a capacity of its own.
   *
   * @param more the handlers
   * @return this
   */
  public Serve andServe(Handlers more) {
    handlers.add(more);
    drafts.add(new Draft());
    return this;
  }

  private Draft draft() {
    return drafts.get(drafts.size() - 1);
  }

  /**
   * The group the responder serves in.
   *
   * @param group the group
   * @return this
   */
  public Serve group(String group) {
    draft().group = group;
    return this;
  }

  /**
   * Serves only these ops of the handlers, instead of all of them.
   *
   * @param ops the ops, as {@code package.Service/Method}
   * @return this
   */
  public Serve only(String... ops) {
    draft().only = List.of(ops);
    return this;
  }

  /**
   * How many invocations the responder takes on at once.
   *
   * @param capacity the capacity
   * @return this
   */
  public Serve capacity(int capacity) {
    draft().capacity = capacity;
    return this;
  }

  /**
   * How long a responder that shuts down waits for its handlers before it stops them.
   *
   * @param timeout the drain timeout
   * @return this
   */
  public Serve drainTimeout(Duration timeout) {
    draft().drainTimeout = timeout;
    return this;
  }

  /**
   * One label the registration declared last carries, such as its {@code zone}.
   *
   * @param name the name
   * @param value the value
   * @return this
   */
  public Serve label(String name, String value) {
    draft().labels.add(new Label(name, value));
    return this;
  }

  /**
   * One label every registration of the responder carries; a registration that declares the same
   * name itself keeps its own value.
   *
   * @param name the name
   * @param value the value
   * @return this
   */
  public Serve responderLabel(String name, String value) {
    responderLabels.add(new Label(name, value));
    return this;
  }

  /**
   * Starts the responder on a thread of its own and returns at once.
   *
   * @return the running responder
   * @throws ServeException if a registration was declared wrongly, before anything is sent
   */
  public Responder start() {
    Registrations registrations = registrations();
    CompletableFuture<Void> ready = new CompletableFuture<>();
    CompletableFuture<Void> ended = new CompletableFuture<>();
    Time time = gateway.time();
    Mailbox mailbox = new Mailbox();
    Shutdown shutdown = new Shutdown(time, mailbox, registrations.longestDrainTimeout());
    Engine engine =
        new Engine(
            time,
            mailbox,
            gateway::currentToken,
            registrations,
            new Attempts(time, () -> mailbox.post(new Event.Wake())),
            ready);
    Drive drive = new Drive(gateway, engine, mailbox, shutdown);
    Thread.ofVirtual()
        .name("ostrel-responder")
        .start(() -> {
          try {
            drive.run().ifPresentOrElse(ended::completeExceptionally, () -> ended.complete(null));
          } catch (RuntimeException | Error unexpected) {
            ready.completeExceptionally(unexpected);
            ended.completeExceptionally(unexpected);
          }
        });
    return new Responder(ready, ended, shutdown);
  }

  /**
   * Serves until a failure no other node would answer differently ends the responder, or until the
   * calling thread is interrupted, which drains it.
   *
   * @throws ServeException if the responder ended with an error
   */
  public void run() {
    Responder responder = start();
    boolean interrupted = false;
    try {
      responder.ended().get();
    } catch (InterruptedException interruption) {
      interrupted = true;
      responder.shutdown();
    } catch (java.util.concurrent.ExecutionException failed) {
      throw rethrown(failed.getCause());
    }
    if (interrupted) {
      try {
        responder.ended().join();
      } catch (CompletionException failed) {
        throw rethrown(failed.getCause());
      } finally {
        Thread.currentThread().interrupt();
      }
    }
  }

  private static RuntimeException rethrown(Throwable cause) {
    if (cause instanceof RuntimeException runtime) {
      return runtime;
    }
    if (cause instanceof Error error) {
      throw error;
    }
    return new IllegalStateException(cause);
  }

  Registrations registrations() {
    List<Registrations.Declared> all = new ArrayList<>();
    for (int index = 0; index < drafts.size(); index++) {
      Draft draft = drafts.get(index).copy();
      draft.labels = withResponderLabels(draft.labels);
      all.add(new Registrations.Declared(draft, handlers.get(index)));
    }
    try {
      return Registrations.of(all);
    } catch (RegistrationException wrong) {
      throw ServeException.registration(wrong);
    }
  }

  /**
   * The labels of one registration: those of the responder it does not name itself, then its own.
   */
  private List<Label> withResponderLabels(List<Label> own) {
    List<Label> labels = new ArrayList<>();
    for (Label label : responderLabels) {
      if (own.stream().noneMatch(declared -> declared.name().equals(label.name()))) {
        labels.add(label);
      }
    }
    labels.addAll(own);
    return labels;
  }
}
