use super::*;
use crate::contract_descriptor::test_support::orders_pool;

#[test]
fn exchange_pattern_follows_the_stream_keywords() {
    let pool = orders_pool(
        r"
message M {}
service Orders {
  rpc Unary(M) returns (M);
  rpc Download(M) returns (stream M);
  rpc Upload(stream M) returns (M);
  rpc Chat(stream M) returns (stream M);
}
",
    );
    let orders = pool.get_service_by_name("acme.orders.v1.Orders").unwrap();

    assert_eq!(
        orders
            .methods()
            .map(|method| exchange_pattern(&method))
            .collect::<Vec<_>>(),
        vec![
            ExchangePattern::RequestResponse,
            ExchangePattern::RequestStream,
            ExchangePattern::StreamRequest,
            ExchangePattern::Channel,
        ]
    );
}
