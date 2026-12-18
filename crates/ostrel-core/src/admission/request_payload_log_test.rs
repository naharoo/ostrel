use super::mod_test::{
    Fixture, header_key, keyed_fixture_of, pipeline, reservation_message, script_attach_to_running,
};
use super::*;
use crate::test_support::logging;

const PAYLOAD_CONTRACT: &str = r"
message Reservation { string reservation_id = 1; string sku = 2; }
message Stamped { string sku = 1; }
service Keyed {
  rpc Quiet(Reservation) returns (Stamped);
  rpc Loud(Reservation) returns (Stamped) { option (ostrel.op) = { log_payloads: true }; }
  rpc LoudWatch(Reservation) returns (stream Stamped) { option (ostrel.op) = { log_payloads: true }; }
  rpc LoudUpload(stream Reservation) returns (Stamped) { option (ostrel.op) = { log_payloads: true }; }
  rpc LoudChat(stream Reservation) returns (stream Stamped) { option (ostrel.op) = { log_payloads: true }; }
  rpc QuietChat(stream Reservation) returns (stream Stamped);
  rpc LoudKeyed(Reservation) returns (Stamped) {
    option (ostrel.op) = { log_payloads: true idempotency: { key_header: true } };
  }
}
";

const CALLERS_TRACEPARENT: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
const REQUEST_LINE: &str = "the request payload of a call";
const FIRST_ITEM_LINE: &str = "the first item of the request stream of a call";

async fn fixture_of(op: &str) -> Fixture {
    let mut fixture = keyed_fixture_of(
        PAYLOAD_CONTRACT,
        op,
        prost::Message::encode_to_vec(&reservation_message("r-1")),
    )
    .await;
    fixture.request.trace = TraceContext {
        traceparent: CALLERS_TRACEPARENT.to_owned(),
        ..TraceContext::default()
    };
    fixture
}

