package io.github.naharoo.ostrel.sdk;

import io.github.naharoo.ostrel.sdk.wire.TraceContext;
import io.opentelemetry.context.Context;
import io.opentelemetry.context.Scope;
import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.PrintStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.Duration;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.concurrent.ConcurrentHashMap;
import java.util.regex.Pattern;

/**
 * The driver of the Java SDK for the protocol conformance harness: it speaks the line protocol and
 * does with the SDK what the scenarios tell it to, on a clock it moves by hand.
 */
public final class ConformanceDriver {
  private static final Pattern OP =
      Pattern.compile("[A-Za-z_][A-Za-z0-9_.]*/[A-Za-z_][A-Za-z0-9_]*");

  /** A command that ends in an error the scenario may expect. */
  static final class Refused extends RuntimeException {
    private static final long serialVersionUID = 1L;

    final transient Object body;

    Refused(Object body) {
      super(null, null, false, false);
      this.body = body;
    }
  }

  private final PrintStream out;
  private final ConformanceClock clock = new ConformanceClock();
  private final ConformanceResponders responders = new ConformanceResponders();
  private final ConformanceDeprecations deprecations = ConformanceDeprecations.installed();
  private final Map<String, RunningCall> handles = new ConcurrentHashMap<>();
  private final Map<String, StreamingCall> streams = new ConcurrentHashMap<>();
  private final Map<String, BroadcastCall> broadcasts = new ConcurrentHashMap<>();
  private volatile double draw;
  private volatile Ostrel client;
  private volatile Path assertionFile;

  private ConformanceDriver(PrintStream out) {
    this.out = out;
  }

  /**
   * Runs the driver on standard input and output.
   *
   * @param arguments none
   * @throws IOException if standard input fails
   */
  public static void main(String[] arguments) throws IOException {
    PrintStream stdout = new PrintStream(System.out, true, StandardCharsets.UTF_8);
    System.setOut(System.err);
    new ConformanceDriver(stdout).serve();
  }

  private static final Duration FIRST_WAIT_BOUND = Duration.ofSeconds(10);

  private void serve() throws IOException {
    say(Map.of("ready", true, "sdk", SdkIdentity.header()));
    BufferedReader input =
        new BufferedReader(new InputStreamReader(System.in, StandardCharsets.UTF_8));
    String line;
    while ((line = input.readLine()) != null) {
      Map<String, Object> command = Json.parseObject(line);
      Object id = command.get("id");
      String name = String.valueOf(command.get("cmd"));
      if (name.equals("quit")) {
        if (assertionFile != null) {
          Files.deleteIfExists(assertionFile);
        }
        Map<String, Object> done = new LinkedHashMap<>();
        done.put("id", id);
        done.put("ok", null);
        say(done);
        return;
      }
      FirstWait.start(() -> answer(id, name, command), FIRST_WAIT_BOUND);
    }
  }

  private void answer(Object id, String name, Map<String, Object> command) {
    Map<String, Object> line = new LinkedHashMap<>();
    line.put("id", id);
    try {
      line.put("ok", run(name, command));
    } catch (Refused refused) {
      line.put("err", refused.body);
    } catch (RuntimeException | Error unexpected) {
      line.put("err", problem("argument", unexpected.toString()));
    } catch (InterruptedException interrupted) {
      Thread.currentThread().interrupt();
      line.put("err", problem("argument", "interrupted"));
    }
    say(line);
  }

  private synchronized void say(Object line) {
    out.println(Lines.render(line));
  }

  static Map<String, Object> problem(String kind, String message) {
    Map<String, Object> body = new LinkedHashMap<>();
    body.put("kind", kind);
    body.put("message", message);
    return body;
  }

  static Refused refused(String kind, String message) {
    return new Refused(problem(kind, message));
  }

  /** Runs the command in the trace context it names, as an application that is traced would. */
  @SuppressWarnings("try")
  private Object run(String name, Map<String, Object> command)
      throws Refused, InterruptedException {
    Optional<String> unknown = ConformanceVocabulary.unknownArgument(name, command);
    if (unknown.isPresent()) {
      throw refused("argument", unknown.get());
    }
    try (Scope inTrace = callerContext(command).makeCurrent()) {
      return dispatch(name, command);
    }
  }

