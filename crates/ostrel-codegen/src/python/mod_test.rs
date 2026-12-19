use super::*;
use crate::contract::Contract;
use crate::parameters::PythonStubParameters;
use crate::test_support::{ORDERS_FILE, ORDERS_HEADER, request_of, reversed_request_of};

const PARAMETER: &str = "lang=python";
const STUB: &str = "acme/orders/v1/orders_ostrel.py";

const ONE_OP: &str = r"
message CreateOrderRequest { string order_id = 1; }
message CreateOrderResponse {}
service Orders {
  rpc Create(CreateOrderRequest) returns (CreateOrderResponse);
}
";

fn contract_of(body: &str, parameter: &str) -> Contract {
    Contract::of_request(&request_of(
        &[(ORDERS_FILE, &format!("{ORDERS_HEADER}{body}"))],
        parameter,
    ))
    .expect("the test contract reads")
}

fn try_generate(body: &str, parameter: &str) -> Result<Vec<GeneratedFile>, PythonStubError> {
    generate(&contract_of(body, parameter), &parameters_of(parameter))
}

fn parameters_of(parameter: &str) -> PythonStubParameters {
    parameter.parse().expect("the parameters parse")
}

fn stub_of(body: &str) -> String {
    let files = try_generate(body, PARAMETER).expect("the test contract generates");
    files[0].content().to_owned()
}

fn error_of(body: &str) -> String {
    try_generate(body, PARAMETER)
        .expect_err("the contract is refused")
        .to_string()
}

#[track_caller]
fn assert_declares(source: &str, declaration: &str) {
    assert!(
        source.contains(declaration),
        "the stub does not declare\n{declaration}\n\nit is\n{source}"
    );
}

#[track_caller]
fn assert_does_not_declare(source: &str, declaration: &str) {
    assert!(
        !source.contains(declaration),
        "the stub declares\n{declaration}\n\nand should not"
    );
}

#[test]
fn a_contract_generates_one_module_in_the_package_of_its_messages() {
    let files = try_generate(ONE_OP, PARAMETER).expect("the contract generates");

    let names: Vec<&str> = files.iter().map(GeneratedFile::name).collect();
    assert_eq!(names, [STUB]);
}

#[test]
fn the_python_package_parameter_is_a_root_the_message_modules_and_the_stub_are_under() {
    let files = try_generate(ONE_OP, "lang=python,python_package=gen").expect("generates");

    assert_eq!(files[0].name(), "gen/acme/orders/v1/orders_ostrel.py");
    assert_declares(
        files[0].content(),
        "from gen.acme.orders.v1 import orders_pb2 as _pb0\n",
    );
}

const ITEM_HEADER: &str = "syntax = \"proto3\";\npackage acme.orders.v1;\n";

fn stub_of_files(files: &[(&str, &str)], parameter: &str) -> Vec<GeneratedFile> {
    let contract = Contract::of_request(&request_of(files, parameter)).expect("the contract reads");
    generate(&contract, &parameters_of(parameter)).expect("the contract generates")
}

#[test]
fn a_package_spread_over_directories_imports_each_module_from_the_directory_of_its_file() {
    let orders = format!(
        "{ORDERS_HEADER}import \"acme/orders/v1/types/item.proto\";\nmessage CreateOrderResponse {{}}\nservice Orders {{ rpc Create(Item) returns (CreateOrderResponse); }}\n"
    );
    let item = format!("{ITEM_HEADER}message Item {{}}\n");

    let files = stub_of_files(
        &[
            (ORDERS_FILE, &orders),
            ("acme/orders/v1/types/item.proto", &item),
        ],
        PARAMETER,
    );

    assert_declares(
        files[0].content(),
        "from acme.orders.v1 import orders_pb2 as _pb",
    );
    assert_declares(
        files[0].content(),
        "from acme.orders.v1.types import item_pb2 as _pb",
    );
}

#[test]
fn two_files_of_one_stem_in_two_directories_are_two_modules() {
    let orders = format!(
        "{ORDERS_HEADER}import \"acme/orders/v1/legacy/orders.proto\";\nmessage CreateOrderResponse {{}}\nservice Orders {{ rpc Create(Item) returns (CreateOrderResponse); }}\n"
    );
    let legacy = format!("{ITEM_HEADER}message Item {{}}\n");

    let files = stub_of_files(
        &[
            (ORDERS_FILE, &orders),
            ("acme/orders/v1/legacy/orders.proto", &legacy),
        ],
        PARAMETER,
    );

    assert_declares(
        files[0].content(),
        "from acme.orders.v1 import orders_pb2 as _pb",
    );
    assert_declares(
        files[0].content(),
        "from acme.orders.v1.legacy import orders_pb2 as _pb",
    );
}

