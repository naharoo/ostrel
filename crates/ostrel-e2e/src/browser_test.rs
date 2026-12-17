use serde_json::json;

use super::*;

#[test]
fn the_capabilities_ask_for_firefox_and_nothing_else() {
    assert_eq!(
        capabilities(false),
        json!({"capabilities": {"alwaysMatch": {"browserName": "firefox"}}})
    );
    assert_eq!(
        capabilities(true),
        json!({"capabilities": {"alwaysMatch": {"browserName": "firefox", "acceptInsecureCerts": true}}})
    );
}

#[test]
fn a_webdriver_answer_gives_its_value_and_an_error_gives_its_name_and_message() {
    assert_eq!(
        value_of(&json!({"value": {"sessionId": "abc"}})).unwrap(),
        json!({"sessionId": "abc"})
    );
    let refused =
        value_of(&json!({"value": {"error": "no such element", "message": "gone"}})).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "the browser refused: no such element: gone"
    );
}

#[test]
fn an_answer_without_a_value_is_a_malformed_one() {
    assert_eq!(
        value_of(&json!({"status": 1})).unwrap_err().to_string(),
        "the browser's answer has no value"
    );
}

#[test]
fn a_script_that_reads_a_selector_quotes_it() {
    assert_eq!(
        matches_script("a[href=\"x\"]"),
        "return document.querySelectorAll(\"a[href=\\\"x\\\"]\").length;"
    );
}

#[test]
fn the_element_key_of_the_w3c_protocol_is_the_one_read() {
    let element = json!({"value": {"element-6066-11e4-a52e-4f735466cecf": "id-1"}});

    assert_eq!(element_id(&value_of(&element).unwrap()).unwrap(), "id-1");
    assert!(element_id(&json!({})).is_err());
}
