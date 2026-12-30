use std::net::IpAddr;
use std::path::Path;

use crate::args::{ArgsError, Backends, Options};
use crate::remote::{
    ControlAuth, NodeSource, NodeUrls, RemoteInput, RemoteRefusal, ResolveError, Secret,
    http_listeners, resolve, to_run,
};

fn env(name: &str) -> Option<String> {
    match name {
        "BENCH_SECRET" => Some("client-secret-value".to_owned()),
        "ADMIN_SECRET" => Some("admin-secret-value".to_owned()),
        "BACKEND_URL" => Some("rediss://bench-admin:pw@backend.invalid:6379".to_owned()),
        "CONTROL_TOKEN" => Some("a-bearer-token".to_owned()),
        _unset => None,
    }
}

const NODES: [&str; 6] = [
    "--node",
    "http://n1.invalid:7700,http://n1.invalid:7710,http://n1.invalid:9090",
    "--node",
    "http://n2.invalid:7700,http://n2.invalid:7710,http://n2.invalid:9090",
    "--node",
    "http://n3.invalid:7700,http://n3.invalid:7710,http://n3.invalid:9090",
];

const REST: [&str; 12] = [
    "--client-id",
    "bench",
    "--client-secret-env",
    "BENCH_SECRET",
    "--admin-id",
    "bench-admin",
    "--admin-secret-env",
    "ADMIN_SECRET",
    "--backend-url-env",
    "BACKEND_URL",
    "--key-prefix",
    "bench-prefix:",
];

fn parse_args(args: &[&str]) -> Result<Options, ArgsError> {
    Options::parse_with_env(
        args.iter().map(|arg| (*arg).to_owned()),
        Path::new("/target/release"),
        &env,
    )
}

/// A complete remote command line with `extra` appended.
fn remote(extra: &[&str]) -> Result<Options, ArgsError> {
    let mut args = vec!["remote"];
    args.extend(NODES);
    args.extend(REST);
    args.extend(["--reset-command", "./reset.sh"]);
    args.extend(extra);
    parse_args(&args)
}

/// A remote command line from `parts` alone.
fn only(parts: &[&[&str]]) -> Result<Options, ArgsError> {
    let mut args = vec!["remote"];
    for part in parts {
        args.extend(*part);
    }
    parse_args(&args)
}

fn refusal(result: Result<Options, ArgsError>) -> RemoteRefusal {
    match result {
        Err(ArgsError::Remote(refusal)) => refusal,
        other => panic!("expected a refusal of the remote rig, got {other:?}"),
    }
}

#[test]
fn a_complete_command_line_gives_the_input_of_the_remote_rig() {
    let options = remote(&[]).expect("a complete command line parses");
    let input = options.remote.expect("the remote rig was asked for");
    assert_eq!(
        input,
        RemoteInput {
            nodes: NodeSource::Listed(vec![
                NodeUrls::new(
                    "http://n1.invalid:7700",
                    "http://n1.invalid:7710",
                    "http://n1.invalid:9090"
                ),
                NodeUrls::new(
                    "http://n2.invalid:7700",
                    "http://n2.invalid:7710",
                    "http://n2.invalid:9090"
                ),
                NodeUrls::new(
                    "http://n3.invalid:7700",
                    "http://n3.invalid:7710",
                    "http://n3.invalid:9090"
                ),
            ]),
            client_id: "bench".to_owned(),
            client_secret: Secret::new("client-secret-value"),
            control: ControlAuth::ClientSecret {
                id: "bench-admin".to_owned(),
                secret: Secret::new("admin-secret-value"),
            },
            backend_url: Secret::new("rediss://bench-admin:pw@backend.invalid:6379"),
            key_prefix: "bench-prefix:".to_owned(),
            data_listener: "internal".to_owned(),
            expected_nodes: 3,
            reset_command: "./reset.sh".to_owned(),
        }
    );
    assert_eq!(options.backends, Backends::Redis);
}

#[test]
fn a_cloud_map_name_with_the_three_ports_is_a_node_source() {
    let options = only(&[
        &[
            "--nodes-name",
            "nodes.bench.invalid",
            "--data-port",
            "7700",
            "--control-port",
            "7710",
            "--ops-port",
            "9090",
        ],
        &REST,
        &["--reset-command", "./reset.sh"],
    ])
    .expect("a name with its ports parses");
    assert_eq!(
        options.remote.expect("remote").nodes,
        NodeSource::Named {
            name: "nodes.bench.invalid".to_owned(),
            data_port: 7700,
            control_port: 7710,
            ops_port: 9090,
            http_port: None,
        }
    );
}