#[test]
fn a_file_that_is_not_under_the_path_of_its_protobuf_package_is_imported_from_where_it_is() {
    let source = format!("{ORDERS_HEADER}{ONE_OP}");

    let files = stub_of_files(&[("api/orders.proto", &source)], PARAMETER);

    assert_eq!(files[0].name(), "api/orders_ostrel.py");
    assert_declares(files[0].content(), "from api import orders_pb2 as _pb0\n");
}

#[test]
fn a_file_at_the_root_is_imported_as_a_top_level_module() {
    let source = format!("{ORDERS_HEADER}{ONE_OP}");

    let files = stub_of_files(&[("orders.proto", &source)], PARAMETER);

    assert_eq!(files[0].name(), "orders_ostrel.py");
    assert_declares(files[0].content(), "import orders_pb2 as _pb0\n");
    assert_does_not_declare(files[0].content(), "from  import");
}

#[test]
fn a_file_under_a_directory_that_is_a_python_keyword_is_refused_because_its_module_cannot_be_imported()
 {
    let source = format!("{ORDERS_HEADER}{ONE_OP}");

    for (path, keyword) in [
        ("acme/class/v1/orders.proto", "class"),
        ("async/orders.proto", "async"),
        ("acme/orders/import/orders.proto", "import"),
    ] {
        let contract =
            Contract::of_request(&request_of(&[(path, &source)], PARAMETER)).expect("it reads");

        assert_eq!(
            generate(&contract, &parameters_of(PARAMETER))
                .expect_err("the keyword is refused")
                .to_string(),
            format!(
                "`{path}` generates the Python identifier `{keyword}`, which is a keyword of Python"
            ),
            "{path}"
        );
    }
}

#[test]
fn a_file_whose_directory_or_name_is_no_python_identifier_is_refused() {
    let source = format!("{ORDERS_HEADER}{ONE_OP}");

    for (path, name) in [
        ("acme/1abc/v1/orders.proto", "1abc"),
        ("acme/9/orders.proto", "9"),
        ("acme/$x/orders.proto", "$x"),
        ("acme/a b/orders.proto", "a b"),
        ("acme/a.b/v1/orders.proto", "a.b"),
        ("acme/orders/v1/1x.proto", "1x"),
        ("acme/orders/v1/a.b.proto", "a.b"),
    ] {
        let contract =
            Contract::of_request(&request_of(&[(path, &source)], PARAMETER)).expect("it reads");

        assert_eq!(
            generate(&contract, &parameters_of(PARAMETER))
                .expect_err("the name is refused")
                .to_string(),
            format!(
                "`{path}` generates the Python name `{name}`, which is no identifier of Python"
            ),
            "{path}"
        );
    }
}

#[test]
fn a_dashed_directory_or_file_name_is_an_identifier_once_the_generator_has_made_it_one() {
    let source = format!("{ORDERS_HEADER}{ONE_OP}");

    for path in [
        "acme/my-dir/v1/orders.proto",
        "acme/orders/v1/my-file.proto",
        "acme/x-1/orders.proto",
    ] {
        let contract =
            Contract::of_request(&request_of(&[(path, &source)], PARAMETER)).expect("it reads");

        assert!(
            generate(&contract, &parameters_of(PARAMETER)).is_ok(),
            "{path}"
        );
    }
}

#[test]
fn a_file_named_like_a_python_keyword_is_no_keyword_because_its_module_ends_in_pb2() {
    let source = format!("{ORDERS_HEADER}{ONE_OP}");

    let contract = Contract::of_request(&request_of(
        &[("acme/orders/v1/class.proto", &source)],
        PARAMETER,
    ))
    .expect("it reads");

    assert!(generate(&contract, &parameters_of(PARAMETER)).is_ok());
}

