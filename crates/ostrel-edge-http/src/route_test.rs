use super::*;

fn post(path: &str) -> Result<Route, RouteError> {
    route_of(&Method::POST, path)
}

fn get(path: &str) -> Result<Route, RouteError> {
    route_of(&Method::GET, path)
}

fn invoke(op: &str) -> Route {
    Route::Invoke { op: op.to_owned() }
}

#[test]
fn an_op_id_with_a_slash_is_one_op() {
    assert_eq!(
        post("/v1/ops/acme.orders.v1.Orders/Create"),
        Ok(invoke("acme.orders.v1.Orders/Create"))
    );
}

#[test]
fn a_cancel_suffix_on_the_last_segment_cancels_by_key() {
    assert_eq!(
        post("/v1/ops/acme.orders.v1.Orders/Create:cancel"),
        Ok(Route::CancelByKey {
            op: "acme.orders.v1.Orders/Create".to_owned()
        })
    );
}

#[test]
fn an_op_whose_method_is_named_cancel_is_called_not_cancelled() {
    assert_eq!(
        post("/v1/ops/acme.orders.v1.Orders/cancel"),
        Ok(invoke("acme.orders.v1.Orders/cancel"))
    );
    assert_eq!(
        post("/v1/ops/acme.orders.v1.Orders/Cancel:cancel"),
        Ok(Route::CancelByKey {
            op: "acme.orders.v1.Orders/Cancel".to_owned()
        })
    );
}

#[test]
fn only_the_end_of_the_path_is_a_cancel_suffix() {
    assert_eq!(
        post("/v1/ops/acme.orders.v1.Orders:cancel/Create"),
        Ok(invoke("acme.orders.v1.Orders:cancel/Create"))
    );
    assert_eq!(
        post("/v1/ops/acme.orders.v1.Orders/Create:cancel:cancel"),
        Ok(Route::CancelByKey {
            op: "acme.orders.v1.Orders/Create:cancel".to_owned()
        })
    );
}

#[test]
fn a_path_that_names_nothing_to_call_or_cancel_is_not_found() {
    for path in [
        "/v1/ops/",
        "/v1/ops/:cancel",
        "/v1/ops/acme.orders.v1.Orders/",
        "/v1/calls/",
        "/v1/calls/:cancel",
        "/v1/calls//events",
        "/v1/calls/c_1/",
        "/v1/",
        "/v1",
        "/",
        "/v2/ops/acme.orders.v1.Orders/Create",
        "/v1/operations/acme.orders.v1.Orders/Create",
    ] {
        assert_eq!(post(path), Err(RouteError::NotFound), "{path}");
        assert_eq!(get(path), Err(RouteError::NotFound), "{path}");
    }
}

#[test]
fn the_call_routes_are_told_apart_by_their_last_segment() {
    assert_eq!(
        get("/v1/calls/c_01J"),
        Ok(Route::Call {
            call_id: "c_01J".to_owned()
        })
    );
    assert_eq!(
        get("/v1/calls/c_01J/events"),
        Ok(Route::CallEvents {
            call_id: "c_01J".to_owned()
        })
    );
    assert_eq!(
        post("/v1/calls/c_01J:cancel"),
        Ok(Route::CancelCall {
            call_id: "c_01J".to_owned()
        })
    );
}

#[test]
fn a_route_that_takes_another_method_names_the_one_it_takes() {
    assert_eq!(
        get("/v1/ops/acme.orders.v1.Orders/Create"),
        Err(RouteError::MethodNotAllowed {
            allow: Method::POST
        })
    );
    assert_eq!(
        get("/v1/ops/acme.orders.v1.Orders/Create:cancel"),
        Err(RouteError::MethodNotAllowed {
            allow: Method::POST
        })
    );
    assert_eq!(
        post("/v1/calls/c_01J"),
        Err(RouteError::MethodNotAllowed { allow: Method::GET })
    );
    assert_eq!(
        post("/v1/calls/c_01J/events"),
        Err(RouteError::MethodNotAllowed { allow: Method::GET })
    );
    assert_eq!(
        get("/v1/calls/c_01J:cancel"),
        Err(RouteError::MethodNotAllowed {
            allow: Method::POST
        })
    );
    assert_eq!(
        route_of(&Method::PUT, "/v1/calls/c_01J"),
        Err(RouteError::MethodNotAllowed { allow: Method::GET })
    );
}

#[test]
fn an_encoded_slash_and_colon_are_the_characters_they_stand_for() {
    assert_eq!(
        post("/v1/ops/acme.orders.v1.Orders%2FCreate"),
        Ok(invoke("acme.orders.v1.Orders/Create"))
    );
    assert_eq!(
        post("/v1/ops/acme.orders.v1.Orders%2FCreate%3Acancel"),
        Ok(Route::CancelByKey {
            op: "acme.orders.v1.Orders/Create".to_owned()
        })
    );
    assert_eq!(
        post("/v1/calls/c_01J%3Acancel"),
        Ok(Route::CancelCall {
            call_id: "c_01J".to_owned()
        })
    );
}

#[test]
fn a_second_level_of_encoding_stays_literal_and_names_no_cancel() {
    assert_eq!(
        post("/v1/ops/acme.orders.v1.Orders/Create%253Acancel"),
        Ok(invoke("acme.orders.v1.Orders/Create%3Acancel"))
    );
    assert_eq!(
        post("/v1/ops/acme.orders.v1.Orders%252FCreate"),
        Ok(invoke("acme.orders.v1.Orders%2FCreate"))
    );
}

#[test]
fn a_path_that_is_not_utf8_once_decoded_is_not_found() {
    assert_eq!(
        post("/v1/ops/acme.orders.v1.Orders/%ff"),
        Err(RouteError::NotFound)
    );
}
