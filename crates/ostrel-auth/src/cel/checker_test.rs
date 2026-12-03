use std::sync::Arc;

use cel::common::ast::{IdedEntryExpr, ListExpr, MapEntryExpr, MapExpr, StructFieldExpr};

use super::super::test_support::{message, order, parse, runtime};
use super::*;

fn check_expression(
    environment: &CelEnvironment,
    expression: &IdedExpr,
) -> Result<Shape, CompileError> {
    let runtime = runtime();
    let functions = FunctionCatalogue::new(Arc::clone(&runtime));
    Checker::new(environment, &functions, runtime.types()).check(expression)
}

fn check(environment: &CelEnvironment, source: &str) -> Result<Shape, CompileError> {
    check_expression(environment, &parse(source))
}

fn call_environment() -> CelEnvironment {
    CelEnvironment::AuthzCall(RequestSchema::Message(order()))
}

/// Checks `source` where `request` is an `ostrel.test.v1.Order`.
fn check_call(source: &str) -> Result<Shape, CompileError> {
    check(&call_environment(), source)
}

fn node(expr: Expr) -> IdedExpr {
    IdedExpr { id: 0, expr }
}

fn ident(name: &str) -> IdedExpr {
    node(Expr::Ident(name.to_owned()))
}

fn list(element: Shape) -> Shape {
    Shape::List(Box::new(element))
}

fn map(key: Shape, value: Shape) -> Shape {
    Shape::Map(Box::new(key), Box::new(value))
}

fn unknown_variable(name: &str) -> Result<Shape, CompileError> {
    Err(CompileError::UnknownVariable {
        name: name.to_owned(),
    })
}

fn unknown_field(path: &str, field: &str) -> Result<Shape, CompileError> {
    Err(CompileError::UnknownField {
        path: path.to_owned(),
        field: field.to_owned(),
    })
}

fn invalid_selection(path: &str, field: &str, operand: &str) -> Result<Shape, CompileError> {
    Err(CompileError::InvalidSelection {
        path: path.to_owned(),
        field: field.to_owned(),
        operand: operand.to_owned(),
    })
}

fn invalid_index(path: &str, operand: &str) -> Result<Shape, CompileError> {
    Err(CompileError::InvalidIndex {
        path: path.to_owned(),
        operand: operand.to_owned(),
    })
}

fn not_iterable(path: &str, operand: &str) -> Result<Shape, CompileError> {
    Err(CompileError::NotIterable {
        path: path.to_owned(),
        operand: operand.to_owned(),
    })
}

fn unknown_function(name: &str) -> Result<Shape, CompileError> {
    Err(CompileError::UnknownFunction {
        name: name.to_owned(),
    })
}

fn optional_values_unsupported() -> Result<Shape, CompileError> {
    Err(CompileError::Syntax {
        message: "optional values are not supported".to_owned(),
    })
}

fn comprehension(
    iter_range: &str,
    iter_var2: Option<&str>,
    loop_step: &str,
    result: &str,
) -> IdedExpr {
    node(Expr::Comprehension(Box::new(ComprehensionExpr {
        iter_range: parse(iter_range),
        iter_var: "i".to_owned(),
        iter_var2: iter_var2.map(str::to_owned),
        accu_var: "acc".to_owned(),
        accu_init: parse("true"),
        loop_cond: parse("true"),
        loop_step: parse(loop_step),
        result: parse(result),
    })))
}

// Literals

#[test]
fn literals_have_their_own_shape() {
    let literals = [
        ("true", Shape::Bool),
        ("b'x'", Shape::Bytes),
        ("1.5", Shape::Double),
        ("1", Shape::Int),
        ("null", Shape::Null),
        ("'a'", Shape::String),
        ("1u", Shape::Uint),
    ];
    for (source, shape) in literals {
        assert_eq!(check(&CelEnvironment::Scope, source), Ok(shape), "{source}");
    }
}

#[test]
fn empty_expression_is_a_syntax_error() {
    assert_eq!(
        check_expression(&CelEnvironment::Scope, &IdedExpr::default()),
        Err(CompileError::Syntax {
            message: "empty expression".to_owned()
        })
    );
}

// Variables

#[test]
fn map_variables_are_string_keyed_maps_of_dyn() {
    let any = map(Shape::String, Shape::Dyn);
    assert_eq!(
        check(&CelEnvironment::AttributeMapping, "claims"),
        Ok(any.clone())
    );
    assert_eq!(check(&CelEnvironment::Tenant, "user"), Ok(any.clone()));
    assert_eq!(check(&CelEnvironment::ControlRole, "control"), Ok(any));
}

