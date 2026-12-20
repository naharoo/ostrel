use std::num::NonZeroU64;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ostrel_backend::types::{Admission, DedupRecordState, Made};
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, OutcomeCode, TraceContext};
use ostrel_proto::ostrel::internal::v1::{
    TraceUserAttribute, TraceUserAttributes, trace_user_attribute,
};

use super::mod_test::{
    Fixture, fixture, pipeline, script_admission, shared_request, start, user_fixture,
};
use super::*;
use crate::call_log::LogTrace;
use crate::span_id_draw::SpanIdDraw;
use crate::spans::{
    RecordingSpans, SampleRatio, SpanAttribute, SpanDetail, SpanKind, SpanLink, SpanStatus,
};
use crate::test_backend::FakeCall;
use crate::test_support::{CREATE, access_token, system_time};
use crate::trace_context::{SAMPLED, TraceId, TraceParent};

const CALLERS_TRACE: &str = "4bf92f3577b34da6a3ce929d0e0e4736";
const CALLERS_SPAN: &str = "00f067aa0ba902b7";

fn ratio(ratio: f64) -> SampleRatio {
    SampleRatio::try_from(ratio).expect("the test ratio is valid")
}

fn describing<'a>(
    pipeline: AdmissionPipeline<'a>,
    spans: &RecordingSpans,
    detail: SpanDetail,
) -> AdmissionPipeline<'a> {
    describing_at(pipeline, spans, detail, ratio(0.0))
}

fn describing_at<'a>(
    pipeline: AdmissionPipeline<'a>,
    spans: &RecordingSpans,
    detail: SpanDetail,
    sampling: SampleRatio,
) -> AdmissionPipeline<'a> {
    pipeline.describing_admissions_by(AdmitSpans::new(Arc::new(spans.clone()), detail, sampling))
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
    assert!(span.attributes.iter().any(
        |attribute| matches!(attribute, SpanAttribute::ClientId(id) if id.as_str() == "orders-app")
    ));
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

    fixture.backend.take_calls();
    let second = describing(pipeline(&fixture), &spans, SpanDetail::default())
        .admit(first_request)
        .await
        .expect("the duplicate is attached");

    assert!(second.attached);
    let reads = fixture
        .backend
        .take_calls()
        .into_iter()
        .filter(|call| matches!(call, FakeCall::Call { call_id } if *call_id == first.call_id))
        .count();
    assert_eq!(
        reads, 1,
        "the joined call's record is read once for the admission"
    );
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

#[tokio::test]
async fn an_admitted_call_logs_in_the_callers_trace_under_the_span_stored_with_the_call() {
    let mut fixture = fixture().await;
    fixture.request.trace = traced();

    let admitted = describing(
        pipeline(&fixture),
        &RecordingSpans::default(),
        SpanDetail::default(),
    )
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
    assert_eq!(
        admitted.log_trace,
        Some(LogTrace {
            trace_id: TraceId::from_traceparent(&traced().traceparent).unwrap(),
            call_span,
        })
    );
}

#[tokio::test]
async fn a_call_whose_caller_named_no_trace_logs_in_the_trace_the_node_started() {
    let fixture = fixture().await;
    let spans = RecordingSpans::default();

    let admitted = describing(pipeline(&fixture), &spans, SpanDetail::default())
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
    let started = spans.taken().remove(0);
    assert_eq!(
        admitted.log_trace,
        Some(LogTrace {
            trace_id: started.trace_id,
            call_span,
        })
    );
}

#[tokio::test]
async fn a_duplicate_logs_under_the_span_of_the_call_it_joined() {
    let (fixture, first_request) = shared_request("orders-app").await;
    let spans = RecordingSpans::default();
    let first = describing(pipeline(&fixture), &spans, SpanDetail::default())
        .admit(AdmissionRequest {
            trace: traced(),
            ..first_request.clone()
        })
        .await
        .expect("the first call is admitted");
    script_admission(
        &fixture,
        Admission::Attached {
            call_id: first.call_id,
            record_state: DedupRecordState::InFlight,
            made: Made::New,
        },
    );

    let second = describing(pipeline(&fixture), &spans, SpanDetail::default())
        .admit(first_request)
        .await
        .expect("the duplicate is attached");

    assert!(second.attached);
    assert_eq!(second.log_trace, first.log_trace);
    assert_ne!(second.log_trace, None);
}

