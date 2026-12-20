use ostrel_gateway_proto::identifiers::{ContractPackage, GroupName};

use super::*;
use crate::contract_descriptor::ElementPath;
use crate::contract_descriptor::test_support::{ORDERS_FILE, orders_pool, package, pool_of};

fn errors(result: Result<ContractPackage, NamingErrors>) -> Vec<NamingError> {
    result.expect_err("naming fails").as_slice().to_vec()
}

#[test]
fn a_versioned_package_with_valid_names_is_the_contract_package() {
    let pool = orders_pool(
        r#"
message M {}
service Orders {
  option (ostrel.service_defaults) = { group_selection: { mode: PREFERRED preferred: ["eu-west", "us.east_1"] } };
  rpc Create(M) returns (M) {
    option (ostrel.op) = { quotas: [{ name: "per-tenant" }, { name: "per-client" }] };
  }
}
"#,
    );

    assert_eq!(check_naming("acme.orders.v1", &pool), Ok(package()));
}

#[test]
fn a_package_without_a_major_version_segment_is_a_naming_error() {
    let pool = pool_of(&[(
        ORDERS_FILE,
        "syntax = \"proto3\";\npackage acme.orders;\nmessage M {}",
    )]);

    assert_eq!(
        errors(check_naming("acme.orders", &pool)),
        [NamingError::PackageVersion {
            package: "acme.orders".to_owned(),
            source: "acme.orders".parse::<ContractPackage>().unwrap_err(),
        }]
    );
}

#[test]
fn group_names_that_break_the_group_name_rule_are_naming_errors_at_their_layer() {
    let pool = orders_pool(
        r#"
message M {}
service Orders {
  option (ostrel.service_defaults) = { group_selection: { preferred: ["Bad Group"] } };
  rpc Create(M) returns (M) {
    option (ostrel.op) = { group_selection: { preferred: ["ok", "-dash"] } };
  }
}
"#,
    );

    assert_eq!(
        errors(check_naming("acme.orders.v1", &pool)),
        [
            NamingError::GroupName {
                path: ElementPath::literal(
                    "acme.orders.v1.Orders#ostrel.service_defaults.group_selection.preferred"
                ),
                text: "Bad Group".to_owned(),
                source: "Bad Group".parse::<GroupName>().unwrap_err(),
            },
            NamingError::GroupName {
                path: ElementPath::literal(
                    "acme.orders.v1.Orders/Create#ostrel.op.group_selection.preferred"
                ),
                text: "-dash".to_owned(),
                source: "-dash".parse::<GroupName>().unwrap_err(),
            },
        ]
    );
}

#[test]
fn a_group_name_of_63_characters_is_valid_and_of_64_is_not() {
    let longest = "a".repeat(63);
    let too_long = "a".repeat(64);
    let pool = orders_pool(&format!(
        r#"
message M {{}}
service Orders {{
  rpc Create(M) returns (M) {{
    option (ostrel.op) = {{ group_selection: {{ preferred: ["{longest}", "{too_long}"] }} }};
  }}
}}
"#
    ));

    assert_eq!(
        errors(check_naming("acme.orders.v1", &pool)),
        [NamingError::GroupName {
            path: ElementPath::literal(
                "acme.orders.v1.Orders/Create#ostrel.op.group_selection.preferred"
            ),
            text: too_long.clone(),
            source: too_long.parse::<GroupName>().unwrap_err(),
        }]
    );
}

#[test]
fn quota_names_repeated_within_one_layer_are_naming_errors() {
    let pool = orders_pool(
        r#"
message M {}
service Orders {
  option (ostrel.service_defaults) = { quotas: [{ name: "a" }, { name: "a" }] };
  rpc Create(M) returns (M) {
    option (ostrel.op) = { quotas: [{ name: "b" }, { name: "c" }, { name: "b" }, { name: "b" }] };
  }
}
"#,
    );

    assert_eq!(
        errors(check_naming("acme.orders.v1", &pool)),
        [
            NamingError::DuplicateQuotaName {
                path: ElementPath::literal("acme.orders.v1.Orders#ostrel.service_defaults.quotas"),
                name: "a".to_owned(),
            },
            NamingError::DuplicateQuotaName {
                path: ElementPath::literal("acme.orders.v1.Orders/Create#ostrel.op.quotas"),
                name: "b".to_owned(),
            },
            NamingError::DuplicateQuotaName {
                path: ElementPath::literal("acme.orders.v1.Orders/Create#ostrel.op.quotas"),
                name: "b".to_owned(),
            },
        ]
    );
}