  private Context callerContext(Map<String, Object> command) throws Refused {
    if (!command.containsKey("trace")) {
      return Context.root();
    }
    if (!(command.get("trace") instanceof Map<?, ?> trace)) {
      throw refused("argument", "`trace` is an object");
    }
    TraceContext.Builder wire = TraceContext.newBuilder();
    if (trace.get("traceparent") instanceof String traceparent) {
      wire.setTraceparent(traceparent);
    }
    if (trace.get("tracestate") instanceof String tracestate) {
      wire.setTracestate(tracestate);
    }
    if (trace.get("baggage") instanceof String baggage) {
      wire.setBaggage(baggage);
    }
    return Propagation.global().received(HandlerTrace.of(wire.build()));
  }

  private Object dispatch(String name, Map<String, Object> command)
      throws Refused, InterruptedException {
    return switch (name) {
      case "connect" -> connect(command);
      case "advance" -> {
        clock.advance(
            Duration.ofMillis(
                number(command, "ms").orElseThrow(() -> refused("argument", "`ms` is required"))));
        yield Map.of("now_ms", clock.elapsedMillis());
      }
      case "asleep" -> {
        settle(clock, command);
        String wait = text(command, "wait");
        yield Map.of("asleep", clock.asleep(wait), "ended", clock.ended(wait));
      }
      case "waits" -> clock.waits();
      case "jitter" -> {
        Object drawn = command.get("draw");
        if (!(drawn instanceof Number fraction)
            || fraction.doubleValue() < 0
            || fraction.doubleValue() >= 1) {
          throw refused("argument", "`draw` is a number in [0, 1)");
        }
        draw = fraction.doubleValue();
        yield Map.of("draw", draw);
      }
      case "serve" -> responders.serve(client(), command);
      case "ready" -> responders.ready(command);
      case "shutdown" -> responders.shutdown(command);
      case "served" -> responders.served(command);
      case "warned" -> Map.of("deprecated", deprecations.count());
      case "release" -> responders.release(text(command, "gate"));
      case "reports" -> responders.reports(number(command, "count").orElse(1L).intValue());
      case "call" -> call(command);
      case "start" ->
          started(client().calls().start(request(command), Following.RESULT), command, false);
      case "attach" -> attach(command);
      case "result" -> result(command);
      case "cancel" -> cancel(command);
      case "detach" -> {
        handle(command, true).detach();
        yield Map.of("detached", true);
      }
      case "cancel_call" ->
          snapshot(() -> client().calls().cancel(callId(command), reason(command)));
      case "cancel_by_key" ->
          snapshot(() ->
              client()
                  .calls()
                  .cancelByKey(op(text(command, "op")), text(command, "key"), reason(command)));
      case "status" ->
          snapshot(() ->
              client()
                  .calls()
                  .status(callId(command), Boolean.TRUE.equals(command.get("with_result"))));
      case "open_stream" -> openStream(command);
      case "send_item" -> sendItem(command);
      case "close_sender" -> {
        try {
          stream(command, false).halfClose();
        } catch (SendException closed) {
          throw refused("send", closed.getMessage());
        }
        yield Map.of("closed", true);
      }
      case "drop_sender" -> {
        stream(command, false).abandon();
        yield Map.of("dropped", true);
      }
      case "next_item" -> nextItem(command);
      case "stream_response" -> Map.of("completion", completion(stream(command, true).response()));
      case "cancel_stream" -> {
        StreamingCall stream = stream(command, false);
        yield snapshot(() -> stream.cancel(reason(command)));
      }
      case "start_broadcast" -> startBroadcast(command);
      case "attach_broadcast" -> attachBroadcast(command);
      case "next_branch" -> nextBranch(command);
      case "collect_broadcast" -> collectBroadcast(command);
      default -> throw refused("unknown_command", name);
    };
  }

  private StreamingCall stream(Map<String, Object> command, boolean consume) throws Refused {
    String name = text(command, "stream");
    StreamingCall stream = consume ? streams.remove(name) : streams.get(name);
    if (stream == null) {
      throw refused("argument", "no such stream");
    }
    return stream;
  }

  private Object openStream(Map<String, Object> command) throws Refused {
    StreamingCall.Pattern pattern =
        switch (text(command, "pattern")) {
          case "request_stream" -> StreamingCall.Pattern.REQUEST_STREAM;
          case "stream_request" -> StreamingCall.Pattern.STREAM_REQUEST;
          case "channel" -> StreamingCall.Pattern.CHANNEL;
          default ->
              throw refused("argument", "pattern: `" + command.get("pattern") + "` is no pattern");
        };
    return switch (client().calls().openStreaming(request(command))) {
      case Either.Left<StreamingCall.Opened, Failure> opened -> {
        StreamingCall stream = StreamingCall.start(opened.value(), pattern);
        streams.put(text(command, "stream"), stream);
        Map<String, Object> body = new LinkedHashMap<>();
        body.put("call_id", stream.callId().value());
        yield Map.of("opened", body);
      }
      case Either.Right<StreamingCall.Opened, Failure> failed ->
          throw new Refused(failure(failed.value()));
    };
  }

