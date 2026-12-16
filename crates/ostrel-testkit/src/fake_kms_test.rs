use base64::engine::general_purpose::STANDARD;
use reqwest::StatusCode;
use serde_json::{Value, json};

use super::*;

const NODE_A: &str = "AKIAFAKENODEA";
const NODE_B: &str = "AKIAFAKENODEB";

async fn call(kms: &FakeKms, caller: &str, target: &str, body: Value) -> (StatusCode, Value) {
    let reply = reqwest::Client::new()
        .post(kms.endpoint())
        .header("X-Amz-Target", target)
        .header("Content-Type", "application/x-amz-json-1.1")
        .header(
            "Authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={caller}/20261216/eu-west-1/kms/aws4_request, SignedHeaders=host, Signature=00"
            ),
        )
        .body(body.to_string())
        .send()
        .await
        .expect("the fake answers");
    let status = reply.status();
    let body = reply.json().await.expect("the answer is JSON");
    (status, body)
}

async fn generate(kms: &FakeKms, caller: &str, key: &str, context: Value) -> (StatusCode, Value) {
    call(
        kms,
        caller,
        "TrentService.GenerateDataKey",
        json!({"KeyId": key, "KeySpec": "AES_256", "EncryptionContext": context}),
    )
    .await
}

async fn decrypt(
    kms: &FakeKms,
    caller: &str,
    blob: &Value,
    key: &str,
    context: Value,
) -> (StatusCode, Value) {
    call(
        kms,
        caller,
        "TrentService.Decrypt",
        json!({"CiphertextBlob": blob, "KeyId": key, "EncryptionContext": context}),
    )
    .await
}

#[tokio::test]
async fn a_generated_key_is_32_bytes_and_decrypts_to_itself_for_the_same_context() {
    let kms = FakeKms::start().await;
    kms.create_key("key-a");
    let context = json!({"ostrel:cluster": "c", "ostrel:tenant": "acme", "ostrel:op": "*"});

    let (status, generated) = generate(&kms, NODE_A, "key-a", context.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        generated["KeyId"],
        "arn:aws:kms:fake:000000000000:key/key-a"
    );
    let plaintext = STANDARD
        .decode(generated["Plaintext"].as_str().expect("a plaintext"))
        .expect("base64");
    assert_eq!(plaintext.len(), 32);

    let (status, opened) =
        decrypt(&kms, NODE_B, &generated["CiphertextBlob"], "key-a", context).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(opened["KeyId"], "arn:aws:kms:fake:000000000000:key/key-a");
    assert_eq!(opened["Plaintext"], generated["Plaintext"]);
}

#[tokio::test]
async fn two_generated_keys_differ() {
    let kms = FakeKms::start().await;
    kms.create_key("key-a");

    let (_, first) = generate(&kms, NODE_A, "key-a", json!({})).await;
    let (_, second) = generate(&kms, NODE_A, "key-a", json!({})).await;

    assert_ne!(first["Plaintext"], second["Plaintext"]);
    assert_ne!(first["CiphertextBlob"], second["CiphertextBlob"]);
}

#[tokio::test]
async fn a_decrypt_with_another_context_is_an_invalid_ciphertext() {
    let kms = FakeKms::start().await;
    kms.create_key("key-a");
    let (_, generated) = generate(&kms, NODE_A, "key-a", json!({"ostrel:tenant": "acme"})).await;

    let (status, refusal) = decrypt(
        &kms,
        NODE_A,
        &generated["CiphertextBlob"],
        "key-a",
        json!({"ostrel:tenant": "globex"}),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refusal["__type"], "InvalidCiphertextException");
}

#[tokio::test]
async fn a_decrypt_naming_another_key_is_an_incorrect_key() {
    let kms = FakeKms::start().await;
    kms.create_key("key-a");
    kms.create_key("key-b");
    let (_, generated) = generate(&kms, NODE_A, "key-a", json!({})).await;

    let (status, refusal) = decrypt(
        &kms,
        NODE_A,
        &generated["CiphertextBlob"],
        "key-b",
        json!({}),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refusal["__type"], "IncorrectKeyException");
}

#[tokio::test]
async fn a_blob_the_fake_never_made_is_an_invalid_ciphertext() {
    let kms = FakeKms::start().await;
    kms.create_key("key-a");

    let (status, refusal) = decrypt(
        &kms,
        NODE_A,
        &json!(STANDARD.encode(b"not from here")),
        "key-a",
        json!({}),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refusal["__type"], "InvalidCiphertextException");
}

