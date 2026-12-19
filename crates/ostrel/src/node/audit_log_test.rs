use std::num::NonZeroU32;

use ostrel_backend::types::AuditFilter;
use ostrel_backend::{Backend, Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_gateway_proto::identifiers::Ts;

use super::*;
use crate::node::node_started::node_started;
use ostrel_gateway_proto::identifiers::NodeId;

const MINIMAL: &str = "cluster:\n  name: test\nbackend:\n  kind: memory\nlisteners:\n  - name: internal\n    kind: grpc\n    bind: 0.0.0.0:7700\n";

async fn started_with(yaml: &str) -> Vec<String> {
    let config = ClusterConfig::from_yaml(yaml).expect("the test config parses");
    let clock = Arc::new(ManualClock::new(
        Ts::try_from(1_767_225_600_000_000).unwrap(),
    ));
    let backend: &'static MemoryBackend = Box::leak(Box::new(MemoryBackend::new(
        Arc::clone(&clock) as Arc<dyn Clock>,
    )));
    let node_clock: &'static NodeClock = Box::leak(Box::new(
        NodeClock::sync(clock as Arc<dyn Clock>, backend)
            .await
            .unwrap(),
    ));
    let log = audit_log(&config, backend, node_clock);

    let canonical = ostrel_config::CanonicalConfig::of(&config).unwrap();
    log.record(node_started("1.2.3", &canonical, NodeId::generate()));
    log.finish(std::future::pending()).await;

    let page = backend
        .audit(
            AuditFilter::default(),
            ostrel_backend::types::Page {
                after: None,
                limit: NonZeroU32::new(10).unwrap(),
            },
        )
        .await
        .unwrap();
    page.items.into_iter().map(|event| event.action).collect()
}

#[tokio::test]
async fn a_memory_node_that_stores_in_the_backend_has_node_started_readable_through_the_backend() {
    assert_eq!(started_with(MINIMAL).await, vec!["node.started"]);
}

#[tokio::test]
async fn a_node_that_does_not_store_in_the_backend_appends_nothing() {
    let config = format!("{MINIMAL}audit:\n  store_in_backend: false\n");

    assert_eq!(started_with(&config).await, Vec::<String>::new());
}

#[tokio::test]
async fn the_log_of_a_node_reads_the_trace_of_the_call_a_late_record_is_about() {
    use ostrel_backend::types::NewCall;
    use ostrel_core::audit::{AuditAction, AuditActor, AuditEntry, AuditOutcome, AuditStorage};
    use ostrel_gateway_proto::identifiers::{CallId, OpId};
    use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};

    let config = ClusterConfig::from_yaml(MINIMAL).expect("the test config parses");
    let clock = Arc::new(ManualClock::new(
        Ts::try_from(1_767_225_600_000_000).unwrap(),
    ));
    let backend: &'static MemoryBackend = Box::leak(Box::new(MemoryBackend::new(
        Arc::clone(&clock) as Arc<dyn Clock>,
    )));
    let node_clock: &'static NodeClock = Box::leak(Box::new(
        NodeClock::sync(clock as Arc<dyn Clock>, backend)
            .await
            .unwrap(),
    ));
    let call_id = CallId::generate();
    let admitted_at = node_clock.backend_now().unwrap();
    backend
        .admit(NewCall {
            forwarded_token: None,
            call_id,
            op: "acme.orders.v1.Orders/Create".parse::<OpId>().unwrap(),
            record: CallRecordInit {
                call_id: call_id.to_string(),
                op_id: "acme.orders.v1.Orders/Create".to_owned(),
                contract: "acme.orders.v1".to_owned(),
                revision: 1,
                content_hash:
                    "sha256:0000000000000000000000000000000000000000000000000000000000000001"
                        .to_owned(),
                exchange_pattern:
                    ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern::RequestResponse
                        .into(),
                tenant: "tenant-a".to_owned(),
                scope: "client-a".to_owned(),
                client_id: "client-a".to_owned(),
                policy: Some(PolicySnapshot {
                    dispatch: ostrel_gateway_proto::ostrel::Dispatch::Unicast.into(),
                    delivery: ostrel_gateway_proto::ostrel::Delivery::AtMostOnce.into(),
                    timeout_ms: 60_000,
                    result_retention_ms: 86_400_000,
                    ..PolicySnapshot::default()
                }),
                trace: Some(ostrel_gateway_proto::ostrel::gateway::v1::TraceContext {
                    traceparent: "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01"
                        .to_owned(),
                    ..Default::default()
                }),
                ..CallRecordInit::default()
            },
            deadline: Ts::try_from(admitted_at.unix_micros() + 60_000_000).unwrap(),
            dispatch_grace: std::time::Duration::from_secs(5),
            dedup: None,
            quotas: Vec::new(),
            span_id: ostrel_backend::types::SpanId::try_from([1; 8]).unwrap(),
        })
        .await
        .expect("the call is admitted");
    let log = Arc::new(audit_log(&config, backend, node_clock));

    log.record_in_trace_of(
        AuditEntry {
            action: AuditAction::CallCancelled,
            actor: AuditActor {
                surface: "grpc".to_owned(),
                subject: String::new(),
                client_id: "client-a".to_owned(),
                ip: String::new(),
            },
            target: call_id.to_string(),
            details: Vec::new(),
            outcome: AuditOutcome::Accepted,
            trace_id: String::new(),
            storage: AuditStorage::Always,
            span_id: String::new(),
        },
        call_id,
    );
    log.finish(std::future::pending()).await;

    let page = backend
        .audit(
            AuditFilter::default(),
            ostrel_backend::types::Page {
                after: None,
                limit: NonZeroU32::new(10).unwrap(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        page.items
            .into_iter()
            .map(|event| event.trace_id)
            .collect::<Vec<_>>(),
        vec!["0af7651916cd43dd8448eb211c80319c".to_owned()]
    );
}