  private Object sendItem(Map<String, Object> command) throws Refused {
    StreamingCall stream = stream(command, false);
    try {
      stream.send(com.google.protobuf.ByteString.copyFromUtf8(text(command, "item")));
    } catch (SendException unsent) {
      throw refused("send", unsent.getMessage());
    }
    return Map.of("sent", true);
  }

  private Object nextItem(Map<String, Object> command) throws Refused {
    Map<String, Object> body = new LinkedHashMap<>();
    switch (stream(command, false).next()) {
      case StreamingCall.Taken.Item item -> body.put("item", item.payload().toStringUtf8());
      case StreamingCall.Taken.End end -> body.put("ended", null);
      case StreamingCall.Taken.Failed failed -> body.put("ended", completion(failed.completion()));
    }
    return body;
  }

  private Object startBroadcast(Map<String, Object> command) throws Refused {
    return broadcastStarted(client().calls().start(request(command), Following.BRANCHES), command);
  }

  private Object attachBroadcast(Map<String, Object> command) throws Refused {
    return broadcastStarted(
        client()
            .calls()
            .attach(callId(command), Optional.empty(), Optional.empty(), Following.BRANCHES),
        command);
  }

  private Object broadcastStarted(Started started, Map<String, Object> command) throws Refused {
    if (started instanceof Started.Finished finished
        && finished.completion() instanceof Completion.Failed failed
        && finished.received().isEmpty()
        && finished.listed().isEmpty()) {
      throw new Refused(failure(failed.failure()));
    }
    BroadcastCall call = BroadcastCall.of(started);
    broadcasts.put(text(command, "handle"), call);
    Map<String, Object> body = new LinkedHashMap<>();
    body.put("call_id", call.callId().map(CallId::value).orElse(null));
    return Map.of("started", body);
  }

  private BroadcastCall broadcast(Map<String, Object> command, boolean consume) throws Refused {
    String name = text(command, "handle");
    BroadcastCall call = consume ? broadcasts.remove(name) : broadcasts.get(name);
    if (call == null) {
      throw refused("argument", "no such handle");
    }
    return call;
  }

  private static Map<String, Object> branch(BranchEnd branch) {
    Map<String, Object> body = new LinkedHashMap<>();
    body.put("group", branch.group());
    body.put("completion", completion(branch.completion()));
    return body;
  }

  private Object nextBranch(Map<String, Object> command) throws Refused {
    Map<String, Object> body = new LinkedHashMap<>();
    body.put(
        "branch",
        broadcast(command, false)
            .nextBranch(report -> {})
            .map(ConformanceDriver::branch)
            .orElse(null));
    return body;
  }

  private Object collectBroadcast(Map<String, Object> command) throws Refused {
    BroadcastCall call = broadcast(command, true);
    BroadcastEnd end = call.collect(report -> {});
    call.close();
    Map<String, Object> body = new LinkedHashMap<>();
    body.put("outcome", completion(end.outcome()));
    body.put("branches", end.branches().stream().map(ConformanceDriver::branch).toList());
    return Map.of("collected", body);
  }

  private Ostrel client() throws Refused {
    Ostrel connected = client;
    if (connected == null) {
      throw refused("not_connected", "no `connect` command ran");
    }
    return connected;
  }

  private Object connect(Map<String, Object> command) throws Refused {
    Config config;
    try {
      if (command.get("assertion") instanceof String assertion) {
        assertionFile = Files.createTempFile("ostrel-conformance", ".jwt");
        Files.writeString(assertionFile, assertion);
        Endpoint endpoint = Endpoint.parse(System.getenv("OSTREL_ENDPOINT"));
        Endpoint tokens = Endpoint.parse(System.getenv("OSTREL_TOKEN_ENDPOINT"));
        Optional<ClientId> clientId =
            Optional.ofNullable((String) command.get("client_id")).map(ClientId::parse);
        config =
            new Config(
                endpoint,
                tokens,
                new Credentials.Federation(assertionFile, clientId),
                Optional.empty(),
                Bounds.defaults());
      } else {
        config = Config.fromEnvironment();
      }
    } catch (IOException | RuntimeException failed) {
      throw refused("config", failed.toString());
    }
    Ostrel connected =
        Ostrel.connect(config, clock.time(), Backoff.drawnBy(window -> scaled(window, draw)));
    try {
      connected.holdToken();
    } catch (RpcFailed failed) {
      throw refused("connect", failed.getMessage());
    }
    client = connected;
    return Map.of("connected", true);
  }