#[test]
fn a_stub_names_its_contract_and_imports_what_it_uses_in_the_order_its_readers_expect() {
    let stub = stub_of(ONE_OP);

    assert!(
        stub.starts_with(
            "# Generated by protoc-gen-ostrel from the contract `acme.orders.v1`. Do not edit.\n\nfrom __future__ import annotations\n\nimport abc as _abc\nimport base64 as _base64\nfrom typing import Final as _Final\nfrom typing import Unpack as _Unpack\n\nimport ostrel as _sdk\nfrom acme.orders.v1 import orders_pb2 as _pb0\n"
        ),
        "{stub}"
    );
}

#[test]
fn warnings_are_imported_only_by_a_stub_that_deprecates_an_op() {
    let plain = stub_of(ONE_OP);
    let deprecated = stub_of(
        "message M {}\nservice Orders { rpc Create(M) returns (M) { option deprecated = true; } }",
    );

    assert_does_not_declare(&plain, "warnings");
    assert_declares(
        &deprecated,
        "import base64 as _base64\nimport warnings as _warnings\nfrom typing import Final as _Final\n",
    );
}

#[test]
fn every_op_of_a_service_has_a_constant_named_after_its_method() {
    let stub = stub_of(
        r"
message M {}
service Orders {
  rpc Create(M) returns (M);
  rpc CancelOrder(M) returns (M);
}
",
    );

    assert_declares(
        &stub,
        "class Orders:\n    \"\"\"The ops of the service `acme.orders.v1.Orders`.\"\"\"\n\n    CREATE: _Final = \"acme.orders.v1.Orders/Create\"\n    CANCEL_ORDER: _Final = \"acme.orders.v1.Orders/CancelOrder\"\n",
    );
}

#[test]
fn the_hash_the_runtime_range_and_the_check_of_that_range_are_declared_before_any_op() {
    let contract = contract_of(ONE_OP, PARAMETER);
    let stub = stub_of(ONE_OP);

    assert_declares(
        &stub,
        &format!(
            "CONTENT_HASH: _Final = \"{}\"\n",
            contract.descriptor_set().content_hash()
        ),
    );
    assert_declares(
        &stub,
        &format!(
            "REQUIRED_RUNTIME: _Final = \"^{}\"\n",
            env!("CARGO_PKG_VERSION")
        ),
    );
    let check = stub
        .find("_sdk.require_runtime(REQUIRED_RUNTIME)\n")
        .expect("checks");
    let first_op = stub.find("_sdk.UnaryOp[").expect("declares an op");
    assert!(check < first_op);
}

#[test]
fn the_descriptor_set_is_base64_that_decodes_to_the_canonical_bytes() {
    let contract = contract_of(ONE_OP, PARAMETER);
    let stub = stub_of(ONE_OP);

    assert_declares(&stub, "DESCRIPTOR_SET: _Final = _base64.b64decode(\n");
    let literals: Vec<&str> = stub
        .lines()
        .skip_while(|line| !line.starts_with("DESCRIPTOR_SET"))
        .skip(1)
        .take_while(|line| *line != ")")
        .map(|line| line.trim().trim_matches('"'))
        .collect();
    assert_ne!(literals.len(), 0);
    assert_eq!(
        decode_base64(&literals.concat()),
        contract.descriptor_set().as_bytes()
    );
}

#[test]
fn a_unary_op_has_a_call_a_start_and_an_attach() {
    let stub = stub_of(ONE_OP);

    assert_declares(
        &stub,
        "class OrdersClient:\n    \"\"\"A caller's client of the service `acme.orders.v1.Orders`.\"\"\"\n\n    def __init__(self, ostrel: _sdk.Ostrel) -> None:\n        self._ostrel = ostrel\n",
    );
    assert_declares(
        &stub,
        "    async def create(\n        self,\n        request: _pb0.CreateOrderRequest,\n        **options: _Unpack[_sdk.CallOptions],\n    ) -> _pb0.CreateOrderResponse:\n        return await self._ostrel.call(_orders_create_op, request, **options)\n",
    );
    assert_declares(
        &stub,
        "    async def start_create(\n        self,\n        request: _pb0.CreateOrderRequest,\n        **options: _Unpack[_sdk.CallOptions],\n    ) -> _sdk.CallHandle[_pb0.CreateOrderResponse]:\n        return await self._ostrel.start(_orders_create_op, request, **options)\n",
    );
    assert_declares(
        &stub,
        "    async def attach_create(\n        self,\n        call_id: str,\n        **options: _Unpack[_sdk.CallOptions],\n    ) -> _sdk.Attachment[_pb0.CreateOrderResponse]:\n        return await self._ostrel.attach(_orders_create_op, call_id, **options)\n",
    );
}

