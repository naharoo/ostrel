use super::Rpc;

#[test]
fn each_gateway_path_names_its_rpc() {
    for (path, rpc) in [
        ("/ostrel.gateway.v1.Gateway/Invoke", Rpc::Invoke),
        ("/ostrel.gateway.v1.Gateway/Attach", Rpc::Attach),
        ("/ostrel.gateway.v1.Gateway/Cancel", Rpc::Cancel),
        ("/ostrel.gateway.v1.Gateway/GetCall", Rpc::GetCall),
        ("/ostrel.gateway.v1.Gateway/Session", Rpc::Session),
    ] {
        assert_eq!(Rpc::from_path(path), Some(rpc), "{path}");
    }
}

#[test]
fn a_path_that_is_not_a_gateway_rpc_names_none() {
    assert_eq!(Rpc::from_path("/ostrel.gateway.v1.Gateway/Nope"), None);
    assert_eq!(Rpc::from_path("/other.Service/Invoke"), None);
    assert_eq!(Rpc::from_path("/oauth2/token"), None);
}

#[test]
fn invoke_attach_and_session_stream_and_the_others_do_not() {
    assert_eq!(
        Rpc::ALL.map(Rpc::is_streaming),
        [true, true, false, false, true, false]
    );
}

#[test]
fn each_gateway_rpc_names_the_types_of_its_messages() {
    let types: Vec<_> = Rpc::ALL
        .into_iter()
        .map(|rpc| (rpc.client_type(), rpc.server_type()))
        .collect();
    assert_eq!(
        types,
        vec![
            (
                Some("ostrel.gateway.v1.InvokeClientFrame"),
                Some("ostrel.gateway.v1.InvokeServerFrame")
            ),
            (
                Some("ostrel.gateway.v1.AttachClientFrame"),
                Some("ostrel.gateway.v1.InvokeServerFrame")
            ),
            (
                Some("ostrel.gateway.v1.CancelRequest"),
                Some("ostrel.gateway.v1.CancelResponse")
            ),
            (
                Some("ostrel.gateway.v1.GetCallRequest"),
                Some("ostrel.gateway.v1.CallStatus")
            ),
            (
                Some("ostrel.gateway.v1.SessionClientFrame"),
                Some("ostrel.gateway.v1.SessionServerFrame")
            ),
            (None, None),
        ]
    );
}
