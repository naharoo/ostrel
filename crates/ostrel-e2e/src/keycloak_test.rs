use super::*;

fn compact(header: &Value, claims: &Value) -> String {
    format!(
        "{}.{}.signature",
        BASE64URL.encode(header.to_string()),
        BASE64URL.encode(claims.to_string())
    )
}

#[test]
fn the_realm_starts_with_one_rs256_signing_key_and_no_other_key_provider() {
    let realm = realm_import();

    assert_eq!(
        realm["components"][KEY_PROVIDER],
        json!([{
            "name": FIRST_KEY,
            "providerId": "rsa-generated",
            "subComponents": {},
            "config": {
                "priority": ["100"],
                "keySize": ["2048"],
                "algorithm": ["RS256"],
                "active": ["true"],
                "enabled": ["true"],
            },
        }])
    );
    assert_eq!(
        realm["components"].as_object().map(serde_json::Map::len),
        Some(1)
    );
}

#[test]
fn each_client_carries_its_own_audience_and_only_the_caller_client_the_one_the_nodes_require() {
    let realm = realm_import();

    let audiences: Vec<(String, Vec<String>)> = realm["clients"]
        .as_array()
        .expect("the realm has clients")
        .iter()
        .map(|client| {
            let named = client["protocolMappers"]
                .as_array()
                .expect("a client lists its mappers")
                .iter()
                .map(|mapper| {
                    mapper["config"]["included.custom.audience"]
                        .as_str()
                        .expect("a mapper names an audience")
                        .to_owned()
                })
                .collect();
            (
                client["clientId"]
                    .as_str()
                    .expect("a client has an id")
                    .to_owned(),
                named,
            )
        })
        .collect();

    assert_eq!(
        audiences,
        vec![
            (CALLER_CLIENT.to_owned(), vec![AUDIENCE.to_owned()]),
            (OTHER_CLIENT.to_owned(), vec![OTHER_AUDIENCE.to_owned()]),
        ]
    );
}

#[test]
fn the_user_is_fully_set_up_so_that_the_password_grant_asks_for_nothing_more() {
    let user = &realm_import()["users"][0];

    assert_eq!(user["id"], USER_ID);
    assert_eq!(user["username"], USER);
    assert_eq!(user["emailVerified"], true);
    assert_eq!(user["requiredActions"], json!([]));
    assert_eq!(user["credentials"][0]["temporary"], false);
}

#[test]
fn a_signing_key_to_add_has_the_priority_it_is_given() {
    let key = signing_key("signing-2", 200);

    assert_eq!(key["name"], "signing-2");
    assert_eq!(key["config"]["priority"], json!(["200"]));
}

#[test]
fn the_header_and_claims_of_a_token_are_read_as_its_issuer_wrote_them() {
    let token = compact(
        &json!({"alg": "RS256", "kid": "k1"}),
        &json!({"sub": "alice"}),
    );

    assert_eq!(
        token_header(&token),
        Some(json!({"alg": "RS256", "kid": "k1"}))
    );
    assert_eq!(token_claims(&token), Some(json!({"sub": "alice"})));
}

#[test]
fn what_is_not_a_token_has_no_header_and_no_claims() {
    assert_eq!(token_header("not-base64!.x.y"), None);
    assert_eq!(token_claims("onlyone"), None);
}