#[test]
fn an_op_is_declared_once_with_its_message_classes_and_its_errors() {
    let stub = stub_of(ONE_OP);

    assert_declares(
        &stub,
        "_orders_create_op = _sdk.UnaryOp[\n    _pb0.CreateOrderRequest, _pb0.CreateOrderResponse, OrdersCreateError\n](\n    id=Orders.CREATE,\n    content_hash=CONTENT_HASH,\n    request_type_name=\"acme.orders.v1.CreateOrderRequest\",\n    request=_pb0.CreateOrderRequest,\n    response=_pb0.CreateOrderResponse,\n    errors=(),\n)\n",
    );
}

#[test]
fn the_declared_errors_of_an_op_are_exception_classes_under_the_base_of_the_op() {
    let stub = stub_of(
        r#"
message M {}
message InsufficientStock {}
message Outer { message Failed {} }
service Orders {
  rpc Create(M) returns (M) {
    option (ostrel.op) = { errors: ["acme.orders.v1.InsufficientStock", "acme.orders.v1.Outer.Failed"] };
  }
}
"#,
    );

    assert_declares(
        &stub,
        "class OrdersCreateError(_sdk.DeclaredError):\n    \"\"\"The errors `acme.orders.v1.Orders/Create` declares.\"\"\"\n",
    );
    assert_declares(
        &stub,
        "class OrdersCreateInsufficientStock(OrdersCreateError, _sdk.Declared[_pb0.InsufficientStock]):\n    \"\"\"`acme.orders.v1.InsufficientStock`, which `acme.orders.v1.Orders/Create` declares.\"\"\"\n\n    type_name = \"acme.orders.v1.InsufficientStock\"\n    message_type = _pb0.InsufficientStock\n",
    );
    assert_declares(
        &stub,
        "class OrdersCreateFailed(OrdersCreateError, _sdk.Declared[_pb0.Outer.Failed]):\n",
    );
    assert_declares(
        &stub,
        "    errors=(OrdersCreateInsufficientStock, OrdersCreateFailed),\n",
    );
}

#[test]
fn an_op_that_declares_no_error_has_a_base_nothing_derives_from() {
    let stub = stub_of(ONE_OP);

    assert_declares(&stub, "class OrdersCreateError(_sdk.DeclaredError):\n");
    assert_declares(&stub, "    errors=(),\n");
}

#[test]
fn an_error_declared_by_the_service_defaults_is_declared_by_every_op() {
    let stub = stub_of(
        r#"
message M {}
message Oops {}
service Orders {
  option (ostrel.service_defaults) = { errors: ["acme.orders.v1.Oops"] };
  rpc Create(M) returns (M);
  rpc Amend(M) returns (M);
}
"#,
    );

    assert_declares(&stub, "class OrdersCreateOops(OrdersCreateError, ");
    assert_declares(&stub, "class OrdersAmendOops(OrdersAmendError, ");
}

#[test]
fn the_handler_has_a_method_per_op_and_the_function_that_builds_the_handlers_a_responder_serves() {
    let stub = stub_of(
        r"
message M {}
service Orders {
  rpc Create(M) returns (M);
  rpc Amend(M) returns (M);
}
",
    );

    assert_declares(
        &stub,
        "class OrdersHandler(_abc.ABC):\n    \"\"\"What a responder implements to serve the service: one method per op.\"\"\"\n\n    @_abc.abstractmethod\n    async def create(self, ctx: _sdk.Ctx, request: _pb0.M) -> _pb0.M: ...\n\n    @_abc.abstractmethod\n    async def amend(self, ctx: _sdk.Ctx, request: _pb0.M) -> _pb0.M: ...\n",
    );
    assert_declares(
        &stub,
        "def orders_handlers(handler: OrdersHandler) -> _sdk.Handlers:\n    \"\"\"The handlers of every op of the service, which a responder serves.\"\"\"\n    return _sdk.Handlers(\n        content_hash=CONTENT_HASH,\n        descriptor_set=DESCRIPTOR_SET,\n        entries=[\n            _sdk.unary_handler(_orders_create_op, handler.create),\n            _sdk.unary_handler(_orders_amend_op, handler.amend),\n        ],\n    )\n",
    );
}

