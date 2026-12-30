//! The example manifests of `deploy/examples/`, read as a cluster reads them and held against the node they
//! start: every name a manifest repeats is the node's own.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ostrel_config::{ClusterConfig, SecretRef, SecretSource};
use serde_json::Value;

use crate::cli::DEFAULT_CONFIG_PATH;
use crate::config_check::{CheckedConfig, Secrets};
use crate::dev::settings::BUILT_IN;
use crate::node::ops_port::{LIVEZ_PATH, READYZ_PATH};

const CONFIG_KEY: &str = "ostrel.yaml";
const SECRET_NAME: &str = "ostrel-secrets";
const SECRET_TEMPLATE: &str = "secret.yaml.example";

fn examples_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/examples")
}

fn read_all(file: &Path) -> Vec<Value> {
    let text = std::fs::read_to_string(file)
        .unwrap_or_else(|error| panic!("{} cannot be read: {error}", file.display()));
    serde_saphyr::from_multiple(&text)
        .unwrap_or_else(|error| panic!("{} is not YAML: {error}", file.display()))
}

/// The files `kubectl apply -f deploy/examples/` applies: those that end in `.yaml`.
fn applied_files() -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(examples_dir())
        .expect("deploy/examples exists")
        .map(|entry| {
            entry
                .expect("an entry of deploy/examples is readable")
                .path()
        })
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "yaml")
        })
        .collect();
    files.sort();
    files
}

fn manifests() -> Vec<Value> {
    applied_files()
        .iter()
        .flat_map(|file| read_all(file))
        .collect()
}

fn text<'a>(value: &'a Value, pointer: &str) -> &'a str {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{pointer} is not a string in {value}"))
}

fn number(value: &Value, pointer: &str) -> u64 {
    value
        .pointer(pointer)
        .and_then(Value::as_u64)
        .unwrap_or_else(|| panic!("{pointer} is not a number in {value}"))
}

fn object(kind: &str, name: &str) -> Value {
    manifests()
        .into_iter()
        .find(|manifest| {
            text(manifest, "/kind") == kind && text(manifest, "/metadata/name") == name
        })
        .unwrap_or_else(|| panic!("deploy/examples has no {kind} named {name}"))
}

fn container(workload: &Value, pod: &str) -> Value {
    workload
        .pointer(&format!("{pod}/containers/0"))
        .cloned()
        .unwrap_or_else(|| panic!("{workload} has no container at {pod}"))
}

fn node_pod() -> Value {
    object("Deployment", "ostrel")
}

fn node_container() -> Value {
    container(&node_pod(), "/spec/template/spec")
}

fn embedded_config_text() -> String {
    text(
        &object("ConfigMap", "ostrel-config"),
        &format!("/data/{CONFIG_KEY}"),
    )
    .to_owned()
}

fn embedded_config() -> ClusterConfig {
    ClusterConfig::from_yaml(&embedded_config_text())
        .unwrap_or_else(|error| panic!("the ConfigMap's config does not parse: {error}"))
}

fn no_secrets() -> SecretSource<'static> {
    SecretSource {
        env_var: &|_| None,
        read_file: &|_| Err(io::Error::from(io::ErrorKind::NotFound)),
    }
}

fn data_port(config: &ClusterConfig, name: &str) -> u16 {
    config
        .listeners
        .iter()
        .find(|listener| listener.name == name)
        .unwrap_or_else(|| panic!("the config has no listener {name}"))
        .bind
        .port()
}

fn service_ports(name: &str) -> Vec<(u64, u64)> {
    object("Service", name)
        .pointer("/spec/ports")
        .and_then(Value::as_array)
        .expect("a Service lists its ports")
        .iter()
        .map(|port| (number(port, "/port"), number(port, "/targetPort")))
        .collect()
}

#[test]
fn the_examples_hold_exactly_the_objects_the_deployment_chapter_lists() {
    let found: BTreeSet<(String, String)> = manifests()
        .iter()
        .map(|manifest| {
            (
                text(manifest, "/kind").to_owned(),
                text(manifest, "/metadata/name").to_owned(),
            )
        })
        .collect();

    let expected: BTreeSet<(String, String)> = [
        ("ConfigMap", "ostrel-config"),
        ("Deployment", "ostrel"),
        ("Deployment", "ostrel-redis"),
        ("HorizontalPodAutoscaler", "ostrel"),
        ("Job", "ostrel-migrate"),
        ("Namespace", "ostrel"),
        ("PodDisruptionBudget", "ostrel"),
        ("Service", "ostrel-control"),
        ("Service", "ostrel-internal"),
        ("Service", "ostrel-ops"),
        ("Service", "ostrel-public"),
        ("Service", "ostrel-redis"),
    ]
    .map(|(kind, name)| (kind.to_owned(), name.to_owned()))
    .into();
    assert_eq!(found, expected);
}