#[test]
fn identity_variables_have_their_object_shape() {
    assert_eq!(
        check(&CelEnvironment::Tenant, "client"),
        Ok(Shape::Object(ObjectShape::Client))
    );
    assert_eq!(
        check(&CelEnvironment::AuthzServe, "op"),
        Ok(Shape::Object(ObjectShape::Op))
    );
    assert_eq!(
        check(&CelEnvironment::AuthzCancel, "call"),
        Ok(Shape::Object(ObjectShape::Call))
    );
    assert_eq!(
        check(&CelEnvironment::AuthzCancel, "caller"),
        Ok(Shape::Object(ObjectShape::Caller))
    );
}

#[test]
fn tenant_and_group_are_strings_and_now_is_a_timestamp() {
    assert_eq!(check(&CelEnvironment::Scope, "tenant"), Ok(Shape::String));
    assert_eq!(
        check(&CelEnvironment::AuthzServe, "group"),
        Ok(Shape::String)
    );
    assert_eq!(
        check(&CelEnvironment::ControlRole, "now"),
        Ok(Shape::Timestamp)
    );
}

#[test]
fn request_is_its_message() {
    assert_eq!(check_call("request"), Ok(Shape::Message(order())));
}

#[test]
fn request_without_a_known_message_type_is_rejected() {
    assert_eq!(
        check(
            &CelEnvironment::QuotaKey(RequestSchema::Unavailable),
            "request"
        ),
        Err(CompileError::RequestSchemaUnavailable)
    );
}

#[test]
fn request_in_a_scope_expression_breaks_scope_identity_only() {
    assert_eq!(
        check(&CelEnvironment::Scope, "request"),
        Err(CompileError::RequestInIdentityOnlyScope)
    );
}

#[test]
fn request_outside_call_and_scope_environments_is_an_unknown_variable() {
    for environment in [
        CelEnvironment::AttributeMapping,
        CelEnvironment::Tenant,
        CelEnvironment::AuthzServe,
        CelEnvironment::AuthzCancel,
        CelEnvironment::ControlRole,
    ] {
        assert_eq!(
            check(&environment, "request"),
            unknown_variable("request"),
            "{environment:?}"
        );
    }
}

#[test]
fn variable_of_another_environment_is_unknown() {
    assert_eq!(
        check(&CelEnvironment::AuthzServe, "tenant"),
        unknown_variable("tenant")
    );
    assert_eq!(
        check(&CelEnvironment::Tenant, "now"),
        unknown_variable("now")
    );
    assert_eq!(
        check(&CelEnvironment::AttributeMapping, "user"),
        unknown_variable("user")
    );
}

#[test]
fn undeclared_identifier_is_an_unknown_variable() {
    assert_eq!(check_call("nope"), unknown_variable("nope"));
}

#[test]
fn type_names_are_types() {
    for source in ["int", "string", "bool"] {
        assert_eq!(
            check(&CelEnvironment::Scope, source),
            Ok(Shape::Type),
            "{source}"
        );
    }
}

// Field selection

#[test]
fn request_fields_resolve_through_nested_messages() {
    assert_eq!(check_call("request.id"), Ok(Shape::String));
    assert_eq!(check_call("request.address.city"), Ok(Shape::String));
}

#[test]
fn unknown_request_field_is_rejected_with_its_path() {
    assert_eq!(check_call("request.nope"), unknown_field("request", "nope"));
    assert_eq!(
        check_call("request.address.nope"),
        unknown_field("request.address", "nope")
    );
}

#[test]
fn string_keyed_map_selection_yields_the_value() {
    assert_eq!(check_call("request.tags.team"), Ok(Shape::String));
}

#[test]
fn selection_from_a_map_with_non_string_keys_is_rejected() {
    assert_eq!(
        check_call("request.by_position.first"),
        invalid_selection("request.by_position", "first", "map")
    );
}

#[test]
fn selection_from_dyn_is_dyn() {
    assert_eq!(check_call("user.org.name"), Ok(Shape::Dyn));
}

