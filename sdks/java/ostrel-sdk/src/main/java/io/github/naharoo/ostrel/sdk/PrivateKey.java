package io.github.naharoo.ostrel.sdk;

import java.math.BigInteger;
import java.nio.charset.StandardCharsets;
import java.security.AlgorithmParameters;
import java.security.GeneralSecurityException;
import java.security.KeyFactory;
import java.security.PublicKey;
import java.security.Signature;
import java.security.spec.ECGenParameterSpec;
import java.security.spec.ECParameterSpec;
import java.security.spec.ECPoint;
import java.security.spec.ECPrivateKeySpec;
import java.security.spec.ECPublicKeySpec;
import java.security.spec.EdECPoint;
import java.security.spec.EdECPrivateKeySpec;
import java.security.spec.EdECPublicKeySpec;
import java.security.spec.NamedParameterSpec;
import java.security.spec.RSAPrivateCrtKeySpec;
import java.security.spec.RSAPublicKeySpec;
import java.time.Duration;
import java.time.Instant;
import java.util.Base64;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.Objects;
import java.util.Optional;
import java.util.UUID;

/**
 * The private key a client signs its assertions with, as the JWK it was given as: an Ed25519
 * ({@code OKP}), an ES256 ({@code EC}, {@code P-256}) or an RS256 ({@code RSA}) key, signed with
 * the JDK alone. Never printed.
 */
public final class PrivateKey {
  private static final Duration LIFETIME = Duration.ofMinutes(1);
  private static final byte[] PROBE = "ostrel".getBytes(StandardCharsets.UTF_8);

  private final String jwk;
  private final Optional<String> keyId;
  private final Signer signer;

  private PrivateKey(String jwk, Optional<String> keyId, Signer signer) {
    this.jwk = jwk;
    this.keyId = keyId;
    this.signer = signer;
  }

  /** Why a JWK is no key the sdk can sign with; it never quotes the key. */
  static final class Unusable extends Exception {
    private static final long serialVersionUID = 1L;

    Unusable(String reason) {
      super(reason);
    }
  }

  /**
   * The key {@code text} holds as a JWK.
   *
   * @param text the JWK
   * @return the key
   */
  public static PrivateKey fromJwk(String text) {
    try {
      return parse(text);
    } catch (Unusable reason) {
      throw new ConfigException(
          ConfigException.Kind.PRIVATE_KEY_MALFORMED,
          "the private key is unusable: " + reason.getMessage());
    }
  }

  /** The key {@code text} holds, or the reason it is no key. */
  static PrivateKey parse(String text) throws Unusable {
    Map<String, Object> jwk;
    try {
      jwk = Json.parseObject(text);
    } catch (JsonException notJson) {
      throw new Unusable("it is no JSON object");
    }
    Signer signer =
        switch (textMember(jwk, "kty")) {
          case "OKP" -> ed25519(jwk);
          case "EC" -> es256(jwk);
          case "RSA" -> rs256(jwk);
          default ->
              throw new Unusable(
                  "its key type `"
                      + textMember(jwk, "kty")
                      + "` is not one the sdk signs with; use `OKP`, `EC` or `RSA`");
        };
    Optional<String> kid = jwk.get("kid") instanceof String id ? Optional.of(id) : Optional.empty();
    return new PrivateKey(text, kid, signer);
  }

  /**
   * The same key naming itself {@code keyId} in the assertions it signs, instead of by the {@code
   * kid} of its JWK.
   *
   * @param keyId the key id
   * @return the key
   */
  public PrivateKey withKeyId(String keyId) {
    return new PrivateKey(jwk, Optional.of(keyId), signer);
  }

  /**
   * The assertion of {@code client} for {@code tokenEndpoint}, signed at {@code now}, valid for a
   * minute.
   */
  String assertion(ClientId client, Endpoint tokenEndpoint, Instant now, String jti) {
    Map<String, Object> header = new LinkedHashMap<>();
    header.put("alg", signer.algorithm);
    keyId.ifPresent(id -> header.put("kid", id));
    Map<String, Object> claims = new LinkedHashMap<>();
    claims.put("iss", client.value());
    claims.put("sub", client.value());
    claims.put("aud", tokenEndpoint.text());
    claims.put("exp", now.plus(LIFETIME).getEpochSecond());
    claims.put("jti", jti);
    String input = base64(Json.write(header)) + "." + base64(Json.write(claims));
    return input + "." + base64(signer.sign(input.getBytes(StandardCharsets.US_ASCII)));
  }

  /**
   * The assertion of {@code client} for {@code tokenEndpoint} at {@code now}, with a random {@code
   * jti}.
   */
  String assertion(ClientId client, Endpoint tokenEndpoint, Instant now) {
    return assertion(client, tokenEndpoint, now, UUID.randomUUID().toString());
  }

  @Override
  public boolean equals(Object other) {
    return other instanceof PrivateKey key && key.jwk.equals(jwk) && key.keyId.equals(keyId);
  }

  @Override
  public int hashCode() {
    return Objects.hash(jwk, keyId);
  }

  @Override
  public String toString() {
    return "PrivateKey(<redacted>)";
  }

  private static String base64(String text) {
    return base64(text.getBytes(StandardCharsets.UTF_8));
  }

  private static String base64(byte[] bytes) {
    return Base64.getUrlEncoder().withoutPadding().encodeToString(bytes);
  }

  private static String textMember(Map<String, Object> jwk, String member) throws Unusable {
    if (!jwk.containsKey(member)) {
      throw new Unusable("it has no `" + member + "`");
    }
    if (jwk.get(member) instanceof String text) {
      return text;
    }
    throw new Unusable("its `" + member + "` is no base64url text");
  }