#[test]
fn a_key_field_is_checked_by_the_op_and_a_delivery_at_least_once_marks_the_request_as_keyed() {
    let stub = stub_of(
        r#"
message M { string order_id = 1; }
service Orders {
  rpc Create(M) returns (M) {
    option (ostrel.op) = { delivery: AT_LEAST_ONCE idempotency: {key_field: "order_id"} };
  }
}
"#,
    );

    assert_declares(
        &stub,
        "def _orders_create_key_is_empty(request: _pb0.M) -> bool:\n    return request.order_id == \"\"\n",
    );
    assert_declares(
        &stub,
        "    at_least_once=True,\n    keying=\"request\",\n    key_field=_sdk.KeyField(path=\"order_id\", is_empty=_orders_create_key_is_empty),\n",
    );
}

#[test]
fn a_key_field_of_an_op_that_is_not_delivered_at_least_once_is_checked_and_marks_nothing() {
    let stub = stub_of(
        r#"
message M { string order_id = 1; }
service Orders {
  rpc Create(M) returns (M) { option (ostrel.op) = { idempotency: {key_field: "order_id"} }; }
}
"#,
    );

    assert_does_not_declare(&stub, "at_least_once");
    assert_does_not_declare(&stub, "keying");
    assert_declares(&stub, "key_field=_sdk.KeyField(path=\"order_id\"");
}

#[test]
fn the_emptiness_of_a_key_field_is_read_the_way_its_kind_and_its_path_make_it_empty() {
    let stub = stub_of(
        r#"
message Line { string sku = 1; }
message Counter { optional uint64 sequence = 1; }
message Entry { Counter counter = 1; }
message Batch { Entry entry = 1; }
message Step { uint64 sequence = 1; }
message Receipt { Step step = 1; }
message ByTag { bytes tag = 1; }
message Quote { Line line = 1; }
message Reservation { optional string reservation_id = 1; }
message Plain { uint64 sequence = 1; }
message Optional { optional uint32 sequence = 1; }
message Keyword { string from = 1; }
service Orders {
  rpc Text(Reservation) returns (Plain) { option (ostrel.op) = { idempotency: {key_field: "reservation_id"} }; }
  rpc Nested(Quote) returns (Plain) { option (ostrel.op) = { idempotency: {key_field: "line.sku"} }; }
  rpc Raw(ByTag) returns (Plain) { option (ostrel.op) = { idempotency: {key_field: "tag"} }; }
  rpc Always(Plain) returns (Plain) { option (ostrel.op) = { delivery: AT_LEAST_ONCE idempotency: {key_field: "sequence"} }; }
  rpc Present(Optional) returns (Plain) { option (ostrel.op) = { idempotency: {key_field: "sequence"} }; }
  rpc Behind(Receipt) returns (Plain) { option (ostrel.op) = { idempotency: {key_field: "step.sequence"} }; }
  rpc Deep(Batch) returns (Plain) { option (ostrel.op) = { idempotency: {key_field: "entry.counter.sequence"} }; }
  rpc Reserved(Keyword) returns (Plain) { option (ostrel.op) = { idempotency: {key_field: "from"} }; }
}
"#,
    );

    for check in [
        "def _orders_text_key_is_empty(request: _pb0.Reservation) -> bool:\n    return request.reservation_id == \"\"\n",
        "def _orders_nested_key_is_empty(request: _pb0.Quote) -> bool:\n    return not request.HasField(\"line\") or request.line.sku == \"\"\n",
        "def _orders_raw_key_is_empty(request: _pb0.ByTag) -> bool:\n    return request.tag == b\"\"\n",
        "def _orders_present_key_is_empty(request: _pb0.Optional) -> bool:\n    return not request.HasField(\"sequence\")\n",
        "def _orders_behind_key_is_empty(request: _pb0.Receipt) -> bool:\n    return not request.HasField(\"step\")\n",
        "def _orders_deep_key_is_empty(request: _pb0.Batch) -> bool:\n    return (\n        not request.HasField(\"entry\")\n        or not request.entry.HasField(\"counter\")\n        or not request.entry.counter.HasField(\"sequence\")\n    )\n",
        "def _orders_reserved_key_is_empty(request: _pb0.Keyword) -> bool:\n    return getattr(request, \"from\") == \"\"\n",
    ] {
        assert_declares(&stub, check);
    }
    assert_eq!(
        stub.matches("is_empty=").count(),
        7,
        "the always-present integer has no check"
    );
    assert_does_not_declare(&stub, "_orders_always_key_is_empty");
    assert_declares(
        &stub,
        "    at_least_once=True,\n    keying=\"request\",\n)\n",
    );
}