#[test]
fn identity_fields_resolve_and_unknown_ones_are_rejected() {
    assert_eq!(
        check(&CelEnvironment::AuthzCancel, "caller.client.labels.team"),
        Ok(Shape::String)
    );
    assert_eq!(check_call("client.nope"), unknown_field("client", "nope"));
    assert_eq!(
        check(&CelEnvironment::AuthzCancel, "caller.client.nope"),
        unknown_field("caller.client", "nope")
    );
}

#[test]
fn selection_from_values_without_fields_is_rejected() {
    let cases = [
        ("tenant.x", "tenant", "string"),
        ("now.x", "now", "timestamp"),
        ("request.labels.x", "request.labels", "list"),
        ("request.placed_at.x", "request.placed_at", "timestamp"),
        ("request.hold_for.x", "request.hold_for", "duration"),
        ("int.x", "int", "type"),
        ("'a'.x", "(expression)", "string"),
        ("true.x", "(expression)", "bool"),
        ("null.x", "(expression)", "null"),
        ("b'a'.x", "(expression)", "bytes"),
        ("(1).x", "(expression)", "int"),
        ("(1u).x", "(expression)", "uint"),
        ("(1.5).x", "(expression)", "double"),
    ];
    for (source, path, operand) in cases {
        assert_eq!(
            check_call(source),
            invalid_selection(path, "x", operand),
            "{source}"
        );
    }
}

#[test]
fn presence_test_is_a_bool() {
    assert_eq!(check_call("has(request.address)"), Ok(Shape::Bool));
    assert_eq!(check_call("has(request.address.city)"), Ok(Shape::Bool));
}

#[test]
fn presence_test_of_an_unknown_field_is_rejected() {
    assert_eq!(
        check_call("has(request.nope)"),
        unknown_field("request", "nope")
    );
    assert_eq!(
        check_call("has(tenant.x)"),
        invalid_selection("tenant", "x", "string")
    );
}

// Indexing

#[test]
fn list_index_by_int_uint_or_dyn_yields_the_element() {
    for source in [
        "request.labels[0]",
        "request.labels[0u]",
        "request.labels[user.position]",
    ] {
        assert_eq!(check_call(source), Ok(Shape::String), "{source}");
    }
}

#[test]
fn list_index_by_a_string_is_rejected() {
    assert_eq!(
        check_call("request.labels['first']"),
        invalid_index("request.labels", "list")
    );
}

#[test]
fn map_index_yields_the_value() {
    assert_eq!(check_call("request.tags['team']"), Ok(Shape::String));
    assert_eq!(
        check_call("request.by_position[1]"),
        Ok(Shape::Message(message("ostrel.test.v1.Item")))
    );
}

#[test]
fn indexed_path_is_reported_with_brackets() {
    assert_eq!(
        check_call("request.by_position[1].nope"),
        unknown_field("request.by_position[]", "nope")
    );
    assert_eq!(
        check_call("request.items[0].nope"),
        unknown_field("request.items[]", "nope")
    );
}

#[test]
fn dyn_index_is_dyn() {
    assert_eq!(check_call("user.roles[0]"), Ok(Shape::Dyn));
}

#[test]
fn identity_index_by_a_literal_resolves_the_field() {
    assert_eq!(check_call("client['id']"), Ok(Shape::String));
    assert_eq!(
        check_call("client['nope']"),
        unknown_field("client", "nope")
    );
}

#[test]
fn identity_index_by_a_computed_key_is_dyn() {
    assert_eq!(check_call("client[tenant]"), Ok(Shape::Dyn));
}

#[test]
fn indexing_values_without_fields_or_elements_is_rejected() {
    let cases = [
        ("request['id']", "request", "ostrel.test.v1.Order"),
        ("tenant[0]", "tenant", "string"),
        ("now[0]", "now", "timestamp"),
        ("request.hold_for[0]", "request.hold_for", "duration"),
        ("int[0]", "int", "type"),
        ("true[0]", "(expression)", "bool"),
        ("null[0]", "(expression)", "null"),
        ("b'a'[0]", "(expression)", "bytes"),
        ("(1)[0]", "(expression)", "int"),
        ("(1u)[0]", "(expression)", "uint"),
        ("(1.5)[0]", "(expression)", "double"),
    ];
    for (source, path, operand) in cases {
        assert_eq!(check_call(source), invalid_index(path, operand), "{source}");
    }
}

#[test]
fn index_operands_are_checked() {
    assert_eq!(check_call("nope[0]"), unknown_variable("nope"));
    assert_eq!(check_call("request.labels[nope]"), unknown_variable("nope"));
}