  private static Duration scaled(Duration window, double fraction) {
    return Duration.ofNanos((long) (window.toNanos() * fraction));
  }

  private Object call(Map<String, Object> command) throws Refused {
    Started started = client().calls().start(request(command), Following.RESULT);
    Completion completion =
        switch (started) {
          case Started.Running running -> running.running().result(report -> {});
          case Started.Finished finished -> finished.completion();
        };
    return Map.of("completion", completion(completion));
  }

  private Object attach(Map<String, Object> command) throws Refused {
    CallId callId = callId(command);
    Optional<Duration> timeout = timeout(command);
    Started started =
        client()
            .calls()
            .attach(
                callId,
                Optional.ofNullable((String) command.get("expecting")),
                timeout,
                Following.RESULT);
    return started(started, command, true);
  }

  private Object started(Started started, Map<String, Object> command, boolean attached)
      throws Refused {
    return switch (started) {
      case Started.Running running -> {
        handles.put(text(command, "handle"), running.running());
        Map<String, Object> body = new LinkedHashMap<>();
        body.put("call_id", running.running().call().callId().value());
        body.put("attached", attached);
        body.put("deprecated", running.running().call().deprecated());
        yield Map.of("started", body);
      }
      case Started.Finished finished -> {
        if (!attached && finished.completion() instanceof Completion.Failed failed) {
          throw new Refused(failure(failed.failure()));
        }
        yield Map.of("ended", completion(finished.completion()));
      }
    };
  }

  private Object result(Map<String, Object> command) throws Refused {
    RunningCall running = handle(command, true);
    List<Object> progress = new ArrayList<>();
    Completion completion =
        running.result(report -> {
          Map<String, Object> entry = new LinkedHashMap<>();
          entry.put("percent", report.percent().orElse(null));
          entry.put("message", report.message());
          progress.add(entry);
        });
    Map<String, Object> body = new LinkedHashMap<>();
    body.put("completion", completion(completion));
    if (Boolean.TRUE.equals(command.get("progress"))) {
      body.put("progress", progress);
    }
    return body;
  }

  private Object cancel(Map<String, Object> command) throws Refused {
    RunningCall running = handle(command, false);
    return snapshot(() -> running.cancel(reason(command)));
  }

  private interface Asked {
    CallSnapshot ask() throws RpcFailed;
  }

  private Object snapshot(Asked asked) throws Refused {
    try {
      CallSnapshot snapshot = asked.ask();
      Map<String, Object> body = new LinkedHashMap<>();
      body.put("call_id", snapshot.callId().value());
      body.put("op", snapshot.op());
      body.put("state", snapshot.state().name());
      body.put("cancel_requested", snapshot.cancelRequested());
      body.put("completion", snapshot.completion().map(ConformanceDriver::completion).orElse(null));
      return Map.of("snapshot", body);
    } catch (IllegalArgumentException refusedArgument) {
      throw refused("argument", refusedArgument.getMessage());
    } catch (RpcFailed failed) {
      throw refused("rpc", failed.getMessage());
    }
  }

  private RunningCall handle(Map<String, Object> command, boolean consume) throws Refused {
    String name = text(command, "handle");
    RunningCall running = consume ? handles.remove(name) : handles.get(name);
    if (running == null) {
      throw refused("argument", "no such handle");
    }
    return running;
  }

  private static Optional<Long> number(Map<String, Object> command, String name) {
    return command.get(name) instanceof Number value
        ? Optional.of(value.longValue())
        : Optional.empty();
  }

  /** Answers the {@code asleep} command: waits as its arguments say. */
  static void settle(ConformanceClock clock, Map<String, Object> command)
      throws Refused, InterruptedException {
    String wait = text(command, "wait");
    if (command.containsKey("count") && command.containsKey("began")) {
      throw refused("argument", "`count` and `began` are alternatives");
    }
    if (command.containsKey("began")) {
      if (!(command.get("began") instanceof Number began) || began.longValue() < 1) {
        throw refused("argument", "`began` is a positive whole number");
      }
      clock.begun(wait, began.intValue());
    } else {
      clock.settled(wait, number(command, "count").orElse(1L).intValue());
    }
  }

