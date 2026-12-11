use super::*;

#[test]
fn a_stop_notice_is_a_json_object_of_text_fields_tagged_by_its_event() {
    let parsed: serde_json::Value =
        serde_json::from_str(&payload("c_1", "no longer wanted")).expect("JSON");

    assert_eq!(
        parsed,
        serde_json::json!({
            "event": "CancelAttempt",
            "call_id": "c_1",
            "branch": "",
            "attempt": "1",
            "reason": "no longer wanted",
        })
    );
}

#[test]
fn a_change_of_the_contracts_is_a_json_object_of_text_fields_tagged_by_its_event() {
    let parsed: serde_json::Value = serde_json::from_str(&contracts_changed(7)).expect("JSON");

    assert_eq!(
        parsed,
        serde_json::json!({ "event": "ContractsChanged", "seq": "7" })
    );
}