#[test]
fn every_object_is_in_the_namespace_the_internal_service_name_of_the_specification_names() {
    for manifest in manifests() {
        let kind = text(&manifest, "/kind");
        if kind == "Namespace" {
            assert_eq!(text(&manifest, "/metadata/name"), "ostrel");
        } else {
            assert_eq!(
                text(&manifest, "/metadata/namespace"),
                "ostrel",
                "{kind} {}",
                text(&manifest, "/metadata/name")
            );
        }
    }
}

#[test]
fn the_config_of_the_config_map_passes_the_real_check_with_no_warning() {
    let checked = CheckedConfig::of(embedded_config(), Secrets::Skip, &no_secrets())
        .unwrap_or_else(|problems| panic!("config check refuses the example:\n{problems}"));

    let warnings: Vec<String> = checked.warnings.iter().map(ToString::to_string).collect();
    assert_eq!(warnings, Vec::<String>::new());
}

#[test]
fn the_config_names_the_secrets_the_node_reads_and_the_secret_template_holds_them_all() {
    let config = embedded_config();
    let redis = config
        .backend
        .redis
        .as_ref()
        .expect("the example's backend is Redis");
    let variable = |reference: &SecretRef| match reference {
        SecretRef::Env(name) => name.clone(),
        SecretRef::File(path) => panic!("the example reads {} from a file", path.display()),
    };
    let signing_keys = variable(
        &config
            .auth
            .client
            .as_ref()
            .expect("the example configures client auth")
            .signing_keys,
    );
    let template = read_all(&examples_dir().join(SECRET_TEMPLATE));
    let held: BTreeSet<String> = template[0]
        .pointer("/stringData")
        .and_then(Value::as_object)
        .expect("the template holds its values as stringData")
        .keys()
        .cloned()
        .collect();

    assert_eq!(text(&template[0], "/kind"), "Secret");
    assert_eq!(text(&template[0], "/metadata/name"), SECRET_NAME);
    let ui = config
        .auth
        .control
        .as_ref()
        .and_then(|control| control.ui.as_ref())
        .expect("the example configures the UI's login");
    let cookie_key = config
        .control
        .session
        .cookie_key
        .as_ref()
        .expect("the example configures the session cookie's key");
    let client_secret = ui
        .client_secret
        .as_ref()
        .expect("the example configures the UI's client secret");
    assert_eq!(
        held,
        BTreeSet::from([
            variable(&redis.endpoints[0].url),
            signing_keys,
            variable(cookie_key),
            variable(client_secret)
        ])
    );
}

#[test]
fn the_example_serves_the_ui_by_the_default_and_names_the_address_people_come_back_to() {
    let config = embedded_config();

    assert!(config.control.ui.enabled);
    assert!(config.control.mcp.enabled);
    assert!(!config.control.mcp.allow_writes);
    assert_eq!(
        config.control.public_url.as_deref(),
        Some("https://ostrel-control.example.com")
    );
}

#[test]
fn the_node_and_the_migrate_job_run_the_commands_of_the_binary_on_the_mounted_config() {
    let config_path = format!("/etc/ostrel/{CONFIG_KEY}");
    assert_eq!(config_path, DEFAULT_CONFIG_PATH);
    let node = node_container();
    let job = container(&object("Job", "ostrel-migrate"), "/spec/template/spec");

    assert_eq!(
        node["args"],
        serde_json::json!(["serve", "--config", config_path])
    );
    assert_eq!(
        job["args"],
        serde_json::json!(["migrate", "--config", config_path])
    );
    assert_eq!(node["image"], job["image"]);
    for pod in [node, job] {
        assert_eq!(
            pod.pointer("/envFrom/0/secretRef/name")
                .and_then(Value::as_str),
            Some(SECRET_NAME)
        );
        assert_eq!(text(&pod, "/volumeMounts/0/mountPath"), "/etc/ostrel");
    }
    let mounted = node_pod();
    assert_eq!(
        text(&mounted, "/spec/template/spec/volumes/0/configMap/name"),
        "ostrel-config"
    );
}