#[tokio::test]
async fn an_unknown_key_is_not_found() {
    let kms = FakeKms::start().await;

    let (status, refusal) = generate(&kms, NODE_A, "key-none", json!({})).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refusal["__type"], "NotFoundException");
}

#[tokio::test]
async fn a_disabled_key_refuses_both_operations_until_it_is_enabled_again() {
    let kms = FakeKms::start().await;
    kms.create_key("key-a");
    let (_, generated) = generate(&kms, NODE_A, "key-a", json!({})).await;
    kms.disable_key("key-a");

    let (status, refused_generate) = generate(&kms, NODE_A, "key-a", json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refused_generate["__type"], "DisabledException");
    let (status, refused_decrypt) = decrypt(
        &kms,
        NODE_A,
        &generated["CiphertextBlob"],
        "key-a",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refused_decrypt["__type"], "DisabledException");

    kms.enable_key("key-a");
    let (status, opened) = decrypt(
        &kms,
        NODE_A,
        &generated["CiphertextBlob"],
        "key-a",
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(opened["Plaintext"], generated["Plaintext"]);
}

#[tokio::test]
async fn a_throttled_request_is_answered_throttling_and_the_next_is_served() {
    let kms = FakeKms::start().await;
    kms.create_key("key-a");
    kms.throttle_next(2);

    let (first_status, first) = generate(&kms, NODE_A, "key-a", json!({})).await;
    let (second_status, second) = generate(&kms, NODE_A, "key-a", json!({})).await;
    let (third_status, _) = generate(&kms, NODE_A, "key-a", json!({})).await;

    assert_eq!(
        (first_status, first["__type"].as_str()),
        (StatusCode::BAD_REQUEST, Some("ThrottlingException"))
    );
    assert_eq!(
        (second_status, second["__type"].as_str()),
        (StatusCode::BAD_REQUEST, Some("ThrottlingException"))
    );
    assert_eq!(third_status, StatusCode::OK);
}

#[tokio::test]
async fn an_operation_the_fake_does_not_speak_is_an_unknown_operation() {
    let kms = FakeKms::start().await;

    let (status, refusal) = call(&kms, NODE_A, "TrentService.ScheduleKeyDeletion", json!({})).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refusal["__type"], "UnknownOperationException");
}

#[tokio::test]
async fn a_key_spec_other_than_aes_256_is_a_validation_error() {
    let kms = FakeKms::start().await;
    kms.create_key("key-a");

    let (status, refusal) = call(
        &kms,
        NODE_A,
        "TrentService.GenerateDataKey",
        json!({"KeyId": "key-a", "KeySpec": "AES_128"}),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refusal["__type"], "ValidationException");
}

#[tokio::test]
async fn requests_are_counted_per_caller_and_operation_whether_or_not_they_were_served() {
    let kms = FakeKms::start().await;
    kms.create_key("key-a");

    let (_, generated) = generate(&kms, NODE_A, "key-a", json!({})).await;
    generate(&kms, NODE_A, "key-a", json!({})).await;
    decrypt(
        &kms,
        NODE_B,
        &generated["CiphertextBlob"],
        "key-a",
        json!({}),
    )
    .await;
    kms.disable_key("key-a");
    decrypt(
        &kms,
        NODE_B,
        &generated["CiphertextBlob"],
        "key-a",
        json!({}),
    )
    .await;

    assert_eq!(kms.requests(NODE_A, KmsOperation::GenerateDataKey), 2);
    assert_eq!(kms.requests(NODE_A, KmsOperation::Decrypt), 0);
    assert_eq!(kms.requests(NODE_B, KmsOperation::GenerateDataKey), 0);
    assert_eq!(kms.requests(NODE_B, KmsOperation::Decrypt), 2);
    assert_eq!(kms.total_requests(KmsOperation::GenerateDataKey), 2);
    assert_eq!(kms.total_requests(KmsOperation::Decrypt), 2);
}

#[tokio::test]
async fn a_request_without_a_credential_is_counted_under_no_caller() {
    let kms = FakeKms::start().await;
    kms.create_key("key-a");

    let reply = reqwest::Client::new()
        .post(kms.endpoint())
        .header("X-Amz-Target", "TrentService.GenerateDataKey")
        .body(json!({"KeyId": "key-a", "KeySpec": "AES_256"}).to_string())
        .send()
        .await
        .expect("the fake answers");

    assert_eq!(reply.status(), StatusCode::OK);
    assert_eq!(kms.requests("", KmsOperation::GenerateDataKey), 1);
}

