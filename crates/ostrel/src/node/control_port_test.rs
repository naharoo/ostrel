use bytes::Bytes;
use ostrel_auth::cel::{Attributes, CelCompiler, CelLimits};
use ostrel_auth::control::{ControlPrincipal, ControlRole};
use ostrel_backend::SystemClock;
use ostrel_backend_memory::MemoryBackend;
use ostrel_config::ClusterConfig;
use ostrel_registry::ContractRules;
use ostrel_registry::op_policy::ClusterPolicy;
use ostrel_registry::pipeline::{PipelineError, PushMode, PushRequest};
use std::time::Duration;

use super::*;

const CONFIG: &str = "\
cluster:
  name: test-cluster
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:7700
";

/// The two endpoints of a node whose Backend holds no contract at all.
fn endpoints() -> (ContractCheck, ContractPush) {
    let config = ClusterConfig::from_yaml(CONFIG).expect("the fixture's config parses");
    let cel = CelCompiler::new(
        CelLimits::new(4096, 100_000, Duration::from_hours(1)).expect("the limits hold"),
    );
    let rules = Arc::new(ContractRules::new(
        ClusterPolicy::from_config(&config).expect("the default policy holds"),
        cel,
        config.listeners.clone(),
        config.quotas.clone(),
    ));
    let pipeline: &'static ContractPipeline = Box::leak(Box::new(
        ContractPipeline::new(
            Arc::clone(&rules),
            &config.registry.ownership,
            Arc::new(SystemClock),
        )
        .expect("there is no ownership rule to compile"),
    ));
    let backend: &'static dyn Backend =
        Box::leak(Box::new(MemoryBackend::new(Arc::new(SystemClock))));
    let latest: &'static LatestRevisions = Box::leak(Box::new(LatestRevisions::new(rules)));
    contract_endpoints(ContractParts {
        pipeline,
        backend,
        latest,
    })
}

fn admin() -> ControlPrincipal {
    ControlPrincipal {
        subject: "an-operator".to_owned(),
        control: Attributes::default(),
        role: ControlRole::Admin,
    }
}

fn upload() -> PushRequest {
    PushRequest {
        package: "acme.orders.v1".to_owned(),
        descriptor_set: Bytes::new(),
        mode: PushMode::Normal,
    }
}

#[tokio::test]
async fn a_check_runs_the_pipeline_against_what_the_node_holds() {
    let (check, _push) = endpoints();

    let checked = check.check(admin(), upload()).await;

    assert!(
        matches!(checked, Err(PipelineError::Link(_))),
        "an empty descriptor set links to nothing"
    );
}

#[tokio::test]
async fn a_push_runs_the_pipeline_against_what_the_node_holds() {
    let (_check, push) = endpoints();

    let pushed = push.push(admin(), upload()).await;

    assert!(
        matches!(pushed, Err(PipelineError::Link(_))),
        "an empty descriptor set links to nothing"
    );
}