#[test]
fn index_without_operand_and_key_is_a_syntax_error() {
    let index = node(Expr::Call(CallExpr {
        func_name: operators::INDEX.to_owned(),
        target: None,
        args: vec![ident("tenant")],
    }));

    assert_eq!(
        check_expression(&call_environment(), &index),
        Err(CompileError::Syntax {
            message: "index needs an operand and a key".to_owned()
        })
    );
}

// Operators

#[test]
fn comparison_and_logical_operators_yield_bool() {
    for source in [
        "true && false",
        "true || false",
        "!true",
        "1 == 2",
        "1 != 2",
        "1 < 2",
        "1 <= 2",
        "1 > 2",
        "1 >= 2",
        "'a' in request.labels",
    ] {
        assert_eq!(check_call(source), Ok(Shape::Bool), "{source}");
    }
}

#[test]
fn operator_operands_are_checked() {
    assert_eq!(check_call("nope == 1"), unknown_variable("nope"));
    assert_eq!(check_call("1 + nope"), unknown_variable("nope"));
    assert_eq!(
        check_call("request.nope ? 1 : 2"),
        unknown_field("request", "nope")
    );
}

#[test]
fn arithmetic_on_one_shape_yields_that_shape() {
    let cases = [
        ("1 + 2", Shape::Int),
        ("1u * 2u", Shape::Uint),
        ("1.0 / 2.0", Shape::Double),
        ("5 % 2", Shape::Int),
        ("3 - 1", Shape::Int),
        ("-request.items[0].count", Shape::Int),
        ("'a' + 'b'", Shape::String),
        ("request.labels + request.labels", list(Shape::String)),
    ];
    for (source, shape) in cases {
        assert_eq!(check_call(source), Ok(shape), "{source}");
    }
}

#[test]
fn arithmetic_on_mixed_shapes_is_dyn() {
    assert_eq!(check_call("1 + 2u"), Ok(Shape::Dyn));
    assert_eq!(check_call("now - request.hold_for"), Ok(Shape::Dyn));
}

#[test]
fn conditional_yields_the_common_shape_of_its_branches() {
    assert_eq!(check_call("true ? 'a' : 'b'"), Ok(Shape::String));
    assert_eq!(check_call("true ? 'a' : 1"), Ok(Shape::Dyn));
}

#[test]
fn optional_index_and_selection_are_rejected() {
    for operator in [operators::OPT_INDEX, operators::OPT_SELECT] {
        let call = node(Expr::Call(CallExpr {
            func_name: operator.to_owned(),
            target: None,
            args: vec![ident("user"), parse("'a'")],
        }));
        assert_eq!(
            check_expression(&call_environment(), &call),
            optional_values_unsupported(),
            "{operator}"
        );
    }
}

// Functions

#[test]
fn global_function_with_matching_arity_passes() {
    assert_eq!(check_call("size(request.labels)"), Ok(Shape::Dyn));
}

#[test]
fn global_function_arguments_are_checked() {
    assert_eq!(check_call("size(nope)"), unknown_variable("nope"));
}

#[test]
fn global_function_with_wrong_arity_is_rejected() {
    assert_eq!(
        check_call("size(tenant, tenant)"),
        Err(CompileError::NoOverloadForArity {
            function: "size".to_owned(),
            arguments: 2,
            receiver: false,
        })
    );
}

#[test]
fn undeclared_global_function_is_unknown() {
    assert_eq!(check_call("nope(1)"), unknown_function("nope"));
}

#[test]
fn receiver_function_on_a_bound_value_passes() {
    for (source, shape) in [
        ("tenant.startsWith('a')", Shape::Dyn),
        ("'a'.lowerAscii()", Shape::Dyn),
        ("tenant.lowerAscii().upperAscii()", Shape::Dyn),
        ("request.labels.all(l, l.startsWith('a'))", Shape::Bool),
    ] {
        assert_eq!(check_call(source), Ok(shape), "{source}");
    }
}

#[test]
fn receiver_function_target_and_arguments_are_checked() {
    assert_eq!(
        check_call("request.nope.startsWith('a')"),
        unknown_field("request", "nope")
    );
    assert_eq!(
        check_call("tenant.startsWith(nope)"),
        unknown_variable("nope")
    );
}