#[test]
fn a_key_a_caller_gives_in_a_header_is_generated_when_the_op_requires_one_and_marked_as_a_header_key_otherwise()
 {
    let stub = stub_of(
        r"
message M {}
service Orders {
  rpc Post(M) returns (M) { option (ostrel.op) = { delivery: AT_LEAST_ONCE idempotency: {key_header: true} }; }
  rpc Note(M) returns (M) { option (ostrel.op) = { idempotency: {key_header: true} }; }
}
",
    );

    assert_declares(
        &stub,
        "    at_least_once=True,\n    keying=\"generated\",\n",
    );
    assert_declares(&stub, "    keying=\"header\",\n");
    assert_eq!(stub.matches("keying=").count(), 2);
    assert_eq!(stub.matches("at_least_once=").count(), 1);
}

#[test]
fn an_op_that_takes_no_key_from_the_header_says_no_key_is_taken_from_it() {
    let stub = stub_of(
        r#"
message M { string order_id = 1; }
service Orders {
  rpc Plain(M) returns (M);
  rpc Fielded(M) returns (M) { option (ostrel.op) = { idempotency: {key_field: "order_id"} }; }
}
"#,
    );

    assert_does_not_declare(&stub, "keying=\"header\"");
    assert_does_not_declare(&stub, "keying=\"generated\"");
}

#[test]
fn an_op_the_caller_targets_to_a_group_says_so_and_a_deprecated_one_warns() {
    let stub = stub_of(
        r"
message M {}
service Orders {
  option (ostrel.service_defaults) = { group_selection: {mode: TARGETED} };
  rpc Create(M) returns (M) { option deprecated = true; }
}
",
    );

    assert_declares(&stub, "    targets_group=True,\n    deprecated=True,\n)\n");
    for method in ["create", "start_create", "attach_create"] {
        assert_declares(&stub, &format!("    async def {method}("));
    }
    assert_eq!(
        stub.matches("        _warnings.warn(\n            \"the contract deprecates `acme.orders.v1.Orders/Create`\",\n            DeprecationWarning,\n            stacklevel=2,\n        )\n").count(),
        3
    );
}

#[test]
fn an_op_that_is_neither_deprecated_nor_targeted_says_neither() {
    let stub = stub_of(ONE_OP);

    assert_does_not_declare(&stub, "warn");
    assert_does_not_declare(&stub, "targets_group");
    assert_does_not_declare(&stub, "deprecated=");
}

#[test]
fn a_broadcast_op_has_branches_and_collect_and_no_start_or_attach() {
    let stub = stub_of(
        r"
message M {}
service Notices {
  rpc Announce(M) returns (M) { option (ostrel.op) = { dispatch: BROADCAST }; }
}
",
    );

    assert_declares(
        &stub,
        "    async def announce_branches(\n        self,\n        request: _pb0.M,\n        **options: _Unpack[_sdk.CallOptions],\n    ) -> _sdk.Branches[_pb0.M]:\n        return await self._ostrel.branches(_notices_announce_op, request, **options)\n",
    );
    assert_declares(
        &stub,
        "    async def announce_collect(\n        self,\n        request: _pb0.M,\n        **options: _Unpack[_sdk.CallOptions],\n    ) -> _sdk.Collected[_pb0.M]:\n        return await self._ostrel.collect(_notices_announce_op, request, **options)\n",
    );
    assert_declares(&stub, "_sdk.BroadcastOp[");
    assert_does_not_declare(&stub, "start_announce");
    assert_does_not_declare(&stub, "attach_announce");
    let client = stub
        .split("class NoticesClient")
        .nth(1)
        .and_then(|rest| rest.split("\nclass ").next())
        .expect("the stub has the client");
    assert_does_not_declare(client, "    async def announce(");
}

