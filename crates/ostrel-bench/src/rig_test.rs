use std::path::Path;
use std::time::Duration;

use ostrel_bench::args::Options;

use super::{Settings, cluster_options_of};

fn options(args: &[&str]) -> Options {
    Options::parse(
        args.iter().map(|arg| (*arg).to_owned()),
        Path::new("/target/release"),
    )
    .unwrap()
}

#[test]
fn a_latency_asked_for_is_put_on_the_link_of_every_cluster_whichever_the_backend() {
    for backend in ["redis", "postgres"] {
        let cluster = cluster_options_of(
            &options(&["--backend", backend, "--backend-latency-ms", "7"]),
            &Settings::default(),
        );

        assert_eq!(
            cluster.extra.backend_latency,
            Some(Duration::from_millis(7)),
            "{backend}"
        );
    }
}

#[test]
fn no_latency_asked_for_leaves_the_link_alone() {
    let cluster = cluster_options_of(&options(&["--backend", "postgres"]), &Settings::default());

    assert_eq!(cluster.extra.backend_latency, None);
}