/// A trace the node starts whose low half is `low`: the span id of the admission is drawn first, then the two
/// halves of the trace id.
fn admitting_in_trace_with_low_half(low: u64) -> impl Fn(NonZeroU64) -> u64 + Sync {
    let draws = AtomicUsize::new(0);
    move |_bound| {
        let numbers = [6, 8, low.wrapping_sub(1)];
        numbers[draws.fetch_add(1, Ordering::SeqCst) % numbers.len()]
    }
}

async fn flags_of_a_rootless_call(sampling: f64, low_half: u64) -> (u8, u8) {
    let mut fixture = fixture().await;
    fixture.request.trace = TraceContext::default();
    let spans = RecordingSpans::default();
    let below = admitting_in_trace_with_low_half(low_half);
    describing_at(
        pipeline(&fixture).drawing_span_ids_by(SpanIdDraw { below: &below }),
        &spans,
        SpanDetail::default(),
        ratio(sampling),
    )
    .admit(fixture.request.clone())
    .await
    .expect("the call is admitted");
    let stored = fixture.backend.admitted().remove(0).0.record.trace.unwrap();
    (
        spans.taken().remove(0).trace_flags,
        TraceParent::parse(&stored.traceparent).unwrap().flags,
    )
}

#[tokio::test]
async fn a_trace_the_node_starts_is_sampled_when_its_id_falls_below_the_ratio_and_the_call_is_stored_so()
 {
    assert_eq!(
        flags_of_a_rootless_call(0.5, 0x7fff_ffff_0000_0000).await,
        (SAMPLED, SAMPLED)
    );
}

#[tokio::test]
async fn a_trace_the_node_starts_is_not_sampled_when_its_id_is_at_or_above_the_ratio() {
    assert_eq!(
        flags_of_a_rootless_call(0.5, 0x8000_0000_0000_0000).await,
        (0, 0)
    );
}

#[tokio::test]
async fn a_ratio_of_one_samples_every_trace_the_node_starts_and_a_ratio_of_zero_none() {
    for low_half in [1, u64::MAX] {
        assert_eq!(
            flags_of_a_rootless_call(1.0, low_half).await,
            (SAMPLED, SAMPLED),
            "{low_half:#x}"
        );
        assert_eq!(
            flags_of_a_rootless_call(0.0, low_half).await,
            (0, 0),
            "{low_half:#x}"
        );
    }
}

#[tokio::test]
async fn a_caller_that_named_a_trace_decides_whether_it_is_sampled_whatever_the_ratio() {
    for (flags, sampling, expected) in [("00", 1.0, 0), ("01", 0.0, SAMPLED)] {
        let mut fixture = fixture().await;
        fixture.request.trace = TraceContext {
            traceparent: format!("00-{CALLERS_TRACE}-{CALLERS_SPAN}-{flags}"),
            ..TraceContext::default()
        };
        let spans = RecordingSpans::default();
        describing_at(
            pipeline(&fixture),
            &spans,
            SpanDetail::default(),
            ratio(sampling),
        )
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");
        let stored = fixture.backend.admitted().remove(0).0.record.trace.unwrap();
        assert_eq!(
            (
                spans.taken().remove(0).trace_flags,
                TraceParent::parse(&stored.traceparent).unwrap().flags
            ),
            (expected, expected),
            "flags {flags}"
        );
    }
}

#[tokio::test]
async fn a_refusal_after_the_caller_was_identified_names_the_client_on_its_span() {
    let mut fixture = fixture().await;
    fixture.request.trace = traced();
    let spans = RecordingSpans::default();
    let mut unknown = fixture.request.clone();
    unknown.op = "acme.nobody.v1.Minted/Name".to_owned();
    let mut invalid = fixture.request.clone();
    invalid.payload = Some(vec![0xff, 0xff, 0xff]);

    for request in [unknown, invalid] {
        describing(pipeline(&fixture), &spans, SpanDetail::default())
            .admit(request)
            .await
            .expect_err("the admission is refused");
    }

    for span in spans.taken() {
        assert!(
            span.attributes.iter().any(
                |attribute| matches!(attribute, SpanAttribute::ClientId(id) if id.as_str() == "orders-app")
            ),
            "{span:?}"
        );
    }
}

fn listing(names: &[&str]) -> SpanDetail {
    SpanDetail {
        include_tenant: false,
        user_attributes: names.iter().map(|name| (*name).to_owned()).collect(),
    }
}

fn stored_user_attributes(fixture: &Fixture) -> Option<TraceUserAttributes> {
    fixture
        .backend
        .admitted()
        .remove(0)
        .0
        .record
        .trace_user_attributes
}

