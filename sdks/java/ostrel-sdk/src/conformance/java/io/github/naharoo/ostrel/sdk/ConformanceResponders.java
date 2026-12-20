package io.github.naharoo.ostrel.sdk;

import io.acme.orders.AcmeOrdersV1Descriptor;
import java.nio.charset.StandardCharsets;
import java.time.Duration;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ExecutionException;

/**
 * The responders a scenario starts, the handlers they serve, what those handlers saw and the gates
 * they wait at.
 */
final class ConformanceResponders {
  /** A responder that was started, or the reason it could not be. */
  private record Serving(Responder responder, ServeException failed) {}

  private final Object monitor = new Object();
  private final List<Object> reports = new ArrayList<>();
  private final List<String> released = new ArrayList<>();
  private final Map<String, Serving> serving = new ConcurrentHashMap<>();

  void report(Map<String, Object> report) {
    synchronized (monitor) {
      reports.add(report);
      monitor.notifyAll();
    }
  }

  /** Opens the gate of that name, which stays open. */
  Object release(String gate) {
    synchronized (monitor) {
      released.add(gate);
      monitor.notifyAll();
    }
    return Map.of("released", true);
  }

  /** Waits until the gate was opened. */
  void passed(String gate) throws InterruptedException {
    synchronized (monitor) {
      while (!released.contains(gate)) {
        monitor.wait();
      }
    }
  }

  /** All the reports once at least {@code count} were made. */
  Object reports(int count) throws InterruptedException {
    synchronized (monitor) {
      while (reports.size() < count) {
        monitor.wait();
      }
      return Map.of("reports", List.copyOf(reports));
    }
  }

  Object serve(Ostrel client, Map<String, Object> command) throws ConformanceDriver.Refused {
    String name = ConformanceDriver.text(command, "as");
    Serve serve;
    try {
      serve = client.serve(handlers(ConformanceDriver.strings(command, "ops")));
      settings(serve, command);
      if (command.get("labels") instanceof Map<?, ?> labels) {
        for (Map.Entry<?, ?> label : labels.entrySet()) {
          serve.label(String.valueOf(label.getKey()), String.valueOf(label.getValue()));
        }
      }
      if (command.get("and") instanceof List<?> more) {
        for (Object registration : more) {
          if (!(registration instanceof Map<?, ?> declared)) {
            throw ConformanceDriver.refused("argument", "`and` is a list of objects");
          }
          @SuppressWarnings("unchecked")
          Map<String, Object> next = (Map<String, Object>) declared;
          serve.andServe(handlers(ConformanceDriver.strings(next, "ops")));
          settings(serve, next);
        }
      }
    } catch (HandlersException unbuilt) {
      throw ConformanceDriver.refused("handlers", unbuilt.getMessage());
    }
    Serving started;
    try {
      started = new Serving(serve.start(), null);
    } catch (ServeException failed) {
      started = new Serving(null, failed);
    }
    serving.put(name, started);
    return Map.of("serving", true);
  }

  private static void settings(Serve serve, Map<String, Object> command) {
    if (command.get("group") instanceof String group) {
      serve.group(group);
    }
    if (command.get("capacity") instanceof Number capacity) {
      serve.capacity(capacity.intValue());
    }
    if (command.get("drain_timeout_ms") instanceof Number millis) {
      serve.drainTimeout(Duration.ofMillis(millis.longValue()));
    }
  }

  private Handlers handlers(List<String> ops) {
    HandlerEntry[] entries =
        ops.stream()
            .map(op -> HandlerEntry.rawUnary(op, this::scripted))
            .toArray(HandlerEntry[]::new);
    return Handlers.forContract(
        AcmeOrdersV1Descriptor.CONTENT_HASH, AcmeOrdersV1Descriptor.descriptorSet(), entries);
  }

  private byte[] scripted(Ctx ctx, byte[] request) throws HandlerException {
    String text = new String(request, StandardCharsets.UTF_8);
    Map<String, Object> started = new LinkedHashMap<>();
    started.put("call_id", ctx.callId());
    started.put("attempt", Integer.toString(ctx.attempt()));
    started.put("request", text);
    report(Map.of("started", started));
    String[] parts = text.split(":", 3);
    if (parts.length >= 2 && parts[0].equals("gate")) {
      try {
        passed(parts[1]);
      } catch (InterruptedException interrupted) {
        Thread.currentThread().interrupt();
        throw HandlerException.cancelled();
      }
      return ("released:" + parts[1]).getBytes(StandardCharsets.UTF_8);
    }
    return request;
  }

  private Serving serving(Map<String, Object> command, String key)
      throws ConformanceDriver.Refused {
    Serving found = serving.get(ConformanceDriver.text(command, key));
    if (found == null) {
      throw ConformanceDriver.refused("argument", "no such responder");
    }
    return found;
  }

  private static ConformanceDriver.Refused ended(Throwable cause) {
    return ConformanceDriver.refused("serve", String.valueOf(cause.getMessage()));
  }

  private static void await(CompletableFuture<Void> future) throws ConformanceDriver.Refused {
    try {
      future.get();
    } catch (ExecutionException failed) {
      throw ended(failed.getCause());
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      throw ConformanceDriver.refused("serve", "interrupted");
    }
  }

  Object ready(Map<String, Object> command) throws ConformanceDriver.Refused {
    Serving serving = serving(command, "serve");
    if (serving.failed() != null) {
      throw ended(serving.failed());
    }
    await(serving.responder().ready());
    return Map.of("ready", true);
  }

  Object shutdown(Map<String, Object> command) throws ConformanceDriver.Refused {
    Serving serving = serving(command, "serve");
    if (serving.failed() != null) {
      throw ended(serving.failed());
    }
    serving.responder().shutdown();
    await(serving.responder().ended());
    return Map.of("ended", true);
  }

  Object served(Map<String, Object> command) throws ConformanceDriver.Refused {
    Serving serving = serving(command, "serve");
    if (serving.failed() != null) {
      throw ended(serving.failed());
    }
    await(serving.responder().ended());
    return Map.of("ended", true);
  }
}