#[test]
fn the_image_is_the_release_image_of_the_version_this_workspace_builds() {
    assert_eq!(
        text(&node_container(), "/image"),
        format!("ghcr.io/naharoo/ostrel:{}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn the_node_runs_as_the_user_of_the_image_with_nothing_writable_and_no_privilege() {
    let pod = node_pod();
    let node = node_container();

    assert_eq!(
        number(&pod, "/spec/template/spec/securityContext/runAsUser"),
        65532
    );
    assert_eq!(
        pod.pointer("/spec/template/spec/securityContext/runAsNonRoot"),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        node.pointer("/securityContext/readOnlyRootFilesystem"),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        node.pointer("/securityContext/allowPrivilegeEscalation"),
        Some(&Value::Bool(false))
    );
    assert_eq!(
        node.pointer("/securityContext/capabilities/drop"),
        Some(&serde_json::json!(["ALL"]))
    );
    assert!(node.pointer("/resources/requests/cpu").is_some());
    assert!(node.pointer("/resources/requests/memory").is_some());
}

#[test]
fn the_probes_are_the_ops_ports_paths_on_the_ops_ports_port() {
    let ops_port = u64::from(ClusterConfig::from_yaml("cluster: { name: x }\nbackend: { kind: memory }\nlisteners: [{ name: a, kind: grpc, bind: '0.0.0.0:1' }]\n")
        .expect("a config without an ops section parses")
        .ops
        .bind
        .port());
    let node = node_container();

    assert_eq!(text(&node, "/readinessProbe/httpGet/path"), READYZ_PATH);
    assert_eq!(text(&node, "/livenessProbe/httpGet/path"), LIVEZ_PATH);
    assert_eq!(number(&node, "/readinessProbe/httpGet/port"), ops_port);
    assert_eq!(number(&node, "/livenessProbe/httpGet/port"), ops_port);
    assert_eq!(u64::from(embedded_config().ops.bind.port()), ops_port);
}

#[test]
fn the_ports_of_the_services_and_the_container_are_the_ports_the_node_listens_on() {
    let config = embedded_config();
    let defaults = ClusterConfig::from_yaml(BUILT_IN).expect("the dev config parses");
    let internal = u64::from(data_port(&config, "internal"));
    let public = u64::from(data_port(&config, "public"));
    let control = u64::from(config.control.bind.port());
    let ops = u64::from(config.ops.bind.port());

    assert_eq!(internal, u64::from(data_port(&defaults, "dev")));
    assert_eq!(public, u64::from(data_port(&defaults, "dev-http")));
    assert_eq!(control, u64::from(defaults.control.bind.port()));
    assert_eq!(ops, u64::from(defaults.ops.bind.port()));
    assert_eq!(service_ports("ostrel-internal"), vec![(internal, internal)]);
    assert_eq!(service_ports("ostrel-public"), vec![(public, public)]);
    assert_eq!(service_ports("ostrel-control"), vec![(control, control)]);
    assert_eq!(service_ports("ostrel-ops"), vec![(ops, ops)]);
    let container_ports: BTreeSet<u64> = node_container()
        .pointer("/ports")
        .and_then(Value::as_array)
        .expect("the node declares its ports")
        .iter()
        .map(|port| number(port, "/containerPort"))
        .collect();
    assert_eq!(
        container_ports,
        BTreeSet::from([internal, public, control, ops])
    );
}

/// The seconds the `preStop` hook of the node waits: the query of the ops-port route it asks, which answers after
/// that wait and so works on every Kubernetes version, the native `sleep` action needing 1.30.
fn pre_stop_seconds() -> u64 {
    let node = node_container();
    assert_eq!(
        node.pointer("/lifecycle/preStop/sleep"),
        None,
        "the native sleep action needs Kubernetes 1.30"
    );
    assert_eq!(text(&node, "/lifecycle/preStop/httpGet/port"), "ops");
    let path = text(&node, "/lifecycle/preStop/httpGet/path");
    let (route, query) = path.split_once('?').expect("the path names its wait");
    assert_eq!(route, crate::node::ops_port::PRESTOP_PATH);
    query
        .strip_prefix("seconds=")
        .and_then(|seconds| seconds.parse().ok())
        .expect("the query is seconds=<whole number>")
}

#[test]
fn the_pre_stop_hook_asks_the_ops_port_to_wait_and_the_port_it_names_is_the_ops_port() {
    let ops_port = u64::from(embedded_config().ops.bind.port());
    let declared = node_container()
        .pointer("/ports")
        .and_then(Value::as_array)
        .and_then(|ports| {
            ports
                .iter()
                .find(|port| port.get("name").and_then(Value::as_str) == Some("ops"))
        })
        .map(|port| number(port, "/containerPort"));

    assert_eq!(declared, Some(ops_port));
    assert_eq!(pre_stop_seconds(), 5);
}

#[test]
fn the_grace_period_covers_the_pre_stop_wait_the_drain_and_the_shutdown_grace_of_the_config() {
    let node = embedded_config().node;
    let drain: Duration = node.drain_timeout.into();
    let shutdown: Duration = node.shutdown_grace.into();
    let pre_stop = Duration::from_secs(pre_stop_seconds());
    let grace = Duration::from_secs(number(
        &node_pod(),
        "/spec/template/spec/terminationGracePeriodSeconds",
    ));

    assert!(
        grace >= pre_stop + drain + shutdown && grace >= drain + Duration::from_secs(5),
        "the grace period is {grace:?}; the wait before the stop is {pre_stop:?}, the drain {drain:?} and the shutdown grace {shutdown:?}"
    );
    assert_eq!(grace, Duration::from_secs(45));
}

#[test]
fn the_services_the_budget_and_the_autoscaler_find_the_pods_of_the_node() {
    let pod_labels = node_pod()
        .pointer("/spec/template/metadata/labels")
        .cloned()
        .expect("the node's pods are labelled");
    let selector = node_pod()
        .pointer("/spec/selector/matchLabels")
        .cloned()
        .expect("the Deployment selects by labels");
    assert_eq!(selector, pod_labels);

    for service in [
        "ostrel-internal",
        "ostrel-public",
        "ostrel-control",
        "ostrel-ops",
    ] {
        assert_eq!(object("Service", service)["spec"]["selector"], pod_labels);
    }
    assert_eq!(
        object("PodDisruptionBudget", "ostrel")["spec"]["selector"]["matchLabels"],
        pod_labels
    );
    let autoscaler = object("HorizontalPodAutoscaler", "ostrel");
    assert_eq!(text(&autoscaler, "/spec/scaleTargetRef/kind"), "Deployment");
    assert_eq!(text(&autoscaler, "/spec/scaleTargetRef/name"), "ostrel");
}

#[test]
fn the_rollout_adds_a_node_before_it_takes_one_and_the_budget_allows_one_to_be_down() {
    let strategy = node_pod()["spec"]["strategy"]["rollingUpdate"].clone();

    assert_eq!(strategy["maxUnavailable"], 0);
    assert_eq!(strategy["maxSurge"], 1);
    assert_eq!(
        object("PodDisruptionBudget", "ostrel")["spec"]["maxUnavailable"],
        1
    );
    assert_eq!(
        node_pod().pointer("/spec/replicas"),
        None,
        "the autoscaler owns the replica count, and an apply of a count would reset it"
    );
    assert_eq!(
        number(
            &object("HorizontalPodAutoscaler", "ostrel"),
            "/spec/minReplicas"
        ),
        3
    );
}

#[test]
fn the_redis_of_the_example_says_it_is_not_for_production() {
    let redis = object("Deployment", "ostrel-redis");
    let note = text(&redis, "/metadata/annotations/ostrel.io~1example-only");

    assert!(note.contains("not for production"), "{note}");
    assert_eq!(number(&redis, "/spec/replicas"), 1);
}

#[test]
fn the_config_of_the_example_says_it_is_not_for_production_and_names_what_to_replace() {
    let config = object("ConfigMap", "ostrel-config");
    let note = text(&config, "/metadata/annotations/ostrel.io~1example-only");

    assert_eq!(
        note,
        "not for production: the secret of both clients, example-secret, is published, example-admin is \
         an admin of the control port, and every client may call and serve every op"
    );
}

#[test]
fn what_the_config_note_names_is_in_the_config() {
    let config = object("ConfigMap", "ostrel-config");
    let yaml = text(&config, "/data/ostrel.yaml");

    assert!(yaml.contains("id: example-admin"), "{yaml}");
    assert!(
        yaml.contains("control.subject == 'example-admin'"),
        "{yaml}"
    );
    assert!(yaml.contains("default_call: \"true\""), "{yaml}");
    assert!(yaml.contains("default_serve: \"true\""), "{yaml}");
}
