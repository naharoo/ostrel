package consumer;

import com.google.protobuf.ByteString;
import com.google.protobuf.DescriptorProtos.EnumDescriptorProto;
import com.google.protobuf.DescriptorProtos.FileDescriptorProto;
import com.google.protobuf.DescriptorProtos.FileDescriptorSet;
import consumer.words.v1.ConsumerWordsV1Descriptor;
import consumer.words.v1.Words;
import consumer.words.v1.WordsOuterClass.ReverseReply;
import consumer.words.v1.WordsOuterClass.ReverseRequest;
import io.github.naharoo.ostrel.sdk.CallOptions;
import io.github.naharoo.ostrel.sdk.ClientId;
import io.github.naharoo.ostrel.sdk.ClientSecret;
import io.github.naharoo.ostrel.sdk.Config;
import io.github.naharoo.ostrel.sdk.Credentials;
import io.github.naharoo.ostrel.sdk.Ctx;
import io.github.naharoo.ostrel.sdk.Endpoint;
import io.github.naharoo.ostrel.sdk.Ostrel;
import io.github.naharoo.ostrel.sdk.Responder;
import io.github.naharoo.ostrel.sdk.SdkName;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.Duration;
import java.util.HashMap;
import java.util.HexFormat;
import java.util.Map;

/**
 * The Java consumer of the harness: the stubs of {@code contract/} written by the generator of the release, called and
 * served through the SDK the build resolved from the staged repository.
 *
 * <p>{@code describe <file>} writes the descriptor set of the contract; {@code respond} and {@code call} take {@code
 * --endpoint <url> --client-id <id> --secret <secret>}, {@code respond} also {@code --group <name>}, {@code call} also
 * {@code --text}, {@code --numbers} (comma separated) and {@code --blob-hex}.
 */
public final class App {
  private static final Duration CALL_TIMEOUT = Duration.ofSeconds(60);
  private static final Duration DRAIN_TIMEOUT = Duration.ofSeconds(3);

  private App() {}

  private static void say(String line) {
    System.out.println(line);
    System.out.flush();
  }

  /**
   * The name of the run as the contract spells it, read from the descriptor set of the stub: what a generated enum names
   * its values is the generator's to decide, and the descriptor set is the contract itself.
   */
  private static String runName() throws IOException {
    FileDescriptorSet descriptors = FileDescriptorSet.parseFrom(ConsumerWordsV1Descriptor.descriptorSet());
    for (FileDescriptorProto file : descriptors.getFileList()) {
      for (EnumDescriptorProto enumType : file.getEnumTypeList()) {
        if (enumType.getName().equals("Run")) {
          return enumType.getValue(0).getName();
        }
      }
    }
    return "";
  }

  private static Map<String, String> flags(String[] args) {
    Map<String, String> read = new HashMap<>();
    for (int at = 0; at < args.length; at += 2) {
      String flag = args[at];
      if (!flag.startsWith("--")) {
        throw new IllegalArgumentException("`" + flag + "` is not a flag");
      }
      if (at + 1 >= args.length) {
        throw new IllegalArgumentException("`" + flag + "` needs a value");
      }
      read.put(flag.substring(2), args[at + 1]);
    }
    return read;
  }

  private static String flag(Map<String, String> read, String name) {
    String value = read.get(name);
    if (value == null) {
      throw new IllegalArgumentException("`--" + name + "` is missing");
    }
    return value;
  }

  private static Ostrel connected(Map<String, String> read) {
    Credentials credentials =
        new Credentials.ClientSecretCredentials(
            ClientId.parse(flag(read, "client-id")), ClientSecret.of(flag(read, "secret")));
    return Ostrel.connect(Config.of(Endpoint.parse(flag(read, "endpoint")), credentials));
  }

  private static ReverseReply reverse(Ctx ctx, ReverseRequest request) {
    say("handled " + request.getText());
    long sum = 0;
    for (int number : request.getNumbersList()) {
      sum += number;
    }
    byte[] blob = request.getBlob().toByteArray();
    byte[] reversed = new byte[blob.length];
    for (int at = 0; at < blob.length; at++) {
      reversed[at] = blob[blob.length - 1 - at];
    }
    return ReverseReply.newBuilder()
        .setReversed(new StringBuilder(request.getText()).reverse().toString())
        .setSum(sum)
        .setBlobReversed(ByteString.copyFrom(reversed))
        .setAnsweredBy(SdkName.VALUE)
        .build();
  }

  private static void respond(Map<String, String> read) {
    try (Ostrel client = connected(read)) {
      Words.Handler handler = App::reverse;
      Responder responder =
          client
              .serve(handler.handlers())
              .only(Words.REVERSE)
              .group(flag(read, "group"))
              .capacity(4)
              .drainTimeout(DRAIN_TIMEOUT)
              .start();
      // The JVM runs this when it is asked to end (SIGTERM): the responder drains, and the process ends after it did.
      Runtime.getRuntime()
          .addShutdownHook(
              new Thread(
                  () -> {
                    responder.shutdown();
                    responder.ended().join();
                  }));
      try {
        responder.ready().join();
        say("ready");
      } catch (RuntimeException notReady) {
        say("not ready: " + notReady);
      }
      responder.ended().join();
    }
  }

  private static void call(Map<String, String> read) throws IOException {
    ReverseRequest.Builder request = ReverseRequest.newBuilder().setText(flag(read, "text"));
    for (String number : flag(read, "numbers").split(",")) {
      request.addNumbers(Integer.parseInt(number));
    }
    request.setBlob(ByteString.copyFrom(HexFormat.of().parseHex(flag(read, "blob-hex"))));
    try (Ostrel client = connected(read)) {
      ReverseReply answered =
          new Words.Client(client).reverse(request.build(), CallOptions.builder().timeout(CALL_TIMEOUT).build());
      byte[] blob = answered.getBlobReversed().toByteArray();
      say(
          "reply reversed="
              + answered.getReversed()
              + " sum="
              + answered.getSum()
              + " blob="
              + HexFormat.of().formatHex(blob)
              + " by="
              + answered.getAnsweredBy()
              + " run="
              + runName());
    }
  }

  private static void command(String[] args) throws IOException {
    if (args.length == 0) {
      throw new IllegalArgumentException("a command: describe, respond or call");
    }
    String[] rest = java.util.Arrays.copyOfRange(args, 1, args.length);
    switch (args[0]) {
      case "describe" -> {
        if (rest.length != 1) {
          throw new IllegalArgumentException("describe needs the file to write");
        }
        Files.write(Path.of(rest[0]), ConsumerWordsV1Descriptor.descriptorSet());
      }
      case "respond" -> respond(flags(rest));
      case "call" -> call(flags(rest));
      default -> throw new IllegalArgumentException("`" + args[0] + "` is not a command of the consumer");
    }
  }

  public static void main(String[] args) {
    try {
      command(args);
    } catch (Exception failed) {
      System.err.println(failed.getMessage() == null ? failed.toString() : failed.getMessage());
      System.exit(1);
    }
    System.exit(0);
  }
}