#[tokio::test]
async fn a_request_that_is_hung_up_on_gets_no_answer_and_is_counted_and_the_next_is_served() {
    let kms = FakeKms::start().await;
    kms.create_key("key-a");
    kms.hang_up_next(1);
    let client = reqwest::Client::new();
    let send = |client: &reqwest::Client| {
        client
            .post(kms.endpoint())
            .header("X-Amz-Target", "TrentService.GenerateDataKey")
            .body(json!({"KeyId": "key-a", "KeySpec": "AES_256"}).to_string())
            .send()
    };

    let first = send(&client).await;
    let second = send(&client).await;

    assert!(first.is_err());
    assert_eq!(second.expect("served").status(), StatusCode::OK);
    assert_eq!(kms.requests("", KmsOperation::GenerateDataKey), 2);
}

const ARN_A: &str = "arn:aws:kms:fake:000000000000:key/key-a";
const ARN_B: &str = "arn:aws:kms:fake:000000000000:key/key-b";

#[tokio::test]
async fn an_alias_names_the_key_it_points_to_and_the_answer_names_the_key_by_its_arn() {
    let kms = FakeKms::start().await;
    kms.create_key("key-a");
    kms.create_key("key-b");
    kms.create_alias("alias/main", "key-a");
    let context = json!({"ostrel:tenant": "acme"});

    let (status, generated) = generate(&kms, NODE_A, "alias/main", context.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(generated["KeyId"], ARN_A);
    let blob = &generated["CiphertextBlob"];

    let (by_alias, _) = decrypt(&kms, NODE_A, blob, "alias/main", context.clone()).await;
    let (by_arn, opened) = decrypt(&kms, NODE_A, blob, ARN_A, context.clone()).await;
    let (by_id, _) = decrypt(&kms, NODE_A, blob, "key-a", context.clone()).await;
    kms.repoint_alias("alias/main", "key-b");
    let (alias_moved, refusal) = decrypt(&kms, NODE_A, blob, "alias/main", context.clone()).await;
    let (arn_after, _) = decrypt(&kms, NODE_A, blob, ARN_A, context.clone()).await;
    let (other_arn, _) = decrypt(&kms, NODE_A, blob, ARN_B, context).await;

    assert_eq!(
        [by_alias, by_arn, by_id, arn_after],
        [StatusCode::OK; 4],
        "the key, its arn and the alias it is under name the key"
    );
    assert_eq!(opened["KeyId"], ARN_A);
    assert_eq!(alias_moved, StatusCode::BAD_REQUEST);
    assert_eq!(refusal["__type"], "IncorrectKeyException");
    assert_eq!(other_arn, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn an_alias_that_points_nowhere_is_a_key_that_does_not_exist() {
    let kms = FakeKms::start().await;

    let (status, refusal) = generate(&kms, NODE_A, "alias/none", json!({})).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refusal["__type"], "NotFoundException");
}

#[tokio::test]
async fn a_failure_the_fake_is_told_to_make_is_answered_with_its_status_and_kind_for_that_many_requests()
 {
    let kms = FakeKms::start().await;
    kms.create_key("key-a");
    kms.fail_next(500, "InternalFailure", 2);

    let (first, refusal) = generate(&kms, NODE_A, "key-a", json!({})).await;
    let (second, _) = generate(&kms, NODE_A, "key-a", json!({})).await;
    let (third, _) = generate(&kms, NODE_A, "key-a", json!({})).await;

    assert_eq!(
        [first, second, third],
        [
            StatusCode::INTERNAL_SERVER_ERROR,
            StatusCode::INTERNAL_SERVER_ERROR,
            StatusCode::OK
        ]
    );
    assert_eq!(refusal["__type"], "InternalFailure");
    assert_eq!(kms.requests(NODE_A, KmsOperation::GenerateDataKey), 3);
}

#[tokio::test]
async fn a_stalled_request_is_read_and_never_answered_and_the_next_is_served() {
    let kms = FakeKms::start().await;
    kms.create_key("key-a");
    kms.stall_next(1);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(300))
        .build()
        .expect("a client");
    let send = |client: &reqwest::Client| {
        client
            .post(kms.endpoint())
            .header("X-Amz-Target", "TrentService.GenerateDataKey")
            .body(json!({"KeyId": "key-a", "KeySpec": "AES_256"}).to_string())
            .send()
    };

    let first = send(&client).await;
    kms.until_stalled().await;
    let second = send(&client).await;

    assert!(first.expect_err("no answer").is_timeout());
    assert_eq!(second.expect("served").status(), StatusCode::OK);
    assert_eq!(kms.requests("", KmsOperation::GenerateDataKey), 2);
}
