use axum::http::{HeaderMap, HeaderValue};

use super::*;

fn with(name: &header::HeaderName, values: &[&str]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for value in values {
        map.append(name.clone(), HeaderValue::from_str(value).unwrap());
    }
    map
}

fn content_type(value: &str) -> Result<PayloadForm, NegotiationRefused> {
    request_form(&with(&header::CONTENT_TYPE, &[value]))
}

fn accept(values: &[&str], request: PayloadForm) -> Result<ResponseForm, NegotiationRefused> {
    response_form(&with(&header::ACCEPT, values), request)
}

#[test]
fn a_missing_or_empty_content_type_means_json() {
    assert_eq!(request_form(&HeaderMap::new()), Ok(PayloadForm::Json));
    assert_eq!(content_type(""), Ok(PayloadForm::Json));
    assert_eq!(content_type("  "), Ok(PayloadForm::Json));
}

#[test]
fn the_three_content_types_the_edge_reads_are_read_in_any_case() {
    assert_eq!(content_type("application/json"), Ok(PayloadForm::Json));
    assert_eq!(content_type("Application/JSON"), Ok(PayloadForm::Json));
    assert_eq!(
        content_type("application/x-protobuf"),
        Ok(PayloadForm::Protobuf)
    );
    assert_eq!(
        content_type("application/protobuf"),
        Ok(PayloadForm::Protobuf)
    );
}

#[test]
fn utf_8_is_the_one_charset_and_any_other_is_an_unsupported_content_type() {
    for ok in [
        "application/json; charset=utf-8",
        "application/json;charset=UTF-8",
        "application/json; charset=\"utf-8\"",
    ] {
        assert_eq!(content_type(ok), Ok(PayloadForm::Json), "{ok}");
    }
    for bad in [
        "application/json; charset=iso-8859-1",
        "application/json; charset=utf-16",
        "application/x-protobuf; charset=latin1",
        "application/json; charset=utf-8; charset=ascii",
    ] {
        assert_eq!(
            content_type(bad),
            Err(NegotiationRefused::ContentType(bad.to_owned())),
            "{bad}"
        );
    }
}

#[test]
fn any_other_content_type_is_unsupported_and_carries_its_detail_code() {
    for bad in [
        "text/plain",
        "application/xml",
        "application/jsonx",
        "json",
        "multipart/form-data",
    ] {
        let refused = content_type(bad).unwrap_err();
        assert_eq!(
            refused,
            NegotiationRefused::ContentType(bad.to_owned()),
            "{bad}"
        );
        assert_eq!(refused.detail_code(), "CONTENT_TYPE_UNSUPPORTED");
    }
}

#[test]
fn a_content_type_that_is_not_text_is_unsupported() {
    let mut map = HeaderMap::new();
    map.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_bytes(&[0xff]).unwrap(),
    );

    assert!(matches!(
        request_form(&map),
        Err(NegotiationRefused::ContentType(_))
    ));
}

#[test]
fn a_missing_accept_or_a_wildcard_follows_the_request() {
    for request in [PayloadForm::Json, PayloadForm::Protobuf] {
        let expected = if request == PayloadForm::Json {
            ResponseForm::Json
        } else {
            ResponseForm::Protobuf
        };
        assert_eq!(response_form(&HeaderMap::new(), request), Ok(expected));
        assert_eq!(accept(&["*/*"], request), Ok(expected));
        assert_eq!(accept(&["application/*"], request), Ok(expected));
    }
}

#[test]
fn each_media_type_the_edge_writes_is_chosen_by_name() {
    assert_eq!(
        accept(&["application/json"], PayloadForm::Protobuf),
        Ok(ResponseForm::Json)
    );
    assert_eq!(
        accept(&["application/x-protobuf"], PayloadForm::Json),
        Ok(ResponseForm::Protobuf)
    );
    assert_eq!(
        accept(&["application/protobuf"], PayloadForm::Json),
        Ok(ResponseForm::Protobuf)
    );
    assert_eq!(
        accept(&["text/event-stream"], PayloadForm::Json),
        Ok(ResponseForm::EventStream)
    );
}