#[tokio::test(flavor = "current_thread")]
async fn an_op_that_logs_payloads_writes_its_request_as_json_in_the_context_of_its_call() {
    let (logs, _guard) = logging();
    let fixture = fixture_of("Loud").await;

    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    let call_span = fixture
        .backend
        .call(&admitted.call_id)
        .await
        .unwrap()
        .unwrap()
        .span_id;
    let lines = logs.lines_with(REQUEST_LINE);
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line = &lines[0];
    for expected in [
        "DEBUG".to_owned(),
        format!("call_id={}", admitted.call_id),
        "op=acme.orders.v1.Keyed/Loud".to_owned(),
        "client_id=\"orders-app\"".to_owned(),
        "trace_id=4bf92f3577b34da6a3ce929d0e0e4736".to_owned(),
        format!("span_id={call_span}"),
        r#"json={"reservationId":"r-1","sku":"A-1"}"#.to_owned(),
    ] {
        assert!(line.contains(&expected), "{expected} is not in {line}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_call_that_joins_the_call_of_its_key_writes_no_second_request_line() {
    let (logs, _guard) = logging();
    let mut fixture = fixture_of("LoudKeyed").await;
    header_key(&mut fixture, "k-1");

    let first = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the first call is admitted");
    script_attach_to_running(&fixture, first.call_id);
    let second = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the duplicate is admitted");

    assert_eq!(
        second.call_id, first.call_id,
        "the duplicate joined the call"
    );
    let lines = logs.lines_with(REQUEST_LINE);
    assert_eq!(lines.len(), 1, "only the call that was created: {lines:?}");
}

#[tokio::test(flavor = "current_thread")]
async fn an_op_without_the_flag_writes_no_payload_line() {
    let (logs, _guard) = logging();
    let fixture = fixture_of("Quiet").await;

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    assert_eq!(logs.lines_with(REQUEST_LINE), Vec::<String>::new());
}

#[tokio::test(flavor = "current_thread")]
async fn a_call_the_admission_refused_has_no_payload_line() {
    let (logs, _guard) = logging();
    let mut fixture = fixture_of("Loud").await;
    fixture.request.payload = Some(vec![0xff, 0xff, 0xff]);

    let refused = pipeline(&fixture).admit(fixture.request.clone()).await;

    assert!(refused.is_err());
    assert_eq!(logs.lines_with(REQUEST_LINE), Vec::<String>::new());
}

#[tokio::test(flavor = "current_thread")]
async fn no_token_and_no_metadata_value_is_in_any_line_of_a_call_that_logs_payloads() {
    let (logs, _guard) = logging();
    let mut fixture = fixture_of("Loud").await;
    fixture.request.metadata.insert(
        "x-acme-planted".to_owned(),
        "PLANTED-METADATA-VALUE".to_owned(),
    );
    let token = fixture
        .request
        .client_token
        .clone()
        .expect("a client token");

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    let everything = logs.lines_with("");
    assert!(
        everything.iter().any(|line| line.contains(REQUEST_LINE)),
        "the payload line was written: {everything:?}"
    );
    for line in &everything {
        assert!(!line.contains(&token), "{line}");
        assert!(!line.contains("PLANTED-METADATA-VALUE"), "{line}");
    }
}

#[tokio::test(flavor = "current_thread")]
async fn the_request_of_an_op_that_streams_its_response_is_logged_like_a_unary_request() {
    let (logs, _guard) = logging();
    let mut fixture = fixture_of("LoudWatch").await;
    fixture.request.streams = StreamsCapability::Listed;

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    let lines = logs.lines_with(REQUEST_LINE);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains(r#"json={"reservationId":"r-1","sku":"A-1"}"#),
        "{}",
        lines[0]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn the_first_item_of_a_stream_a_caller_sends_is_logged_as_an_item_and_not_as_a_request() {
    for op in ["LoudUpload", "LoudChat"] {
        let (logs, _guard) = logging();
        let mut fixture = fixture_of(op).await;
        fixture.request.streams = StreamsCapability::Listed;

        let admitted = pipeline(&fixture)
            .admit(fixture.request.clone())
            .await
            .expect("the call is admitted");

        assert_eq!(logs.lines_with(REQUEST_LINE), Vec::<String>::new(), "{op}");
        let lines = logs.lines_with(FIRST_ITEM_LINE);
        assert_eq!(lines.len(), 1, "{op}: {lines:?}");
        for expected in [
            "DEBUG".to_owned(),
            format!("call_id={}", admitted.call_id),
            format!("op=acme.orders.v1.Keyed/{op}"),
            "client_id=\"orders-app\"".to_owned(),
            "trace_id=4bf92f3577b34da6a3ce929d0e0e4736".to_owned(),
            r#"json={"reservationId":"r-1","sku":"A-1"}"#.to_owned(),
        ] {
            assert!(
                lines[0].contains(&expected),
                "{op}: {expected} is not in {}",
                lines[0]
            );
        }
    }
}

fn reservation_item() -> Vec<u8> {
    prost::Message::encode_to_vec(&reservation_message("r-1"))
}

#[tokio::test(flavor = "current_thread")]
async fn the_first_item_a_caller_sends_after_a_header_without_it_is_logged_when_the_judge_takes_it()
{
    for op in ["LoudUpload", "LoudChat"] {
        let (logs, _guard) = logging();
        let mut fixture = fixture_of(op).await;
        fixture.request.streams = StreamsCapability::Listed;
        fixture.request.payload = None;
        let admitted = pipeline(&fixture)
            .admit(fixture.request.clone())
            .await
            .expect("the call is admitted");
        let mut judge = admitted.up_judge.expect("the caller sends items");
        assert_eq!(
            logs.lines_with(FIRST_ITEM_LINE),
            Vec::<String>::new(),
            "{op}"
        );

        judge
            .judge(&reservation_item())
            .expect("the first item passes");
        judge
            .judge(&reservation_item())
            .expect("the second item passes");

        let lines = logs.lines_with(FIRST_ITEM_LINE);
        assert_eq!(lines.len(), 1, "{op}: {lines:?}");
        for expected in [
            "DEBUG".to_owned(),
            format!("call_id={}", admitted.call_id),
            format!("op=acme.orders.v1.Keyed/{op}"),
            "client_id=\"orders-app\"".to_owned(),
            "trace_id=4bf92f3577b34da6a3ce929d0e0e4736".to_owned(),
            r#"json={"reservationId":"r-1","sku":"A-1"}"#.to_owned(),
        ] {
            assert!(
                lines[0].contains(&expected),
                "{op}: {expected} is not in {}",
                lines[0]
            );
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn the_first_item_a_header_carried_is_logged_once_and_not_again_by_the_judge() {
    let (logs, _guard) = logging();
    let mut fixture = fixture_of("LoudChat").await;
    fixture.request.streams = StreamsCapability::Listed;
    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");
    let mut judge = admitted.up_judge.expect("the caller sends items");

    judge
        .judge(&reservation_item())
        .expect("the next item passes");

    assert_eq!(logs.lines_with(FIRST_ITEM_LINE).len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn the_first_item_of_an_op_without_the_flag_is_logged_by_no_line_when_the_judge_takes_it() {
    let (logs, _guard) = logging();
    let mut fixture = fixture_of("QuietChat").await;
    fixture.request.streams = StreamsCapability::Listed;
    fixture.request.payload = None;
    let admitted = pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");
    let mut judge = admitted.up_judge.expect("the caller sends items");

    judge
        .judge(&reservation_item())
        .expect("the first item passes");

    let everything = logs.lines_with("");
    assert!(
        everything
            .iter()
            .all(|line| !line.contains("reservationId") && !line.contains("first item")),
        "no line shows the item: {everything:?}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn the_first_item_of_a_stream_of_an_op_without_the_flag_is_logged_by_no_line() {
    let (logs, _guard) = logging();
    let mut fixture = fixture_of("QuietChat").await;
    fixture.request.streams = StreamsCapability::Listed;

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    let everything = logs.lines_with("");
    assert!(
        everything
            .iter()
            .all(|line| !line.contains("reservationId") && !line.contains("first item")),
        "no line shows the item: {everything:?}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn a_request_over_the_wire_bound_is_logged_as_its_size_and_one_under_it_is_cut() {
    for (sku_len, expected) in [
        (
            70_000,
            "[a payload of 70009 bytes, too large to show]".to_owned(),
        ),
        (60_000, "… [cut: 60009 bytes of protobuf]".to_owned()),
    ] {
        let (logs, _guard) = logging();
        let mut message = reservation_message("r-1");
        message.set_field_by_name("sku", prost_reflect::Value::String("a".repeat(sku_len)));
        let mut fixture = fixture_of("Loud").await;
        fixture.request.payload = Some(prost::Message::encode_to_vec(&message));

        pipeline(&fixture)
            .admit(fixture.request.clone())
            .await
            .expect("the call is admitted");

        let lines = logs.lines_with(REQUEST_LINE);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].contains(&expected),
            "{expected} is not in {}",
            lines[0]
                .chars()
                .rev()
                .take(120)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>()
        );
        assert!(
            lines[0].len() < 6 * 1024,
            "the line is cut: {} bytes",
            lines[0].len()
        );
    }
}