#[test]
fn a_ready_token_stands_in_for_the_admin_client() {
    let options = only(&[
        &NODES,
        &[
            "--client-id",
            "bench",
            "--client-secret-env",
            "BENCH_SECRET",
            "--control-token-env",
            "CONTROL_TOKEN",
        ],
        &[
            "--backend-url-env",
            "BACKEND_URL",
            "--key-prefix",
            "p:",
            "--reset-command",
            "./reset.sh",
        ],
    ])
    .expect("parses");
    assert_eq!(
        options.remote.expect("remote").control,
        ControlAuth::Token(Secret::new("a-bearer-token"))
    );
}

#[test]
fn the_secrets_of_the_input_never_show_in_its_debug_output() {
    let input = remote(&[]).expect("parses").remote.expect("remote");
    let shown = format!("{input:?}");
    for secret in ["client-secret-value", "admin-secret-value", "pw@backend"] {
        assert!(!shown.contains(secret), "{secret} leaked into {shown}");
    }
}

#[test]
fn the_flags_of_the_remote_rig_are_unknown_to_a_local_run() {
    assert_eq!(
        parse_args(&["--key-prefix", "p:"]),
        Err(ArgsError::Unknown("--key-prefix".to_owned()))
    );
}

fn refused_text(extra: &[&str]) -> String {
    refusal(remote(extra)).to_string()
}

#[test]
fn every_benchmark_the_remote_rig_cannot_run_is_refused_with_its_reason() {
    assert_eq!(
        refused_text(&["--only", "decomposition"]),
        "`decomposition` is not run remotely: it reads the /proc of a node, which the remote rig has no way to see"
    );
    assert_eq!(
        refused_text(&["--only", "slow-backend"]),
        "`slow-backend` is not run remotely: it puts a latency on the link to the Backend, and the network of a remote run is real"
    );
    assert_eq!(
        refused_text(&["--only", "revision-sweep"]),
        "`revision-sweep` is not run remotely: it changes the configuration of a node for one run, and the remote rig starts no node"
    );
}

#[test]
fn every_flag_the_remote_rig_cannot_honour_is_refused_with_its_reason() {
    assert_eq!(
        refused_text(&["--profile", "/out"]),
        "`--profile` is not run remotely: the released image is built without profiling"
    );
    assert_eq!(
        refused_text(&["--poll-ms", "5"]),
        "`--poll-ms` is not run remotely: it changes the configuration of a node for one run, and the remote rig starts no node"
    );
    assert_eq!(
        refused_text(&["--heartbeat-ms", "5"]),
        "`--heartbeat-ms` is not run remotely: it changes the configuration of a node for one run, and the remote rig starts no node"
    );
    assert_eq!(
        refused_text(&["--backend-latency-ms", "5"]),
        "`--backend-latency-ms` is not run remotely: the network between a node and its Backend is real"
    );
    assert_eq!(
        refused_text(&["--shards", "2"]),
        "`--shards` is not run remotely: the shards of a remote run are the ones its nodes were deployed with"
    );
    assert_eq!(
        refused_text(&["--shard-vcpus", "1"]),
        "`--shard-vcpus` is not run remotely: the size of the shards of a remote run is the deployment's"
    );
    assert_eq!(
        refused_text(&["--node-binary", "/x/ostrel"]),
        "`--node-binary` is not run remotely: the remote rig starts no node"
    );
    assert_eq!(
        refused_text(&["--backend", "memory"]),
        "`--backend memory` is not run remotely: the remote rig measures the one Backend the nodes were given, which `--backend redis` or `--backend postgres` names"
    );
    assert_eq!(
        refused_text(&["--backend", "both"]),
        "`--backend both` is not run remotely: the remote rig measures the one Backend the nodes were given, which `--backend redis` or `--backend postgres` names"
    );
    assert_eq!(
        refused_text(&["--backend", "all"]),
        "`--backend all` is not run remotely: the remote rig measures the one Backend the nodes were given, which `--backend redis` or `--backend postgres` names"
    );
}

#[test]
fn the_backend_the_remote_rig_measures_may_be_named_redis() {
    assert!(remote(&["--backend", "redis"]).is_ok());
}

#[test]
fn a_refusal_comes_before_a_missing_input_is_noticed() {
    assert_eq!(
        refusal(only(&[&["--only", "decomposition"]])),
        RemoteRefusal::Decomposition
    );
    assert_eq!(
        refusal(only(&[&["--profile", "/out"]])),
        RemoteRefusal::Profile
    );
}