#[test]
fn the_best_quality_wins_and_the_first_listed_wins_a_tie() {
    assert_eq!(
        accept(
            &["application/json;q=0.5, text/event-stream"],
            PayloadForm::Json
        ),
        Ok(ResponseForm::EventStream)
    );
    assert_eq!(
        accept(&["text/event-stream, application/json"], PayloadForm::Json),
        Ok(ResponseForm::EventStream)
    );
    assert_eq!(
        accept(&["application/json, text/event-stream"], PayloadForm::Json),
        Ok(ResponseForm::Json)
    );
    assert_eq!(
        accept(
            &["application/json;q=0.2", "application/x-protobuf;q=0.3"],
            PayloadForm::Json
        ),
        Ok(ResponseForm::Protobuf)
    );
}

#[test]
fn a_media_type_of_quality_zero_is_not_acceptable() {
    assert_eq!(
        accept(
            &["application/json;q=0, application/x-protobuf"],
            PayloadForm::Json
        ),
        Ok(ResponseForm::Protobuf)
    );
    assert_eq!(
        accept(&["application/json;q=0"], PayloadForm::Json),
        Err(NegotiationRefused::Accept)
    );
}

#[test]
fn a_quality_that_is_not_a_number_from_zero_to_one_makes_the_type_unacceptable() {
    for bad in [
        "application/json;q=abc",
        "application/json;q=1.5",
        "application/json;q=-1",
    ] {
        assert_eq!(
            accept(&[bad], PayloadForm::Json),
            Err(NegotiationRefused::Accept),
            "{bad}"
        );
    }
}

#[test]
fn an_accept_that_lists_nothing_the_edge_writes_is_refused_with_its_detail_code() {
    for bad in ["text/html", "application/xml, text/plain", "image/png;q=1"] {
        let refused = accept(&[bad], PayloadForm::Json).unwrap_err();
        assert_eq!(refused, NegotiationRefused::Accept, "{bad}");
        assert_eq!(refused.detail_code(), "ACCEPT_UNSUPPORTED");
    }
}

#[test]
fn a_wildcard_does_not_outrank_a_named_type_of_the_same_quality_listed_before_it() {
    assert_eq!(
        accept(&["text/event-stream, */*"], PayloadForm::Json),
        Ok(ResponseForm::EventStream)
    );
    assert_eq!(
        accept(&["*/*;q=0.1, text/event-stream;q=0.9"], PayloadForm::Json),
        Ok(ResponseForm::EventStream)
    );
}

#[test]
fn a_quality_is_zero_or_one_with_at_most_three_decimals() {
    for (quality, acceptable) in [
        ("0.001", true),
        ("0.5", true),
        ("0.500", true),
        ("1", true),
        ("1.000", true),
        ("0", false),
        ("0.0005", false),
        ("1.001", false),
        ("2", false),
        (".5", false),
        ("0.5x", false),
        ("", false),
    ] {
        let header = format!("application/json;q={quality}");
        assert_eq!(
            accept(&[header.as_str()], PayloadForm::Protobuf).is_ok(),
            acceptable,
            "q={quality}"
        );
    }
}

fn headers_accepting(values: &[&str]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for value in values {
        headers.append(header::ACCEPT, value.parse().expect("a header value"));
    }
    headers
}

#[test]
fn a_call_is_followed_as_events_where_accept_is_missing_a_wildcard_or_the_event_stream_itself() {
    for accepted in [
        &[][..],
        &["*/*"],
        &["text/*"],
        &["text/event-stream"],
        &["application/json, text/event-stream;q=0.1"],
        &["application/json", "text/event-stream"],
        &["*/*;q=0, text/event-stream"],
        &["text/*;q=0, text/event-stream"],
        &["text/*;q=0, text/event-stream, */*;q=0"],
    ] {
        assert!(
            accepts_event_stream(&headers_accepting(accepted)),
            "{accepted:?}"
        );
    }
}

#[test]
fn a_call_is_not_followed_as_events_where_accept_names_other_media_types_or_refuses_the_event_stream()
 {
    for refused in [
        &["application/json"][..],
        &["application/x-protobuf"],
        &["application/*"],
        &["text/event-stream;q=0"],
        &["text/event-stream;q=0, application/json"],
        &["text/plain"],
        &["text/event-stream;q=0, */*"],
        &["text/event-stream;q=0, text/*"],
        &["text/event-stream;q=0", "*/*"],
        &["text/*;q=0, */*"],
        &["*/*;q=0"],
    ] {
        assert!(
            !accepts_event_stream(&headers_accepting(refused)),
            "{refused:?}"
        );
    }
}
