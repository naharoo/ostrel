use ostrel_config::ClusterConfig;

use super::*;

const ALL_PATTERNS: [ExchangePattern; 4] = [
    ExchangePattern::RequestResponse,
    ExchangePattern::RequestStream,
    ExchangePattern::StreamRequest,
    ExchangePattern::Channel,
];

/// `grpc-internal` serves `internal`; `http-public` serves `public` and `partners`; `both` serves `shared` over
/// both kinds.
fn listeners() -> Vec<ListenerConfig> {
    ClusterConfig::from_yaml(
        "\
cluster:
  name: test
backend:
  kind: memory
listeners:
  - name: grpc-internal
    kind: grpc
    bind: 0.0.0.0:7700
    expose: [internal]
  - name: http-public
    kind: http
    bind: 0.0.0.0:7701
    expose: [public, partners]
  - name: grpc-shared
    kind: grpc
    bind: 0.0.0.0:7702
    expose: [shared]
  - name: http-shared
    kind: http
    bind: 0.0.0.0:7703
    expose: [shared]
",
    )
    .expect("test config parses")
    .listeners
}

fn labels(texts: &[&str]) -> Vec<String> {
    texts.iter().map(|text| (*text).to_owned()).collect()
}

#[test]
fn grpc_supports_every_exchange_pattern_with_both_dispatches() {
    for pattern in ALL_PATTERNS {
        for dispatch in [Dispatch::Unicast, Dispatch::Broadcast] {
            assert!(
                listener_supports(ListenerKind::Grpc, pattern, dispatch),
                "grpc supports {pattern:?} {dispatch:?}"
            );
        }
    }
}

#[test]
fn http_supports_request_response_with_both_dispatches() {
    assert_eq!(
        [Dispatch::Unicast, Dispatch::Broadcast].map(|dispatch| listener_supports(
            ListenerKind::Http,
            ExchangePattern::RequestResponse,
            dispatch
        )),
        [true, true]
    );
}

#[test]
fn http_supports_request_stream_unicast_only() {
    assert_eq!(
        [Dispatch::Unicast, Dispatch::Broadcast].map(|dispatch| listener_supports(
            ListenerKind::Http,
            ExchangePattern::RequestStream,
            dispatch
        )),
        [true, false]
    );
}

#[test]
fn http_supports_neither_stream_request_nor_channel() {
    assert_eq!(
        [ExchangePattern::StreamRequest, ExchangePattern::Channel]
            .map(|pattern| { listener_supports(ListenerKind::Http, pattern, Dispatch::Unicast) }),
        [false, false]
    );
}

#[test]
fn no_listener_supports_an_unspecified_exchange_pattern_or_dispatch() {
    let supported: Vec<bool> = [ListenerKind::Grpc, ListenerKind::Http]
        .into_iter()
        .flat_map(|kind| {
            [
                listener_supports(kind, ExchangePattern::Unspecified, Dispatch::Unicast),
                listener_supports(
                    kind,
                    ExchangePattern::RequestResponse,
                    Dispatch::Unspecified,
                ),
            ]
        })
        .collect();

    assert_eq!(supported, [false; 4]);
}

#[test]
fn labels_served_by_a_listener_supporting_the_op_are_servable() {
    assert_eq!(
        unservable_labels(
            &listeners(),
            ExchangePattern::RequestResponse,
            Dispatch::Unicast,
            &labels(&["internal", "public"])
        ),
        Vec::<UnservableLabel>::new()
    );
}

#[test]
fn a_label_no_listener_serves_is_unservable() {
    assert_eq!(
        unservable_labels(
            &listeners(),
            ExchangePattern::RequestResponse,
            Dispatch::Unicast,
            &labels(&["internal", "nowhere"])
        ),
        [UnservableLabel {
            label: "nowhere".to_owned(),
            reason: Unservable::NoListener,
        }]
    );
}

#[test]
fn a_label_whose_listeners_do_not_support_the_exchange_pattern_is_unservable() {
    assert_eq!(
        unservable_labels(
            &listeners(),
            ExchangePattern::Channel,
            Dispatch::Unicast,
            &labels(&["internal", "public"])
        ),
        [UnservableLabel {
            label: "public".to_owned(),
            reason: Unservable::ExchangePatternUnsupported {
                exchange_pattern: ExchangePattern::Channel,
                dispatch: Dispatch::Unicast,
            },
        }]
    );
}

#[test]
fn one_supporting_listener_among_several_serving_a_label_is_enough() {
    assert_eq!(
        unservable_labels(
            &listeners(),
            ExchangePattern::Channel,
            Dispatch::Unicast,
            &labels(&["shared"])
        ),
        Vec::<UnservableLabel>::new()
    );
}

#[test]
fn unservable_labels_are_listed_in_expose_order() {
    assert_eq!(
        unservable_labels(
            &listeners(),
            ExchangePattern::StreamRequest,
            Dispatch::Unicast,
            &labels(&["partners", "internal", "nowhere", "public"])
        ),
        [
            UnservableLabel {
                label: "partners".to_owned(),
                reason: Unservable::ExchangePatternUnsupported {
                    exchange_pattern: ExchangePattern::StreamRequest,
                    dispatch: Dispatch::Unicast,
                },
            },
            UnservableLabel {
                label: "nowhere".to_owned(),
                reason: Unservable::NoListener,
            },
            UnservableLabel {
                label: "public".to_owned(),
                reason: Unservable::ExchangePatternUnsupported {
                    exchange_pattern: ExchangePattern::StreamRequest,
                    dispatch: Dispatch::Unicast,
                },
            },
        ]
    );
}

#[test]
fn an_op_exposed_nowhere_has_no_unservable_label() {
    assert_eq!(
        unservable_labels(
            &listeners(),
            ExchangePattern::RequestResponse,
            Dispatch::Unicast,
            &[]
        ),
        Vec::<UnservableLabel>::new()
    );
}

#[test]
fn unservable_label_messages_name_the_label_and_why() {
    assert_eq!(
        [
            UnservableLabel {
                label: "nowhere".to_owned(),
                reason: Unservable::NoListener,
            }
            .to_string(),
            UnservableLabel {
                label: "public".to_owned(),
                reason: Unservable::ExchangePatternUnsupported {
                    exchange_pattern: ExchangePattern::Channel,
                    dispatch: Dispatch::Unicast,
                },
            }
            .to_string(),
        ],
        [
            "label `nowhere` is served by no listener",
            "no listener serving label `public` supports CHANNEL with UNICAST dispatch",
        ]
    );
}