#[test]
fn every_allowed_benchmark_is_accepted() {
    for name in [
        "unary",
        "storm",
        "http",
        "watch",
        "retry",
        "claim",
        "branches",
        "waiters",
        "herd",
        "streams",
        "connections",
    ] {
        assert!(remote(&["--only", name]).is_ok(), "{name} was refused");
    }
}

#[test]
fn no_node_is_refused() {
    let refused = refusal(only(&[&REST, &["--reset-command", "./reset.sh"]]));
    assert_eq!(refused, RemoteRefusal::NoNode);
    assert_eq!(
        refused.to_string(),
        "the remote rig has no node: give `--node <data-url>,<control-url>,<ops-url>[,<http-url>]` for each node, or `--nodes-name <name>` with `--data-port`, `--control-port` and `--ops-port`"
    );
}

#[test]
fn a_node_that_is_not_three_urls_is_refused() {
    let refused = refusal(only(&[&["--node", "http://n1.invalid:7700"]]));
    assert_eq!(
        refused.to_string(),
        "`--node` is `http://n1.invalid:7700`, which is not `<data-url>,<control-url>,<ops-url>[,<http-url>]`"
    );
}

#[test]
fn a_name_without_its_ports_is_refused() {
    let refused = refusal(only(&[&[
        "--nodes-name",
        "nodes.bench.invalid",
        "--data-port",
        "7700",
    ]]));
    assert_eq!(
        refused.to_string(),
        "`--nodes-name` needs `--data-port`, `--control-port` and `--ops-port`: `--control-port` is missing"
    );
}

#[test]
fn nodes_listed_and_a_name_together_are_refused() {
    let refused = refusal(remote(&["--nodes-name", "nodes.bench.invalid"]));
    assert_eq!(
        refused.to_string(),
        "`--node` and `--nodes-name` both name the nodes: give one of them"
    );
}

#[test]
fn no_credentials_are_refused_each_by_what_is_missing() {
    let nodes_and_rest = |skip: &str| -> Vec<String> {
        let mut parts: Vec<String> = ["remote"].iter().map(|s| (*s).to_owned()).collect();
        parts.extend(NODES.iter().map(|s| (*s).to_owned()));
        let rest = [
            ("--client-id", "bench"),
            ("--client-secret-env", "BENCH_SECRET"),
            ("--admin-id", "bench-admin"),
            ("--admin-secret-env", "ADMIN_SECRET"),
            ("--backend-url-env", "BACKEND_URL"),
            ("--key-prefix", "p:"),
            ("--reset-command", "./reset.sh"),
        ];
        for (flag, value) in rest {
            if flag != skip {
                parts.push(flag.to_owned());
                parts.push(value.to_owned());
            }
        }
        parts
    };
    let run = |skip: &str| Options::parse_with_env(nodes_and_rest(skip), Path::new("/t"), &env);
    assert_eq!(
        refusal(run("--client-id")).to_string(),
        "the remote rig has no credentials: give `--client-id` and `--client-secret-env`"
    );
    assert_eq!(
        refusal(run("--client-secret-env")).to_string(),
        "the remote rig has no credentials: give `--client-id` and `--client-secret-env`"
    );
    assert_eq!(
        refusal(run("--admin-id")).to_string(),
        "the remote rig has no control credentials: give `--admin-id` with `--admin-secret-env`, or `--control-token-env`"
    );
    assert_eq!(
        refusal(run("--backend-url-env")).to_string(),
        "the remote rig has no Backend url: give `--backend-url-env`"
    );
    assert_eq!(
        refusal(run("--key-prefix")).to_string(),
        "the remote rig has no key prefix: give `--key-prefix`"
    );
    assert_eq!(
        refusal(run("--reset-command")).to_string(),
        "the remote rig has no reset command: give `--reset-command`"
    );
}

#[test]
fn an_environment_variable_that_is_not_set_is_refused_by_name() {
    let refused = refusal(remote(&["--client-secret-env", "UNSET_ONE"]));
    assert_eq!(
        refused.to_string(),
        "`--client-secret-env` names `UNSET_ONE`, which is not set in the environment"
    );
}

#[test]
fn an_empty_reset_command_is_the_same_as_none() {
    let refused = refusal(remote(&["--reset-command", ""]));
    assert_eq!(refused, RemoteRefusal::NoResetCommand);
}