#[test]
fn receiver_function_with_wrong_arity_is_rejected() {
    assert_eq!(
        check_call("tenant.startsWith()"),
        Err(CompileError::NoOverloadForArity {
            function: "startsWith".to_owned(),
            arguments: 0,
            receiver: true,
        })
    );
}

#[test]
fn function_outside_the_dialect_is_unknown() {
    assert_eq!(check_call("tenant.charAt(0)"), unknown_function("charAt"));
    assert_eq!(check_call("tenant.nope()"), unknown_function("nope"));
}

#[test]
fn call_on_an_unbound_name_is_a_namespaced_function() {
    assert_eq!(
        check_call("strings.quote('a')"),
        unknown_function("strings.quote")
    );
    assert_eq!(
        check_call("optional.none()"),
        unknown_function("optional.none")
    );
    assert_eq!(check_call("a.b.c()"), unknown_function("a.b.c"));
}

#[test]
fn call_on_a_presence_test_is_a_receiver_call() {
    assert_eq!(
        check_call("has(request.address).nope()"),
        unknown_function("nope")
    );
}

// List and map literals

#[test]
fn list_literal_has_the_common_element_shape() {
    assert_eq!(check_call("[1, 2]"), Ok(list(Shape::Int)));
    assert_eq!(check_call("[1, 'a']"), Ok(list(Shape::Dyn)));
    assert_eq!(check_call("[]"), Ok(list(Shape::Dyn)));
}

#[test]
fn list_literal_elements_are_checked() {
    assert_eq!(check_call("[1, nope]"), unknown_variable("nope"));
}

#[test]
fn list_literal_with_optional_elements_is_rejected() {
    let literal = node(Expr::List(ListExpr {
        elements: vec![ident("tenant")],
        optional_indices: vec![0],
    }));

    assert_eq!(
        check_expression(&call_environment(), &literal),
        optional_values_unsupported()
    );
}

#[test]
fn map_literal_has_the_common_key_and_value_shapes() {
    assert_eq!(check_call("{'a': 1}"), Ok(map(Shape::String, Shape::Int)));
    assert_eq!(
        check_call("{'a': 1, 2: 'b'}"),
        Ok(map(Shape::Dyn, Shape::Dyn))
    );
    assert_eq!(check_call("{}"), Ok(map(Shape::Dyn, Shape::Dyn)));
}

#[test]
fn map_literal_selection_by_string_key_yields_the_value() {
    assert_eq!(check_call("{'a': 1}.a"), Ok(Shape::Int));
}

#[test]
fn map_literal_keys_and_values_are_checked() {
    assert_eq!(check_call("{nope: 1}"), unknown_variable("nope"));
    assert_eq!(check_call("{'a': nope}"), unknown_variable("nope"));
}

#[test]
fn map_literal_with_an_optional_entry_is_rejected() {
    let literal = node(Expr::Map(MapExpr {
        entries: vec![IdedEntryExpr {
            id: 0,
            expr: EntryExpr::MapEntry(MapEntryExpr {
                key: parse("'a'"),
                value: ident("tenant"),
                optional: true,
            }),
        }],
    }));

    assert_eq!(
        check_expression(&call_environment(), &literal),
        optional_values_unsupported()
    );
}

#[test]
fn map_literal_with_a_field_entry_is_rejected() {
    let literal = node(Expr::Map(MapExpr {
        entries: vec![IdedEntryExpr {
            id: 0,
            expr: EntryExpr::StructField(StructFieldExpr {
                field: "a".to_owned(),
                value: ident("tenant"),
                optional: false,
            }),
        }],
    }));

    assert_eq!(
        check_expression(&call_environment(), &literal),
        optional_values_unsupported()
    );
}

#[test]
fn message_construction_is_rejected() {
    assert_eq!(
        check_call("ostrel.test.v1.Item{sku: 'a'}"),
        Err(CompileError::MessageConstruction {
            type_name: "ostrel.test.v1.Item".to_owned()
        })
    );
}

// Comprehensions

#[test]
fn list_comprehension_binds_the_element() {
    assert_eq!(
        check_call("request.items.all(i, i.sku == 'a')"),
        Ok(Shape::Bool)
    );
    assert_eq!(
        check_call("request.items.all(i, i.nope == 'a')"),
        unknown_field("i", "nope")
    );
}

#[test]
fn map_comprehension_binds_the_key() {
    assert_eq!(
        check_call("request.tags.all(k, k.x == 1)"),
        invalid_selection("k", "x", "string")
    );
    assert_eq!(
        check_call("request.by_position.all(k, k.x == 1)"),
        invalid_selection("k", "x", "int")
    );
}