#[test]
fn the_three_streaming_patterns_have_the_calls_the_runtime_streams_with_and_no_start_or_attach() {
    let stub = stub_of(
        r"
message M {}
message E {}
service Feed {
  rpc Watch(M) returns (stream E) { option (ostrel.op) = { retry: {max_attempts: 1} }; }
  rpc Sync(stream E) returns (M) { option (ostrel.op) = { retry: {max_attempts: 1} }; }
  rpc Chat(stream E) returns (stream E) { option (ostrel.op) = { retry: {max_attempts: 1} }; }
}
",
    );

    assert_declares(
        &stub,
        "    def watch(\n        self,\n        request: _pb0.M,\n        **options: _Unpack[_sdk.CallOptions],\n    ) -> _sdk.ServerStream[_pb0.E]:\n        return self._ostrel.request_stream(_feed_watch_op, request, **options)\n",
    );
    assert_declares(
        &stub,
        "    def sync(\n        self,\n        *,\n        first: _pb0.E | None = None,\n        **options: _Unpack[_sdk.CallOptions],\n    ) -> _sdk.ClientStream[_pb0.E, _pb0.M]:\n        return self._ostrel.stream_request(_feed_sync_op, first=first, **options)\n",
    );
    assert_declares(
        &stub,
        "    def chat(\n        self,\n        *,\n        first: _pb0.E | None = None,\n        **options: _Unpack[_sdk.CallOptions],\n    ) -> _sdk.BidiStream[_pb0.E, _pb0.E]:\n        return self._ostrel.channel(_feed_chat_op, first=first, **options)\n",
    );
    for factory in [
        "_sdk.RequestStreamOp[",
        "_sdk.StreamRequestOp[",
        "_sdk.ChannelOp[",
    ] {
        assert_declares(&stub, factory);
    }
    for absent in ["start_watch", "attach_watch", "start_sync", "attach_chat"] {
        assert_does_not_declare(&stub, absent);
    }
    assert_declares(
        &stub,
        "    async def watch(\n        self,\n        ctx: _sdk.Ctx,\n        request: _pb0.M,\n        out: _sdk.Sender[_pb0.E],\n    ) -> None: ...\n",
    );
    assert_declares(
        &stub,
        "    async def sync(self, ctx: _sdk.Ctx, items: _sdk.Incoming[_pb0.E]) -> _pb0.M: ...\n",
    );
    assert_declares(
        &stub,
        "    async def chat(\n        self,\n        ctx: _sdk.Ctx,\n        items: _sdk.Incoming[_pb0.E],\n        out: _sdk.Sender[_pb0.E],\n    ) -> None: ...\n",
    );
    assert_declares(
        &stub,
        "            _sdk.request_stream_handler(_feed_watch_op, handler.watch),\n            _sdk.stream_request_handler(_feed_sync_op, handler.sync),\n            _sdk.channel_handler(_feed_chat_op, handler.chat),\n",
    );
}

#[test]
fn a_method_that_is_a_python_keyword_is_refused() {
    for (rpc, name) in [("Import", "import"), ("Async", "async"), ("Class", "class")] {
        assert_eq!(
            error_of(&format!(
                "message M {{}}\nservice Orders {{ rpc {rpc}(M) returns (M); }}"
            )),
            format!(
                "`acme.orders.v1.Orders/{rpc}` generates the Python identifier `{name}`, which is a keyword of Python"
            )
        );
    }
}

#[test]
fn a_service_named_like_a_keyword_or_a_builtin_the_stub_uses_is_refused() {
    assert_eq!(
        error_of("message M {}\nservice None { rpc Create(M) returns (M); }"),
        "`acme.orders.v1.None` generates the Python identifier `None`, which is a keyword of Python"
    );
    assert_eq!(
        error_of("message M {}\nservice DeprecationWarning { rpc Create(M) returns (M); }"),
        "`acme.orders.v1.DeprecationWarning` generates the Python item `DeprecationWarning`, which every stub of this plugin already uses"
    );
}

#[test]
fn an_op_whose_method_is_named_like_another_ops_derived_method_is_refused() {
    assert_eq!(
        error_of(
            "message M {}\nservice Orders { rpc Create(M) returns (M); rpc StartCreate(M) returns (M); }"
        ),
        "`acme.orders.v1.Orders/Create` and `acme.orders.v1.Orders/StartCreate` both generate the Python item `start_create`"
    );
    assert_eq!(
        error_of(
            "message M {}\nservice Orders { rpc Create(M) returns (M); rpc AttachCreate(M) returns (M); }"
        ),
        "`acme.orders.v1.Orders/Create` and `acme.orders.v1.Orders/AttachCreate` both generate the Python item `attach_create`"
    );
}

