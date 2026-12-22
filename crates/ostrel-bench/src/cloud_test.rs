use std::cell::RefCell;

use ostrel_bench::remote::NodeUrls;
use ostrel_bench::reset::Attempt;

use super::{Access, Cloud, Connected};

fn build_info(version: &str) -> String {
    format!(
        "# TYPE ostrel_build_info gauge\nostrel_build_info{{version=\"{version}\",protocol=\"v1\",node=\"n\"}} 1\n"
    )
}

/// Nodes that a reset replaces: each generation is at other addresses, and answers for them alone.
struct Moving {
    generation: RefCell<usize>,
    asked: RefCell<Vec<String>>,
    nodes: usize,
    not_ready: Option<String>,
    version_of: fn(usize, usize) -> String,
}

impl Moving {
    fn new(nodes: usize) -> Self {
        Self {
            generation: RefCell::new(1),
            asked: RefCell::new(Vec::new()),
            nodes,
            not_ready: None,
            version_of: |_generation, _node| env!("CARGO_PKG_VERSION").to_owned(),
        }
    }

    fn replace(&self) {
        *self.generation.borrow_mut() += 1;
    }

    fn url(&self, port: &str, node: usize) -> String {
        format!(
            "http://g{}-n{node}.invalid:{port}",
            self.generation.borrow()
        )
    }

    fn asked(&self) -> Vec<String> {
        self.asked.borrow().clone()
    }

    fn note(&self, what: &str, of: &str) {
        self.asked.borrow_mut().push(format!("{what} {of}"));
    }
}

impl Access for Moving {
    type Caller = String;

    fn resolve(&self) -> impl Future<Output = Result<Vec<NodeUrls>, String>> {
        self.note("resolve", "");
        std::future::ready(Ok((0..self.nodes)
            .map(|node| {
                NodeUrls::new(
                    &self.url("7700", node),
                    &self.url("7710", node),
                    &self.url("9090", node),
                )
            })
            .collect()))
    }

    fn ready(&self, ops: &str) -> impl Future<Output = bool> {
        self.note("ready", ops);
        std::future::ready(self.not_ready.as_deref() != Some(ops))
    }

    fn metrics(&self, ops: &str) -> impl Future<Output = Result<String, String>> {
        self.note("metrics", ops);
        let generation = *self.generation.borrow();
        std::future::ready(
            (0..self.nodes)
                .find(|node| self.url("9090", *node) == ops)
                .map(|node| build_info(&(self.version_of)(generation, node)))
                .ok_or_else(|| format!("{ops} is not a node of generation {generation}")),
        )
    }

    fn control_token(&self, data: &str) -> impl Future<Output = Result<String, String>> {
        self.note("token", data);
        std::future::ready(Ok(format!(
            "token-of-generation-{}",
            self.generation.borrow()
        )))
    }

    fn caller(&self, data: &str) -> impl Future<Output = Result<String, String>> {
        self.note("caller", data);
        std::future::ready(Ok(data.to_owned()))
    }
}

fn connected(attempt: Attempt<Connected<String>>) -> Connected<String> {
    match attempt {
        Attempt::Ready(connected) => connected,
        Attempt::NotYet(why) => panic!("not yet: {why}"),
        Attempt::Refused(why) => panic!("refused: {why}"),
    }
}

#[tokio::test]
async fn the_first_try_resolves_checks_the_version_takes_the_token_and_connects_a_caller_to_each_node()
 {
    let cloud = Cloud {
        access: Moving::new(3),
        expected: 3,
    };
    let first = connected(cloud.try_connect().await);
    assert_eq!(first.callers.len(), 3);
    assert_eq!(first.control_token, "token-of-generation-1");
    assert_eq!(
        cloud.access.asked(),
        [
            "resolve ",
            "ready http://g1-n0.invalid:9090",
            "ready http://g1-n1.invalid:9090",
            "ready http://g1-n2.invalid:9090",
            "metrics http://g1-n0.invalid:9090",
            "metrics http://g1-n1.invalid:9090",
            "metrics http://g1-n2.invalid:9090",
            "token http://g1-n0.invalid:7700",
            "caller http://g1-n0.invalid:7700",
            "caller http://g1-n1.invalid:7700",
            "caller http://g1-n2.invalid:7700",
        ]
    );
}

#[tokio::test]
async fn after_a_reset_the_nodes_are_resolved_again_and_everything_is_asked_of_the_new_addresses() {
    let cloud = Cloud {
        access: Moving::new(3),
        expected: 3,
    };
    connected(cloud.try_connect().await);
    cloud.access.replace();
    cloud.access.asked.borrow_mut().clear();
    let second = connected(cloud.try_connect().await);
    assert_eq!(second.control_token, "token-of-generation-2");
    assert_eq!(
        second.callers,
        [
            "http://g2-n0.invalid:7700",
            "http://g2-n1.invalid:7700",
            "http://g2-n2.invalid:7700"
        ]
    );
    let asked = cloud.access.asked();
    assert!(asked.iter().all(|line| !line.contains("g1-")), "{asked:?}");
    assert_eq!(
        asked
            .iter()
            .filter(|line| line.starts_with("resolve"))
            .count(),
        1
    );
    assert_eq!(
        asked
            .iter()
            .filter(|line| line.starts_with("metrics"))
            .count(),
        3
    );
    assert_eq!(
        asked
            .iter()
            .filter(|line| line.starts_with("token"))
            .count(),
        1
    );
    assert_eq!(
        second
            .nodes
            .iter()
            .map(|node| node.ops.as_str())
            .collect::<Vec<_>>(),
        [
            "http://g2-n0.invalid:9090",
            "http://g2-n1.invalid:9090",
            "http://g2-n2.invalid:9090"
        ]
    );
}

#[tokio::test]
async fn a_node_the_reset_made_outside_the_support_window_is_refused_by_the_version_check_of_the_new_addresses()
 {
    let mut moving = Moving::new(3);
    moving.version_of = |generation, node| {
        if generation == 2 && node == 1 {
            "99.0.0".to_owned()
        } else {
            env!("CARGO_PKG_VERSION").to_owned()
        }
    };
    let cloud = Cloud {
        access: moving,
        expected: 3,
    };
    connected(cloud.try_connect().await);
    cloud.access.replace();
    let Attempt::Refused(why) = cloud.try_connect().await else {
        panic!("a node of the new generation is outside the window");
    };
    assert!(why.contains("g2-n1.invalid"), "{why}");
}

#[tokio::test]
async fn a_resolution_with_other_nodes_than_expected_is_tried_again_and_nothing_else_is_asked() {
    let cloud = Cloud {
        access: Moving::new(4),
        expected: 3,
    };
    let Attempt::NotYet(why) = cloud.try_connect().await else {
        panic!("four nodes were resolved, three expected");
    };
    assert_eq!(why, "4 nodes resolved, 3 expected");
    assert_eq!(cloud.access.asked(), ["resolve "]);
}

#[tokio::test]
async fn a_node_that_is_not_ready_is_named_and_the_nodes_after_it_are_not_asked() {
    let mut moving = Moving::new(3);
    moving.not_ready = Some("http://g1-n1.invalid:9090".to_owned());
    let cloud = Cloud {
        access: moving,
        expected: 3,
    };
    let Attempt::NotYet(why) = cloud.try_connect().await else {
        panic!("a node is not ready");
    };
    assert_eq!(why, "node http://g1-n1.invalid:9090 is not ready");
    assert!(
        !cloud
            .access
            .asked()
            .iter()
            .any(|line| line.contains("n2") || line.starts_with("metrics")),
        "{:?}",
        cloud.access.asked()
    );
}