#[test]
fn identity_comprehension_binds_string_field_names() {
    assert_eq!(check_call("client.all(k, k == 'id')"), Ok(Shape::Bool));
    assert_eq!(
        check_call("client.all(k, k.x == 1)"),
        invalid_selection("k", "x", "string")
    );
}

#[test]
fn dyn_comprehension_binds_dyn() {
    assert_eq!(check_call("user.roles.all(r, r.x.y == 1)"), Ok(Shape::Bool));
}

#[test]
fn comprehension_over_a_non_iterable_is_rejected() {
    let cases = [
        ("request.id.all(x, true)", "request.id", "string"),
        ("now.all(x, true)", "now", "timestamp"),
        (
            "request.hold_for.all(x, true)",
            "request.hold_for",
            "duration",
        ),
        (
            "request.address.all(x, true)",
            "request.address",
            "ostrel.test.v1.Address",
        ),
        ("int.all(x, true)", "int", "type"),
        ("true.all(x, true)", "(expression)", "bool"),
        ("null.all(x, true)", "(expression)", "null"),
        ("b'a'.all(x, true)", "(expression)", "bytes"),
        ("(1).all(x, true)", "(expression)", "int"),
        ("(1u).all(x, true)", "(expression)", "uint"),
        ("(1.5).all(x, true)", "(expression)", "double"),
    ];
    for (source, path, operand) in cases {
        assert_eq!(check_call(source), not_iterable(path, operand), "{source}");
    }
}

#[test]
fn comprehension_variable_shadows_an_environment_variable() {
    assert_eq!(
        check_call("[1].all(client, client.id == 'a')"),
        invalid_selection("client", "id", "int")
    );
}

#[test]
fn comprehension_variable_is_out_of_scope_after_the_comprehension() {
    assert_eq!(
        check_call("[1].all(x, true) && x == 1"),
        unknown_variable("x")
    );
}

#[test]
fn nested_comprehension_sees_the_outer_variable() {
    assert_eq!(
        check_call("request.items.all(i, i.sku.split(',').all(s, s == i.sku))"),
        Ok(Shape::Bool)
    );
}

#[test]
fn comprehension_result_sees_the_accumulator() {
    assert_eq!(
        check_expression(
            &call_environment(),
            &comprehension("[1]", None, "acc", "acc")
        ),
        Ok(Shape::Bool)
    );
}

#[test]
fn comprehension_result_does_not_see_the_iteration_variables() {
    assert_eq!(
        check_expression(&call_environment(), &comprehension("[1]", None, "acc", "i")),
        unknown_variable("i")
    );
}

#[test]
fn two_variable_list_comprehension_binds_index_and_element() {
    let environment = call_environment();
    assert_eq!(
        check_expression(
            &environment,
            &comprehension("['a']", Some("v"), "i.x", "acc")
        ),
        invalid_selection("i", "x", "int")
    );
    assert_eq!(
        check_expression(
            &environment,
            &comprehension("['a']", Some("v"), "v.x", "acc")
        ),
        invalid_selection("v", "x", "string")
    );
}

#[test]
fn two_variable_map_comprehension_binds_key_and_value() {
    assert_eq!(
        check_expression(
            &call_environment(),
            &comprehension("request.by_position", Some("v"), "v.nope", "acc")
        ),
        unknown_field("v", "nope")
    );
}

#[test]
fn second_variable_of_a_single_variable_list_comprehension_is_never_bound() {
    assert_eq!(
        check_expression(
            &call_environment(),
            &comprehension("['a']", None, "v", "acc")
        ),
        unknown_variable("v")
    );
}

// Paths

#[test]
fn path_names_identifiers_selections_and_indexes() {
    assert_eq!(path_of(&parse("a.b[0].c")), "a.b[].c");
}

#[test]
fn path_of_other_expressions_is_a_placeholder() {
    for source in ["f(x)", "[1]", "{}", "1", "x.all(y, true)"] {
        assert_eq!(path_of(&parse(source)), "(expression)", "{source}");
    }
    let index_without_operand = node(Expr::Call(CallExpr {
        func_name: operators::INDEX.to_owned(),
        target: None,
        args: Vec::new(),
    }));
    assert_eq!(path_of(&index_without_operand), "(expression)");
}
