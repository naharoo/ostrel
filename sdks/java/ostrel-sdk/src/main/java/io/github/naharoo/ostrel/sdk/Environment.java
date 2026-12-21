package io.github.naharoo.ostrel.sdk;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Optional;

/**
 * Where the settings that were not given in code are read from: the environment variables and files
 * of the process.
 */
public interface Environment {
  /**
   * The value of the variable {@code name}, if it is set.
   *
   * @param name the variable
   * @return its value, if it is set
   */
  Optional<String> variable(String name);

  /**
   * Whether the file {@code path} exists.
   *
   * @param path the file
   * @return whether it exists
   */
  boolean fileExists(Path path);

  /**
   * The text of the file {@code path}.
   *
   * @param path the file
   * @return its text
   * @throws IOException if it cannot be read
   */
  String readFile(Path path) throws IOException;

  /**
   * The environment of this process.
   *
   * @return the environment
   */
  static Environment process() {
    return new Environment() {
      @Override
      public Optional<String> variable(String name) {
        return Optional.ofNullable(System.getenv(name));
      }

      @Override
      public boolean fileExists(Path path) {
        return Files.exists(path);
      }

      @Override
      public String readFile(Path path) throws IOException {
        return Files.readString(path, StandardCharsets.UTF_8);
      }
    };
  }

  /**
   * The value of the setting's variable. A variable set to nothing is a mistake rather than an
   * unset setting.
   *
   * @param name the variable
   * @return its value, if it is set
   */
  default Optional<String> setting(String name) {
    Optional<String> value = variable(name);
    if (value.isPresent() && value.get().isEmpty()) {
      throw new ConfigException(
          ConfigException.Kind.VARIABLE_EMPTY, "`" + name + "` is set to nothing");
    }
    return value;
  }
}