#[test]
fn the_same_quota_name_in_the_service_and_the_rpc_is_not_a_duplicate() {
    let pool = orders_pool(
        r#"
message M {}
service Orders {
  option (ostrel.service_defaults) = { quotas: [{ name: "a" }] };
  rpc Create(M) returns (M) { option (ostrel.op) = { quotas: [{ name: "a" }] }; }
}
"#,
    );

    assert_eq!(check_naming("acme.orders.v1", &pool), Ok(package()));
}

#[test]
fn every_naming_error_is_reported_package_first() {
    let pool = pool_of(&[(
        ORDERS_FILE,
        r#"
syntax = "proto3";
package acme.orders;
import "ostrel/options.proto";
message M {}
service Orders {
  rpc Create(M) returns (M) { option (ostrel.op) = { group_selection: { preferred: ["X"] } }; }
}
"#,
    )]);

    assert_eq!(
        errors(check_naming("acme.orders", &pool)),
        [
            NamingError::PackageVersion {
                package: "acme.orders".to_owned(),
                source: "acme.orders".parse::<ContractPackage>().unwrap_err(),
            },
            NamingError::GroupName {
                path: ElementPath::literal(
                    "acme.orders.Orders/Create#ostrel.op.group_selection.preferred"
                ),
                text: "X".to_owned(),
                source: "X".parse::<GroupName>().unwrap_err(),
            },
        ]
    );
}

#[test]
fn services_of_dependency_packages_are_not_named() {
    let pool = pool_of(&[
        (
            "acme/common/v1/common.proto",
            r#"
syntax = "proto3";
package acme.common.v1;
import "ostrel/options.proto";
message M {}
service Common {
  rpc Ping(M) returns (M) { option (ostrel.op) = { group_selection: { preferred: ["X"] } }; }
}
"#,
        ),
        (
            ORDERS_FILE,
            r#"
syntax = "proto3";
package acme.orders.v1;
import "acme/common/v1/common.proto";
service Orders { rpc Create(acme.common.v1.M) returns (acme.common.v1.M); }
"#,
        ),
    ]);

    assert_eq!(check_naming("acme.orders.v1", &pool), Ok(package()));
}

#[test]
fn options_that_do_not_decode_are_left_to_the_options_step() {
    let pool = pool_of(&[
        (
            "vendored/options.proto",
            r#"
syntax = "proto3";
package vendored;
import "google/protobuf/descriptor.proto";
extend google.protobuf.MethodOptions { string op = 50100; }
"#,
        ),
        (
            ORDERS_FILE,
            r#"
syntax = "proto3";
package acme.orders.v1;
import "vendored/options.proto";
message M {}
service Orders { rpc Create(M) returns (M) { option (vendored.op) = "abc"; } }
"#,
        ),
    ]);

    assert_eq!(check_naming("acme.orders.v1", &pool), Ok(package()));
}

#[test]
fn naming_error_messages_say_which_name_is_wrong() {
    assert_eq!(
        [
            NamingError::PackageVersion {
                package: "acme.orders".to_owned(),
                source: "acme.orders".parse::<ContractPackage>().unwrap_err(),
            }
            .to_string(),
            NamingError::GroupName {
                path: ElementPath::literal("a.v1.S/M#ostrel.op.group_selection.preferred"),
                text: "X".to_owned(),
                source: "X".parse::<GroupName>().unwrap_err(),
            }
            .to_string(),
            NamingError::DuplicateQuotaName {
                path: ElementPath::literal("a.v1.S/M#ostrel.op.quotas"),
                name: "q".to_owned(),
            }
            .to_string(),
        ],
        [
            format!(
                "package acme.orders: {}",
                "acme.orders".parse::<ContractPackage>().unwrap_err()
            ),
            format!(
                "a.v1.S/M#ostrel.op.group_selection.preferred: `X` is not a group name: {}",
                "X".parse::<GroupName>().unwrap_err()
            ),
            "a.v1.S/M#ostrel.op.quotas: quota name `q` is used more than once".to_owned(),
        ]
    );
}

#[test]
fn service_defaults_that_do_not_decode_are_left_to_the_options_step() {
    let pool = pool_of(&[
        (
            "vendored/options.proto",
            r#"
syntax = "proto3";
package vendored;
import "google/protobuf/descriptor.proto";
extend google.protobuf.ServiceOptions { string defaults = 50101; }
"#,
        ),
        (
            ORDERS_FILE,
            r#"
syntax = "proto3";
package acme.orders.v1;
import "vendored/options.proto";
message M {}
service Orders { option (vendored.defaults) = "abc"; rpc Create(M) returns (M); }
"#,
        ),
    ]);

    assert_eq!(check_naming("acme.orders.v1", &pool), Ok(package()));
}
