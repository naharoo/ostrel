package io.github.naharoo.ostrel.sdk;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.math.BigInteger;
import java.nio.charset.StandardCharsets;
import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.Signature;
import java.security.interfaces.ECPrivateKey;
import java.security.interfaces.ECPublicKey;
import java.security.interfaces.EdECPrivateKey;
import java.security.interfaces.EdECPublicKey;
import java.security.interfaces.RSAPrivateCrtKey;
import java.security.spec.ECGenParameterSpec;
import java.security.spec.EdECPoint;
import java.time.Instant;
import java.util.Base64;
import java.util.Map;
import org.junit.jupiter.api.Test;

class PrivateKeyTest {
  private static final Instant NOW = Instant.parse("2026-12-19T10:00:00Z");
  private static final ClientId CLIENT = ClientId.parse("billing");
  private static final Endpoint TOKEN_ENDPOINT =
      Endpoint.parse("http://ostrel.example:7700").servingTokens();

  @Test
  void anEd25519KeySignsAnEdDsaAssertionTheJdkVerifies() throws Exception {
    KeyPair pair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    EdECPrivateKey privateKey = (EdECPrivateKey) pair.getPrivate();
    EdECPublicKey publicKey = (EdECPublicKey) pair.getPublic();
    String jwk =
        jwk(
            "OKP",
            Map.of(
                "crv", "Ed25519",
                "x", b64(littleEndian(publicKey.getPoint())),
                "d", b64(privateKey.getBytes().orElseThrow())));

    String assertion = PrivateKey.fromJwk(jwk).assertion(CLIENT, TOKEN_ENDPOINT, NOW, "jti-1");

    Signature verifier = Signature.getInstance("Ed25519");
    verifier.initVerify(pair.getPublic());
    verified(assertion, verifier);
    assertEquals("EdDSA", header(assertion).get("alg"));
  }

  @Test
  void anEcP256KeySignsAnEs256AssertionInTheFixedFormat() throws Exception {
    KeyPairGenerator generator = KeyPairGenerator.getInstance("EC");
    generator.initialize(new ECGenParameterSpec("secp256r1"));
    KeyPair pair = generator.generateKeyPair();
    ECPublicKey publicKey = (ECPublicKey) pair.getPublic();
    String jwk =
        jwk(
            "EC",
            Map.of(
                "crv", "P-256",
                "x", b64(unsigned(publicKey.getW().getAffineX(), 32)),
                "y", b64(unsigned(publicKey.getW().getAffineY(), 32)),
                "d", b64(unsigned(((ECPrivateKey) pair.getPrivate()).getS(), 32))));

    String assertion = PrivateKey.fromJwk(jwk).assertion(CLIENT, TOKEN_ENDPOINT, NOW, "jti-1");

    Signature verifier = Signature.getInstance("SHA256withECDSAinP1363Format");
    verifier.initVerify(pair.getPublic());
    verified(assertion, verifier);
    assertEquals("ES256", header(assertion).get("alg"));
  }

  @Test
  void anRsaKeySignsAnRs256AssertionTheJdkVerifies() throws Exception {
    KeyPairGenerator generator = KeyPairGenerator.getInstance("RSA");
    generator.initialize(2048);
    KeyPair pair = generator.generateKeyPair();
    RSAPrivateCrtKey privateKey = (RSAPrivateCrtKey) pair.getPrivate();
    String jwk =
        jwk(
            "RSA",
            Map.of(
                "n", b64(unsigned(privateKey.getModulus(), 0)),
                "e", b64(unsigned(privateKey.getPublicExponent(), 0)),
                "d", b64(unsigned(privateKey.getPrivateExponent(), 0)),
                "p", b64(unsigned(privateKey.getPrimeP(), 0)),
                "q", b64(unsigned(privateKey.getPrimeQ(), 0)),
                "dp", b64(unsigned(privateKey.getPrimeExponentP(), 0)),
                "dq", b64(unsigned(privateKey.getPrimeExponentQ(), 0)),
                "qi", b64(unsigned(privateKey.getCrtCoefficient(), 0))));

    String assertion = PrivateKey.fromJwk(jwk).assertion(CLIENT, TOKEN_ENDPOINT, NOW, "jti-1");

    Signature verifier = Signature.getInstance("SHA256withRSA");
    verifier.initVerify(pair.getPublic());
    verified(assertion, verifier);
    assertEquals("RS256", header(assertion).get("alg"));
  }

  @Test
  void theClaimsNameTheClientTheTokenEndpointAndAMinuteOfLife() throws Exception {
    PrivateKey key = ed25519Key("kid-7");

    Map<String, Object> claims = claims(key.assertion(CLIENT, TOKEN_ENDPOINT, NOW, "jti-9"));

    assertEquals(
        Map.of(
            "iss", "billing",
            "sub", "billing",
            "aud", "http://ostrel.example:7700/oauth2/token",
            "exp", NOW.getEpochSecond() + 60,
            "jti", "jti-9"),
        claims);
  }

  @Test
  void theKidOfTheJwkNamesTheKeyInTheHeader() throws Exception {
    assertEquals(
        "kid-7",
        header(ed25519Key("kid-7").assertion(CLIENT, TOKEN_ENDPOINT, NOW, "j")).get("kid"));
  }

  @Test
  void aKeyIdGivenInCodeWinsOverTheKidOfTheJwk() throws Exception {
    PrivateKey key = ed25519Key("kid-7").withKeyId("other");

    assertEquals("other", header(key.assertion(CLIENT, TOKEN_ENDPOINT, NOW, "j")).get("kid"));
  }

  @Test
  void aKeyWithNoKidLeavesTheHeaderWithoutOne() throws Exception {
    assertNull(header(ed25519Key(null).assertion(CLIENT, TOKEN_ENDPOINT, NOW, "j")).get("kid"));
  }