  static String text(Map<String, Object> command, String name) throws Refused {
    if (command.get(name) instanceof String value) {
      return value;
    }
    throw refused("argument", "`" + name + "` is a required string");
  }

  static List<String> strings(Map<String, Object> command, String name) throws Refused {
    if (command.get(name) instanceof List<?> items) {
      List<String> texts = new ArrayList<>();
      for (Object item : items) {
        if (!(item instanceof String text)) {
          throw refused("argument", "`" + name + "` is a list of text");
        }
        texts.add(text);
      }
      return texts;
    }
    throw refused("argument", "`" + name + "` is a required list");
  }

  private static String op(String name) throws Refused {
    if (!OP.matcher(name).matches()) {
      throw refused("argument", "op: `" + name + "` is not package.Service/Method");
    }
    return name;
  }

  private static CallId callId(Map<String, Object> command) throws Refused {
    try {
      return CallId.parse(text(command, "call_id"));
    } catch (IllegalArgumentException notACallId) {
      throw refused("argument", "call_id: " + notACallId.getMessage());
    }
  }

  private static String reason(Map<String, Object> command) {
    return command.get("reason") instanceof String reason ? reason : "";
  }

  private static Optional<Duration> timeout(Map<String, Object> command) throws Refused {
    Optional<Long> millis = number(command, "timeout_ms");
    if (millis.isPresent() && millis.get() <= 0) {
      throw refused("argument", "timeout_ms: a timeout must be above nothing");
    }
    return millis.map(Duration::ofMillis);
  }

  private static CallRequest request(Map<String, Object> command) throws Refused {
    String op = op(text(command, "op"));
    byte[] payload =
        (command.get("first_item") instanceof String first
                ? first
                : command.get("payload") instanceof String text ? text : "")
            .getBytes(StandardCharsets.UTF_8);
    CallOptions options;
    try {
      CallOptions.Builder builder = CallOptions.builder();
      timeout(command).ifPresent(builder::timeout);
      if (command.get("key") instanceof String key) {
        builder.idempotencyKey(key);
      }
      if (command.get("user_token") instanceof String user) {
        builder.onBehalfOf(user);
      }
      if (command.get("target_group") instanceof String group) {
        builder.targetGroup(group);
      }
      if (command.get("metadata") instanceof Map<?, ?> metadata) {
        for (Map.Entry<?, ?> entry : metadata.entrySet()) {
          builder.metadata(String.valueOf(entry.getKey()), String.valueOf(entry.getValue()));
        }
      }
      options = builder.build();
    } catch (IllegalArgumentException refusedOption) {
      throw refused("argument", refusedOption.getMessage());
    }
    CallRequest call =
        Boolean.TRUE.equals(command.get("opening"))
                && !(command.get("first_item") instanceof String)
            ? CallRequest.opening(op, options)
            : CallRequest.of(op, payload, options);
    if (command.get("request_type") instanceof String type) {
      call.requestType(type);
    }
    if (command.get("dedup") instanceof String dedup) {
      switch (dedup) {
        case "header" -> call.deduplicatingOnItsHeaderKey();
        case "generated" -> call.generatingAMissingKey();
        case "request" -> call.keyedByRequest();
        default -> throw refused("argument", "dedup `" + dedup + "` is no mode");
      }
    }
    return call;
  }

  private static Map<String, Object> failure(Failure failure) {
    Map<String, Object> body = new LinkedHashMap<>();
    body.put("code", failure.code().name());
    body.put("executed", failure.executed().name());
    body.put("reject_reason", failure.rejectReason().name());
    body.put("detail", failure.detail());
    body.put("detail_code", failure.detailCode());
    body.put("attempts", failure.attempts());
    body.put("retry_after_ms", failure.retryAfter().map(Duration::toMillis).orElse(null));
    return body;
  }

  private static Map<String, Object> completion(Completion completion) {
    return switch (completion) {
      case Completion.Response response ->
          Map.of("response", new String(response.payload(), StandardCharsets.UTF_8));
      case Completion.Declared declared -> {
        DeclaredError error = declared.error();
        Map<String, Object> body = new LinkedHashMap<>();
        body.put("type", error.typeName());
        body.put("payload", new String(error.payload(), StandardCharsets.UTF_8));
        body.put("retryable", error.retryable());
        body.put("message", error.message());
        body.put("executed", error.executed().name());
        yield Map.of("declared", body);
      }
      case Completion.Failed failed -> Map.of("failed", failure(failed.failure()));
    };
  }
}