#[test]
fn the_derived_methods_of_a_broadcast_op_are_checked_like_the_others() {
    assert_eq!(
        error_of(
            "message M {}\nservice Orders { rpc Announce(M) returns (M) { option (ostrel.op) = { dispatch: BROADCAST }; } rpc AnnounceBranches(M) returns (M); }"
        ),
        "`acme.orders.v1.Orders/Announce` and `acme.orders.v1.Orders/AnnounceBranches` both generate the Python item `announce_branches`"
    );
}

#[test]
fn two_ops_that_differ_only_in_case_are_refused() {
    assert_eq!(
        error_of(
            "message M {}\nservice Orders { rpc Create(M) returns (M); rpc CREATE(M) returns (M); }"
        ),
        "`acme.orders.v1.Orders/Create` and `acme.orders.v1.Orders/CREATE` both generate the Python item `create`"
    );
}

#[test]
fn two_services_that_become_one_name_are_refused() {
    assert_eq!(
        error_of(
            "message M {}\nservice Orders { rpc Create(M) returns (M); }\nservice ORDERS { rpc Create(M) returns (M); }"
        ),
        "`acme.orders.v1.Orders` and `acme.orders.v1.ORDERS` both generate the Python item `Orders`"
    );
}

#[test]
fn a_declared_error_class_named_like_another_item_of_the_module_is_refused() {
    assert_eq!(
        error_of(
            r#"message M {}
message Failed {}
service Orders { rpc Create(M) returns (M) { option (ostrel.op) = { errors: ["acme.orders.v1.Failed"] }; } }
service OrdersCreateFailed { rpc Create(M) returns (M); }"#
        ),
        "`acme.orders.v1.Orders/Create` and `acme.orders.v1.OrdersCreateFailed` both generate the Python item `OrdersCreateFailed`"
    );
}

#[test]
fn two_declared_errors_that_become_one_class_are_refused() {
    assert_eq!(
        error_of(
            r#"message M {}
message Outer { message Failed {} }
message Failed {}
service Orders { rpc Create(M) returns (M) { option (ostrel.op) = { errors: ["acme.orders.v1.Outer.Failed", "acme.orders.v1.Failed"] }; } }"#
        ),
        "`acme.orders.v1.Orders/Create` declares `acme.orders.v1.Outer.Failed` and `acme.orders.v1.Failed`, which both become the variant `Failed`"
    );
}

#[test]
fn the_stub_does_not_depend_on_the_order_the_request_lists_its_descriptors_in() {
    let body = format!("{ORDERS_HEADER}{ONE_OP}");
    let parameters = parameters_of(PARAMETER);
    let ordered = Contract::of_request(&request_of(&[(ORDERS_FILE, &body)], PARAMETER))
        .expect("the contract reads");
    let flipped = Contract::of_request(&reversed_request_of(&[(ORDERS_FILE, &body)], PARAMETER))
        .expect("the contract reads");

    assert_eq!(
        generate(&ordered, &parameters),
        generate(&flipped, &parameters)
    );
}

#[test]
fn a_generated_file_has_no_tab_trailing_whitespace_or_missing_final_newline() {
    for file in try_generate(ONE_OP, PARAMETER).expect("generates") {
        let content = file.content();
        assert!(
            content.ends_with('\n') && !content.ends_with("\n\n"),
            "{}",
            file.name()
        );
        for line in content.lines() {
            assert!(!line.contains('\t'), "{}: {line:?}", file.name());
            assert_eq!(line, line.trim_end(), "{}: {line:?}", file.name());
        }
    }
}

fn decode_base64(text: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bytes = Vec::new();
    let mut buffer = 0_u32;
    let mut bits = 0;
    for character in text.bytes().take_while(|&byte| byte != b'=') {
        let value = ALPHABET
            .iter()
            .position(|&letter| letter == character)
            .expect("a base64 digit");
        buffer = (buffer << 6) | u32::try_from(value).expect("six bits");
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push(u8::try_from((buffer >> bits) & 0xff).expect("a byte"));
        }
    }
    bytes
}
