use std::sync::Arc;

use ostrel_backend::types::{Admission, DedupRecordState, Made};
use ostrel_proto::ostrel::gateway::v1::{ExchangePattern, OutcomeCode, TraceContext};

use super::mod_test::{fixture, pipeline, script_admission, shared_request};
use super::*;
use crate::spans::{RecordingSpans, SpanAttribute, SpanDetail, SpanKind, SpanLink, SpanStatus};
use crate::test_support::CREATE;
use crate::trace_context::TraceParent;

const CALLERS_TRACE: &str = "4bf92f3577b34da6a3ce929d0e0e4736";
const CALLERS_SPAN: &str = "00f067aa0ba902b7";

fn describing<'a>(
    pipeline: AdmissionPipeline<'a>,
    spans: &RecordingSpans,
    detail: SpanDetail,
) -> AdmissionPipeline<'a> {
    pipeline.describing_admissions_by(AdmitSpans::new(Arc::new(spans.clone()), detail))
}

fn traced() -> TraceContext {
    TraceContext {
        traceparent: format!("00-{CALLERS_TRACE}-{CALLERS_SPAN}-01"),
        tracestate: "vendor=1".to_owned(),
        baggage: "k=v".to_owned(),
    }
}

#[tokio::test]
async fn an_admitted_call_has_a_server_span_under_the_callers_span_and_the_call_is_stored_in_the_callers_trace()
 {
    let mut fixture = fixture().await;
    fixture.request.trace = traced();
    let spans = RecordingSpans::default();

    let admitted = describing(
        pipeline(&fixture),
        &spans,
        SpanDetail {
            include_tenant: true,
            user_attributes: Vec::new(),
        },
    )
    .admit(fixture.request.clone())
    .await
    .expect("the call is admitted");

    let taken = spans.taken();
    assert_eq!(taken.len(), 1, "{taken:?}");
    let span = &taken[0];
    assert_eq!(span.name, format!("ostrel.admit {CREATE}"));
    assert_eq!(span.kind, SpanKind::Server);
    assert_eq!(span.status, SpanStatus::Unset);
    let parent = TraceParent::parse(&traced().traceparent).unwrap();
    assert_eq!(span.trace_id, parent.trace_id);
    assert_eq!(span.parent_span_id, Some(parent.parent_id));
    assert_eq!(
        (span.trace_flags, span.trace_state.as_str()),
        (1, "vendor=1")
    );
    assert!(
        span.attributes
            .contains(&SpanAttribute::CallId(admitted.call_id))
    );
    assert!(span.attributes.contains(&SpanAttribute::ExchangePattern(
        ExchangePattern::RequestResponse
    )));
    assert!(
        span.attributes.iter().any(
            |attribute| matches!(attribute, SpanAttribute::ClientId(id) if id == "orders-app")
        )
    );
    assert!(
        span.attributes
            .iter()
            .any(|attribute| matches!(attribute, SpanAttribute::Tenant(_)))
    );
    assert_eq!(span.links, Vec::new());
    assert!(span.start <= span.end);
    let stored = fixture.backend.admitted().remove(0).0;
    assert_eq!(
        stored.record.trace,
        Some(traced()),
        "the caller's context is stored as it came"
    );
}

#[tokio::test]
async fn a_tenant_is_left_out_of_the_span_unless_the_config_includes_it() {
    let fixture = fixture().await;
    let spans = RecordingSpans::default();

    describing(pipeline(&fixture), &spans, SpanDetail::default())
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    let taken = spans.taken();
    assert!(
        taken[0]
            .attributes
            .iter()
            .all(|attribute| !matches!(attribute, SpanAttribute::Tenant(_)))
    );
}