fn lookup(host: &str) -> std::io::Result<Vec<IpAddr>> {
    match host {
        "n1.invalid" => Ok(vec![IpAddr::from([10, 0, 0, 1])]),
        "n2.invalid" | "n3.invalid" => Ok(vec![IpAddr::from([10, 0, 0, 2])]),
        "nodes.bench.invalid" => Ok(vec![
            IpAddr::from([10, 0, 1, 3]),
            IpAddr::from([10, 0, 1, 1]),
            IpAddr::from([10, 0, 1, 2]),
            IpAddr::from([10, 0, 1, 1]),
        ]),
        "empty.invalid" => Ok(Vec::new()),
        _other => Err(std::io::Error::other("no such host")),
    }
}

#[test]
fn listed_nodes_that_resolve_are_kept_as_given() {
    let input = remote(&[]).expect("parses").remote.expect("remote");
    let nodes = resolve(&input.nodes, &lookup).expect("every host resolves");
    assert_eq!(nodes.len(), 3);
    assert_eq!(nodes[0].data, "http://n1.invalid:7700");
}

#[test]
fn a_listed_node_that_does_not_resolve_is_refused_naming_the_host() {
    let nodes = NodeSource::Listed(vec![NodeUrls::new(
        "http://gone.invalid:7700",
        "http://gone.invalid:7710",
        "http://gone.invalid:9090",
    )]);
    let refused = resolve(&nodes, &lookup).expect_err("it does not resolve");
    assert_eq!(
        refused,
        ResolveError::Unresolved {
            host: "gone.invalid".to_owned(),
            why: "no such host".to_owned()
        }
    );
    assert_eq!(
        refused.to_string(),
        "`gone.invalid` does not resolve to any address: no such host"
    );
}

#[test]
fn a_name_resolves_to_a_node_for_each_distinct_address_in_order() {
    let nodes = NodeSource::Named {
        name: "nodes.bench.invalid".to_owned(),
        data_port: 7700,
        control_port: 7710,
        ops_port: 9090,
        http_port: None,
    };
    let resolved = resolve(&nodes, &lookup).expect("it resolves");
    assert_eq!(
        resolved,
        [
            NodeUrls::new(
                "http://10.0.1.1:7700",
                "http://10.0.1.1:7710",
                "http://10.0.1.1:9090"
            ),
            NodeUrls::new(
                "http://10.0.1.2:7700",
                "http://10.0.1.2:7710",
                "http://10.0.1.2:9090"
            ),
            NodeUrls::new(
                "http://10.0.1.3:7700",
                "http://10.0.1.3:7710",
                "http://10.0.1.3:9090"
            ),
        ]
    );
}

#[test]
fn a_name_that_resolves_to_no_address_is_refused() {
    let nodes = NodeSource::Named {
        name: "empty.invalid".to_owned(),
        data_port: 1,
        control_port: 2,
        ops_port: 3,
        http_port: None,
    };
    let refused = resolve(&nodes, &lookup).expect_err("no address");
    assert_eq!(
        refused.to_string(),
        "the node name `empty.invalid` resolved to no address"
    );
}

#[test]
fn a_name_that_does_not_resolve_is_refused() {
    let nodes = NodeSource::Named {
        name: "gone.invalid".to_owned(),
        data_port: 1,
        control_port: 2,
        ops_port: 3,
        http_port: None,
    };
    assert!(matches!(
        resolve(&nodes, &lookup),
        Err(ResolveError::Unresolved { .. })
    ));
}

#[test]
fn a_fourth_part_of_a_node_is_its_http_listener() {
    let options = only(&[
        &[
            "--node",
            "http://n1.invalid:7700,http://n1.invalid:7710,http://n1.invalid:9090,http://n1.invalid:8080",
        ],
        &REST,
        &["--reset-command", "./reset.sh"],
    ])
    .expect("a node with its HTTP Listener parses");
    assert_eq!(
        options.remote.expect("remote").nodes,
        NodeSource::Listed(vec![
            NodeUrls::new(
                "http://n1.invalid:7700",
                "http://n1.invalid:7710",
                "http://n1.invalid:9090"
            )
            .with_http("http://n1.invalid:8080")
        ])
    );
}

#[test]
fn a_node_of_five_parts_is_refused() {
    let refused = refusal(only(&[&["--node", "a,b,c,d,e"]]));
    assert_eq!(refused, RemoteRefusal::BadNode("a,b,c,d,e".to_owned()));
}

