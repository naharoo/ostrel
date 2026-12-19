use ostrel_gateway_proto::identifiers::CallId;

use super::super::test_support::{empty, order};
use super::*;

#[test]
fn each_variant_belongs_to_its_variable_set() {
    let claims = Claims::default();
    let client = ClientIdentity::default();
    let user = Attributes::default();
    let request = empty(order());
    let op: OpId = "acme.orders.v1.Orders/PlaceOrder".parse().unwrap();
    let group: GroupName = "orders".parse().unwrap();
    let call = CallIdentity {
        id: CallId::generate(),
        op: op.clone(),
        tenant: String::new(),
        scope: String::new(),
        client_id: String::new(),
        user_issuer: String::new(),
        user_subject: String::new(),
    };
    let caller = CallerIdentity::default();
    let now = SystemTime::UNIX_EPOCH;

    let cases = [
        (Variables::Claims { claims: &claims }, VariableSet::Claims),
        (
            Variables::Tenancy {
                client: &client,
                user: &user,
            },
            VariableSet::Tenancy,
        ),
        (
            Variables::Call {
                client: &client,
                user: &user,
                tenant: "",
                request: &request,
                op: &op,
                now,
            },
            VariableSet::Call,
        ),
        (
            Variables::Scope {
                client: &client,
                user: &user,
                tenant: "",
                op: &op,
            },
            VariableSet::Scope,
        ),
        (
            Variables::Serve {
                client: &client,
                op: &op,
                group: &group,
                now,
            },
            VariableSet::Serve,
        ),
        (
            Variables::Cancel {
                call: &call,
                caller: &caller,
                op: &op,
                now,
            },
            VariableSet::Cancel,
        ),
        (
            Variables::Control {
                control: &user,
                now,
            },
            VariableSet::Control,
        ),
    ];

    for (variables, set) in cases {
        assert_eq!(variables.set(), set, "{variables:?}");
    }
}