  private static byte[] bytesMember(Map<String, Object> jwk, String member) throws Unusable {
    String text = textMember(jwk, member);
    try {
      return Base64.getUrlDecoder().decode(text);
    } catch (IllegalArgumentException notBase64) {
      throw new Unusable("its `" + member + "` is no base64url text");
    }
  }

  private static void curve(Map<String, Object> jwk, String supported) throws Unusable {
    String found = textMember(jwk, "crv");
    if (!found.equals(supported)) {
      throw new Unusable(
          "its curve `" + found + "` is not one the sdk signs with; use `Ed25519` or `P-256`");
    }
  }

  private static Unusable rejected() {
    return new Unusable("its members do not make a usable private key");
  }

  private static Signer ed25519(Map<String, Object> jwk) throws Unusable {
    curve(jwk, "Ed25519");
    byte[] x = bytesMember(jwk, "x");
    byte[] seed = bytesMember(jwk, "d");
    if (x.length != 32 || seed.length != 32) {
      throw rejected();
    }
    try {
      KeyFactory factory = KeyFactory.getInstance("Ed25519");
      java.security.PrivateKey privateKey =
          factory.generatePrivate(new EdECPrivateKeySpec(NamedParameterSpec.ED25519, seed));
      boolean xOdd = (x[31] & 0x80) != 0;
      byte[] y = new byte[32];
      for (int index = 0; index < 32; index++) {
        y[index] = x[31 - index];
      }
      y[0] &= 0x7f;
      PublicKey publicKey =
          factory.generatePublic(
              new EdECPublicKeySpec(
                  NamedParameterSpec.ED25519, new EdECPoint(xOdd, new BigInteger(1, y))));
      return Signer.probed("EdDSA", "Ed25519", privateKey, publicKey);
    } catch (GeneralSecurityException | IllegalArgumentException notAKey) {
      throw rejected();
    }
  }

  private static Signer es256(Map<String, Object> jwk) throws Unusable {
    curve(jwk, "P-256");
    byte[] x = bytesMember(jwk, "x");
    byte[] y = bytesMember(jwk, "y");
    byte[] d = bytesMember(jwk, "d");
    try {
      AlgorithmParameters parameters = AlgorithmParameters.getInstance("EC");
      parameters.init(new ECGenParameterSpec("secp256r1"));
      ECParameterSpec curve = parameters.getParameterSpec(ECParameterSpec.class);
      KeyFactory factory = KeyFactory.getInstance("EC");
      java.security.PrivateKey privateKey =
          factory.generatePrivate(new ECPrivateKeySpec(new BigInteger(1, d), curve));
      PublicKey publicKey =
          factory.generatePublic(
              new ECPublicKeySpec(new ECPoint(new BigInteger(1, x), new BigInteger(1, y)), curve));
      return Signer.probed("ES256", "SHA256withECDSAinP1363Format", privateKey, publicKey);
    } catch (GeneralSecurityException | IllegalArgumentException notAKey) {
      throw rejected();
    }
  }

  private static Signer rs256(Map<String, Object> jwk) throws Unusable {
    BigInteger[] integers = new BigInteger[8];
    String[] members = {"n", "e", "d", "p", "q", "dp", "dq", "qi"};
    for (int index = 0; index < members.length; index++) {
      integers[index] = new BigInteger(1, bytesMember(jwk, members[index]));
    }
    try {
      KeyFactory factory = KeyFactory.getInstance("RSA");
      java.security.PrivateKey privateKey =
          factory.generatePrivate(
              new RSAPrivateCrtKeySpec(
                  integers[0],
                  integers[1],
                  integers[2],
                  integers[3],
                  integers[4],
                  integers[5],
                  integers[6],
                  integers[7]));
      PublicKey publicKey = factory.generatePublic(new RSAPublicKeySpec(integers[0], integers[1]));
      return Signer.probed("RS256", "SHA256withRSA", privateKey, publicKey);
    } catch (GeneralSecurityException | IllegalArgumentException notAKey) {
      throw rejected();
    }
  }

  /** A key and the JDK algorithm that signs with it. */
  private static final class Signer {
    private final String algorithm;
    private final String jdkAlgorithm;
    private final java.security.PrivateKey key;

    private Signer(String algorithm, String jdkAlgorithm, java.security.PrivateKey key) {
      this.algorithm = algorithm;
      this.jdkAlgorithm = jdkAlgorithm;
      this.key = key;
    }

    /**
     * The signer of {@code privateKey}, refused unless a signature it makes verifies with {@code
     * publicKey}.
     */
    static Signer probed(
        String algorithm,
        String jdkAlgorithm,
        java.security.PrivateKey privateKey,
        PublicKey publicKey)
        throws Unusable {
      Signer signer = new Signer(algorithm, jdkAlgorithm, privateKey);
      try {
        Signature verifier = Signature.getInstance(jdkAlgorithm);
        verifier.initVerify(publicKey);
        verifier.update(PROBE);
        if (!verifier.verify(signer.sign(PROBE))) {
          throw rejected();
        }
      } catch (GeneralSecurityException | IllegalStateException notVerifiable) {
        throw rejected();
      }
      return signer;
    }

    byte[] sign(byte[] input) {
      try {
        Signature signature = Signature.getInstance(jdkAlgorithm);
        signature.initSign(key);
        signature.update(input);
        return signature.sign();
      } catch (GeneralSecurityException cannotSign) {
        // The one way a signature fails once the key was probed is the system's randomness being
        // unavailable;
        // an empty signature is what the token endpoint refuses.
        return new byte[0];
      }
    }
  }
}