#[test]
fn an_http_port_goes_with_a_name_and_is_taken_with_it() {
    let options = only(&[
        &[
            "--nodes-name",
            "nodes.bench.invalid",
            "--data-port",
            "7700",
            "--control-port",
            "7710",
            "--ops-port",
            "9090",
            "--http-port",
            "8080",
        ],
        &REST,
        &["--reset-command", "./reset.sh"],
    ])
    .expect("a name with an HTTP port parses");
    assert_eq!(
        options.remote.expect("remote").nodes,
        NodeSource::Named {
            name: "nodes.bench.invalid".to_owned(),
            data_port: 7700,
            control_port: 7710,
            ops_port: 9090,
            http_port: Some(8080),
        }
    );
}

#[test]
fn an_http_port_beside_listed_nodes_is_refused() {
    let refused = refusal(only(&[
        &NODES,
        &["--http-port", "8080"],
        &REST,
        &["--reset-command", "./reset.sh"],
    ]));
    assert_eq!(refused, RemoteRefusal::HttpPortOfListedNodes);
    assert_eq!(
        refused.to_string(),
        "`--http-port` goes with `--nodes-name`: give each listed node its HTTP Listener as the fourth part of `--node`"
    );
}

#[test]
fn a_name_with_an_http_port_resolves_to_an_http_listener_on_each_address() {
    let nodes = NodeSource::Named {
        name: "nodes.bench.invalid".to_owned(),
        data_port: 7700,
        control_port: 7710,
        ops_port: 9090,
        http_port: Some(8080),
    };
    let lookup = |_host: &str| -> std::io::Result<Vec<IpAddr>> {
        Ok(vec!["10.0.0.2".parse().expect("an address")])
    };
    assert_eq!(
        resolve(&nodes, &lookup).expect("resolves"),
        vec![
            NodeUrls::new(
                "http://10.0.0.2:7700",
                "http://10.0.0.2:7710",
                "http://10.0.0.2:9090"
            )
            .with_http("http://10.0.0.2:8080")
        ]
    );
}

#[test]
fn the_http_listeners_of_nodes_that_all_have_one_are_listed_in_node_order() {
    let nodes = [
        NodeUrls::new("http://a:1", "http://a:2", "http://a:3").with_http("http://a:4"),
        NodeUrls::new("http://b:1", "http://b:2", "http://b:3").with_http("http://b:4"),
    ];
    assert_eq!(
        http_listeners(&nodes).expect("every node has one"),
        vec!["http://a:4".to_owned(), "http://b:4".to_owned()]
    );
}

#[test]
fn a_node_without_an_http_listener_stops_the_http_benchmark_naming_it() {
    let nodes = [
        NodeUrls::new("http://a:1", "http://a:2", "http://a:3").with_http("http://a:4"),
        NodeUrls::new("http://b:1", "http://b:2", "http://b:3"),
    ];
    let refused = http_listeners(&nodes).expect_err("node b has none");
    assert_eq!(
        refused,
        RemoteRefusal::NoHttpListener("http://b:1".to_owned())
    );
    assert_eq!(
        refused.to_string(),
        "the node `http://b:1` has no HTTP Listener url: give it as the fourth part of `--node`, or `--http-port` with `--nodes-name`"
    );
}

#[test]
fn a_remote_run_that_names_no_benchmark_measures_the_allowed_ones_that_are_not_opt_in() {
    assert_eq!(
        to_run(&[]),
        [
            "unary",
            "watch",
            "retry",
            "claim",
            "branches",
            "waiters",
            "herd",
            "connections",
            "streams",
        ]
    );
}

#[test]
fn a_remote_run_that_names_benchmarks_measures_those_in_the_order_of_a_run() {
    assert_eq!(
        to_run(&["http".to_owned(), "storm".to_owned()]),
        ["storm", "http"]
    );
}

#[test]
fn stream_window_is_refused_with_its_reason_and_not_reported_as_an_empty_row() {
    let refused = refusal(only(&[&["--only", "stream-window"]]));
    assert_eq!(refused, RemoteRefusal::StreamWindow);
    assert_eq!(
        refused.to_string(),
        "`stream-window` is not run remotely: it reads the entries of a call's stream in the Backend and the memory of a node, and the remote rig reads neither, so its row would hold no figure"
    );
    assert_eq!(
        refusal(remote(&["--only", "stream-window"])),
        RemoteRefusal::StreamWindow
    );
}