#[tokio::test]
async fn a_call_whose_caller_named_no_trace_starts_one_whose_root_is_the_admission_and_stores_it() {
    for traceparent in ["", "not-a-traceparent"] {
        let mut fixture = fixture().await;
        fixture.request.trace = TraceContext {
            traceparent: traceparent.to_owned(),
            tracestate: "dropped=1".to_owned(),
            baggage: "k=v".to_owned(),
        };
        let spans = RecordingSpans::default();

        describing(pipeline(&fixture), &spans, SpanDetail::default())
            .admit(fixture.request.clone())
            .await
            .expect("the call is admitted");

        let span = spans.taken().remove(0);
        assert_eq!(span.parent_span_id, None, "{traceparent:?}");
        assert_eq!((span.trace_flags, span.trace_state.as_str()), (0, ""));
        let stored = fixture
            .backend
            .admitted()
            .remove(0)
            .0
            .record
            .trace
            .expect("the call keeps a trace");
        let parent = TraceParent::parse(&stored.traceparent).expect("the stored trace is valid");
        assert_eq!(
            (parent.trace_id, parent.parent_id),
            (span.trace_id, span.span_id),
            "{traceparent:?}"
        );
        assert_eq!(stored.baggage, "k=v");
    }
}

#[tokio::test]
async fn a_refused_admission_has_a_span_with_its_outcome_and_an_op_nobody_registered_is_not_named()
{
    let mut fixture = fixture().await;
    fixture.request.trace = traced();
    let spans = RecordingSpans::default();
    let mut unknown = fixture.request.clone();
    unknown.op = "acme.nobody.v1.Minted/Name".to_owned();
    let mut invalid = fixture.request.clone();
    invalid.payload = Some(vec![0xff, 0xff, 0xff]);

    describing(pipeline(&fixture), &spans, SpanDetail::default())
        .admit(unknown)
        .await
        .expect_err("an op nobody knows");
    describing(pipeline(&fixture), &spans, SpanDetail::default())
        .admit(invalid)
        .await
        .expect_err("a payload nobody can read");

    let taken = spans.taken();
    assert_eq!(taken.len(), 2);
    assert_eq!(taken[0].name, "ostrel.admit");
    assert!(
        taken[0]
            .attributes
            .iter()
            .all(|attribute| !matches!(attribute, SpanAttribute::Op(_) | SpanAttribute::CallId(_))),
        "{:?}",
        taken[0]
    );
    assert_eq!(taken[1].name, format!("ostrel.admit {CREATE}"));
    for span in &taken {
        assert_eq!(span.status, SpanStatus::Error);
        assert!(
            span.attributes
                .contains(&SpanAttribute::Outcome(OutcomeCode::Rejected)),
            "{span:?}"
        );
        assert!(
            span.attributes
                .iter()
                .all(|attribute| !matches!(attribute, SpanAttribute::CallId(_)))
        );
    }
}

#[tokio::test]
async fn an_attached_duplicate_has_its_own_admit_span_linked_to_the_span_of_the_call_it_joined() {
    let (fixture, first_request) = shared_request("orders-app").await;
    let spans = RecordingSpans::default();
    let first = describing(pipeline(&fixture), &spans, SpanDetail::default())
        .admit(AdmissionRequest {
            trace: traced(),
            ..first_request.clone()
        })
        .await
        .expect("the first call is admitted");
    let original = spans.taken().remove(0);
    script_admission(
        &fixture,
        Admission::Attached {
            call_id: first.call_id,
            record_state: DedupRecordState::InFlight,
            made: Made::New,
        },
    );
    let call_span = fixture
        .backend
        .call(&first.call_id)
        .await
        .unwrap()
        .unwrap()
        .span_id;

    let second = describing(pipeline(&fixture), &spans, SpanDetail::default())
        .admit(first_request)
        .await
        .expect("the duplicate is attached");

    assert!(second.attached);
    let attached = spans.taken().remove(0);
    assert_ne!(attached.span_id, original.span_id, "its own span");
    assert_eq!(
        attached.links,
        vec![SpanLink {
            trace_id: original.trace_id,
            span_id: call_span
        }]
    );
}
