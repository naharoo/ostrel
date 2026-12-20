use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use prost_reflect::MethodDescriptor;

/// The exchange pattern the `stream` keywords of an rpc declare; never `EXCHANGE_PATTERN_UNSPECIFIED`.
pub fn exchange_pattern(method: &MethodDescriptor) -> ExchangePattern {
    match (method.is_client_streaming(), method.is_server_streaming()) {
        (false, false) => ExchangePattern::RequestResponse,
        (false, true) => ExchangePattern::RequestStream,
        (true, false) => ExchangePattern::StreamRequest,
        (true, true) => ExchangePattern::Channel,
    }
}

#[cfg(test)]
#[path = "exchange_pattern_test.rs"]
mod exchange_pattern_test;