#[test]
fn a_key_prefix_that_does_not_end_in_a_colon_is_refused() {
    let args: Vec<&str> = [
        &NODES[..],
        &[
            "--client-id",
            "bench",
            "--client-secret-env",
            "BENCH_SECRET",
            "--control-token-env",
            "CONTROL_TOKEN",
            "--backend-url-env",
            "BACKEND_URL",
            "--key-prefix",
            "bench",
            "--reset-command",
            "./reset.sh",
        ][..],
    ]
    .concat();
    let refused = refusal(only(&[&args]));
    assert_eq!(
        refused,
        RemoteRefusal::KeyPrefixNotDelimited("bench".to_owned())
    );
    assert_eq!(
        refused.to_string(),
        "`--key-prefix` is `bench`, which does not end in `:`: the keys of each benchmark follow it at once, and a rule over `bench*` would also cover every other keyspace that begins with it"
    );
}

#[test]
fn the_data_listener_is_named_by_flag_and_defaults_to_the_examples_name() {
    let default = remote(&[]).expect("parses").remote.expect("remote");
    assert_eq!(default.data_listener, "internal");
    let named = remote(&["--data-listener", "grpc-public"])
        .expect("parses")
        .remote
        .expect("remote");
    assert_eq!(named.data_listener, "grpc-public");
    assert_eq!(
        refusal(remote(&["--data-listener", ""])),
        RemoteRefusal::NoDataListener
    );
}

#[test]
fn a_refusal_comes_before_a_secret_the_environment_lacks_is_noticed_wherever_it_stands() {
    let unset_first = only(&[
        &["--client-secret-env", "NOT_SET_ANYWHERE"],
        &["--profile", "/tmp/profile"],
    ]);
    assert_eq!(refusal(unset_first), RemoteRefusal::Profile);
    let unset_last = only(&[
        &["--backend", "memory"],
        &["--backend-url-env", "NOT_SET_ANYWHERE"],
    ]);
    assert_eq!(
        refusal(unset_last),
        RemoteRefusal::Backend("memory".to_owned())
    );
}

#[test]
fn the_benchmarks_that_read_server_wide_counters_are_refused_with_their_reason() {
    for name in ["claim-cost", "members-share"] {
        let refused = refusal(remote(&["--only", name]));
        assert_eq!(
            refused.to_string(),
            format!(
                "`{name}` is not run remotely: it reads the command counters of the whole Backend server, which on the remote rig the nodes' own loops share, so its figures would not be the benchmark's"
            )
        );
        assert_eq!(refused, RemoteRefusal::ServerWideCounters(name.to_owned()));
    }
}

#[test]
fn every_allowed_benchmark_has_a_route_and_a_refused_one_has_none() {
    use crate::remote::ALLOWED_BENCHMARKS;
    use crate::remote_route::{RemoteRoute, route_of};
    let routes: Vec<(&str, Option<RemoteRoute>)> = ALLOWED_BENCHMARKS
        .iter()
        .map(|name| (*name, route_of(name)))
        .collect();
    assert_eq!(
        routes,
        [
            ("unary", Some(RemoteRoute::Unary)),
            ("storm", Some(RemoteRoute::Storm)),
            ("http", Some(RemoteRoute::Http)),
            ("watch", Some(RemoteRoute::Watch)),
            ("retry", Some(RemoteRoute::Retry)),
            ("claim", Some(RemoteRoute::InProcess)),
            ("branches", Some(RemoteRoute::InProcess)),
            ("waiters", Some(RemoteRoute::InProcess)),
            ("herd", Some(RemoteRoute::InProcess)),
            ("connections", Some(RemoteRoute::Connections)),
            ("streams", Some(RemoteRoute::Streams)),
        ]
    );
    for name in ["claim-cost", "members-share", "decomposition", "nonsense"] {
        assert_eq!(route_of(name), None, "{name} must not be routed");
    }
}

#[test]
fn a_name_without_a_route_is_refused_with_the_error_the_rig_reports() {
    use crate::remote_route::require_route;
    let refused = require_route("nonsense").unwrap_err();
    assert_eq!(
        refused.to_string(),
        "`nonsense` has no route on the remote rig: it is not a benchmark the rig measures"
    );
    assert_eq!(
        require_route("unary").unwrap(),
        crate::remote_route::RemoteRoute::Unary
    );
}

#[test]
fn a_group_limit_is_refused_remotely_with_its_message() {
    assert_eq!(
        refused_text(&["--group-limit", "100"]),
        "`--group-limit` is not run remotely: it changes the configuration of a node for one run, and the remote rig starts no node"
    );
}