fn text(name: &str, value: &str) -> TraceUserAttribute {
    TraceUserAttribute {
        name: name.to_owned(),
        value: Some(trace_user_attribute::Value::Text(value.to_owned())),
    }
}

#[tokio::test]
async fn the_listed_attributes_of_the_user_are_stored_with_the_call_in_the_listed_order() {
    let mut fixture = user_fixture(&access_token("orders-app", system_time(start()))).await;
    fixture.request.trace = traced();
    let spans = RecordingSpans::default();

    describing(
        pipeline(&fixture),
        &spans,
        listing(&["issuer", "absent", "subject"]),
    )
    .admit(fixture.request.clone())
    .await
    .expect("the call is admitted");

    assert_eq!(
        stored_user_attributes(&fixture),
        Some(TraceUserAttributes {
            entries: vec![
                text("issuer", "https://ostrel.internal.acme.com"),
                text("subject", "orders-app"),
            ],
        }),
        "only what is listed and the user has, as the span shows it"
    );
}

#[tokio::test]
async fn a_call_whose_trace_is_not_sampled_stores_no_attribute_of_the_user_whatever_is_listed() {
    let mut fixture = user_fixture(&access_token("orders-app", system_time(start()))).await;
    fixture.request.trace = TraceContext {
        traceparent: format!("00-{CALLERS_TRACE}-{CALLERS_SPAN}-00"),
        ..traced()
    };
    let spans = RecordingSpans::default();

    describing(pipeline(&fixture), &spans, listing(&["issuer", "subject"]))
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    assert_eq!(stored_user_attributes(&fixture), None);
}

#[tokio::test]
async fn an_empty_list_stores_no_attribute_of_the_user_at_all() {
    let fixture = user_fixture(&access_token("orders-app", system_time(start()))).await;
    let spans = RecordingSpans::default();

    describing(pipeline(&fixture), &spans, listing(&[]))
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    assert_eq!(stored_user_attributes(&fixture), None);
}

#[tokio::test]
async fn a_list_that_names_nothing_the_user_has_stores_no_attribute_of_the_user() {
    let fixture = user_fixture(&access_token("orders-app", system_time(start()))).await;
    let spans = RecordingSpans::default();

    describing(pipeline(&fixture), &spans, listing(&["absent"]))
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    assert_eq!(stored_user_attributes(&fixture), None);
}

#[tokio::test]
async fn a_node_that_describes_no_admission_stores_no_attribute_of_the_user() {
    let fixture = user_fixture(&access_token("orders-app", system_time(start()))).await;

    pipeline(&fixture)
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

    assert_eq!(stored_user_attributes(&fixture), None);
}

#[tokio::test]
async fn a_call_of_no_tenant_has_no_tenant_attribute_on_its_admission_span_and_one_with_a_tenant_has_it()
 {
    for (expression, tenant) in [("''", None), ("'acme'", Some("acme"))] {
        let fixture = fixture().await;
        let tenancy = ostrel_config::TenancyConfig {
            tenant: ostrel_config::CelExpression::new(expression),
        };
        let auth = CallerAuth::new(
            crate::test_support::client_auth(),
            ostrel_auth::tenancy::TenantExpression::compile(
                &crate::test_support::cel_compiler(),
                &tenancy,
            )
            .expect("the tenancy compiles"),
            crate::test_support::authz_defaults(),
            ostrel_auth::user_auth::RefusalLog::silent(),
        );
        let spans = RecordingSpans::default();

        describing_by(
            &fixture,
            &auth,
            &spans,
            SpanDetail {
                include_tenant: true,
                user_attributes: Vec::new(),
            },
        )
        .admit(fixture.request.clone())
        .await
        .expect("the call is admitted");

        let seen: Vec<_> = spans.taken()[0]
            .attributes
            .iter()
            .filter_map(|attribute| {
                if let SpanAttribute::Tenant(tenant) = attribute {
                    Some(tenant.as_str().to_owned())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            seen,
            tenant.map(str::to_owned).into_iter().collect::<Vec<_>>(),
            "{expression}"
        );
    }
}

fn describing_by<'a>(
    fixture: &'a Fixture,
    auth: &CallerAuth,
    spans: &RecordingSpans,
    detail: SpanDetail,
) -> AdmissionPipeline<'a> {
    describing(
        mod_test::pipeline_authenticating_by(fixture, auth),
        spans,
        detail,
    )
}