  @Test
  void aKeyIsNeverPrinted() throws Exception {
    assertEquals("PrivateKey(<redacted>)", ed25519Key(null).toString());
  }

  @Test
  void textThatIsNoJsonIsRefused() {
    ConfigException refused = assertThrows(ConfigException.class, () -> PrivateKey.fromJwk("nope"));

    assertEquals(ConfigException.Kind.PRIVATE_KEY_MALFORMED, refused.kind());
    assertEquals("the private key is unusable: it is no JSON object", refused.getMessage());
  }

  @Test
  void aJwkWithoutAKeyTypeIsRefused() {
    ConfigException refused = assertThrows(ConfigException.class, () -> PrivateKey.fromJwk("{}"));

    assertEquals("the private key is unusable: it has no `kty`", refused.getMessage());
  }

  @Test
  void aKeyTypeTheSdkDoesNotSignWithIsRefusedByName() {
    ConfigException refused =
        assertThrows(ConfigException.class, () -> PrivateKey.fromJwk("{\"kty\":\"oct\"}"));

    assertEquals(
        "the private key is unusable: its key type `oct` is not one the sdk signs with; use `OKP`, `EC` or `RSA`",
        refused.getMessage());
  }

  @Test
  void anOkpKeyOfAnotherCurveIsRefusedByName() {
    ConfigException refused =
        assertThrows(
            ConfigException.class, () -> PrivateKey.fromJwk("{\"kty\":\"OKP\",\"crv\":\"Ed448\"}"));

    assertEquals(
        "the private key is unusable: its curve `Ed448` is not one the sdk signs with; use `Ed25519` or `P-256`",
        refused.getMessage());
  }

  @Test
  void aMemberThatIsNoBase64UrlTextIsRefusedByName() {
    ConfigException refused =
        assertThrows(
            ConfigException.class,
            () ->
                PrivateKey.fromJwk(
                    "{\"kty\":\"OKP\",\"crv\":\"Ed25519\",\"x\":\"!!\",\"d\":\"AA\"}"));

    assertEquals("the private key is unusable: its `x` is no base64url text", refused.getMessage());
  }

  @Test
  void membersThatMakeNoKeyAreRefused() {
    ConfigException refused =
        assertThrows(
            ConfigException.class,
            () ->
                PrivateKey.fromJwk(
                    "{\"kty\":\"OKP\",\"crv\":\"Ed25519\",\"x\":\"AA\",\"d\":\"AA\"}"));

    assertEquals(
        "the private key is unusable: its members do not make a usable private key",
        refused.getMessage());
  }

  @Test
  void theTextOfTheKeyIsNeverQuotedInARefusal() {
    ConfigException refused =
        assertThrows(
            ConfigException.class,
            () ->
                PrivateKey.fromJwk(
                    "{\"kty\":\"OKP\",\"crv\":\"Ed25519\",\"x\":\"c2VjcmV0\",\"d\":\"c2VjcmV0\"}"));

    assertTrue(!refused.getMessage().contains("c2VjcmV0"));
  }

  private static PrivateKey ed25519Key(String kid) throws Exception {
    KeyPair pair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair();
    java.util.TreeMap<String, String> members = new java.util.TreeMap<>();
    members.put("crv", "Ed25519");
    members.put("x", b64(littleEndian(((EdECPublicKey) pair.getPublic()).getPoint())));
    members.put("d", b64(((EdECPrivateKey) pair.getPrivate()).getBytes().orElseThrow()));
    if (kid != null) {
      members.put("kid", kid);
    }
    return PrivateKey.fromJwk(jwk("OKP", members));
  }

  private static String jwk(String kty, Map<String, String> members) {
    StringBuilder text = new StringBuilder("{\"kty\":\"").append(kty).append('"');
    members.forEach(
        (name, value) -> text.append(",\"").append(name).append("\":\"").append(value).append('"'));
    return text.append('}').toString();
  }

  private static String b64(byte[] bytes) {
    return Base64.getUrlEncoder().withoutPadding().encodeToString(bytes);
  }

  private static byte[] unsigned(BigInteger value, int width) {
    byte[] bytes = value.toByteArray();
    int start = bytes.length > 1 && bytes[0] == 0 ? 1 : 0;
    byte[] significant = java.util.Arrays.copyOfRange(bytes, start, bytes.length);
    if (width == 0 || significant.length == width) {
      return significant;
    }
    byte[] padded = new byte[width];
    System.arraycopy(significant, 0, padded, width - significant.length, significant.length);
    return padded;
  }

  private static byte[] littleEndian(EdECPoint point) {
    byte[] y = unsigned(point.getY(), 32);
    byte[] reversed = new byte[32];
    for (int index = 0; index < 32; index++) {
      reversed[index] = y[31 - index];
    }
    if (point.isXOdd()) {
      reversed[31] |= (byte) 0x80;
    }
    return reversed;
  }

  private static void verified(String assertion, Signature verifier) throws Exception {
    String[] parts = assertion.split("\\.", -1);
    assertEquals(3, parts.length);
    verifier.update((parts[0] + "." + parts[1]).getBytes(StandardCharsets.US_ASCII));
    assertTrue(verifier.verify(Base64.getUrlDecoder().decode(parts[2])));
  }

  private static Map<String, Object> header(String assertion) {
    return part(assertion, 0);
  }

  private static Map<String, Object> claims(String assertion) {
    return part(assertion, 1);
  }

  private static Map<String, Object> part(String assertion, int index) {
    return Json.parseObject(
        new String(
            Base64.getUrlDecoder().decode(assertion.split("\\.", -1)[index]),
            StandardCharsets.UTF_8));
  }
}
