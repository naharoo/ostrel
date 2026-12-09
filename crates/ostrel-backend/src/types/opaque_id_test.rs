use super::*;

#[test]
fn session_id_keeps_its_text() {
    let session_id = SessionId::try_from("s-42").unwrap();

    assert_eq!(session_id.as_str(), "s-42");
    assert_eq!(session_id.to_string(), "s-42");
}

#[test]
fn session_id_rejects_empty_text() {
    assert_eq!(
        SessionId::try_from(""),
        Err(OpaqueIdError::Empty {
            type_name: "SessionId"
        })
    );
}

#[test]
fn claim_id_keeps_its_text() {
    assert_eq!(ClaimId::try_from("claim-7").unwrap().as_str(), "claim-7");
}

#[test]
fn claim_id_rejects_empty_text() {
    assert_eq!(
        ClaimId::try_from(""),
        Err(OpaqueIdError::Empty {
            type_name: "ClaimId"
        })
    );
}

#[test]
fn expiry_id_keeps_its_text() {
    assert_eq!(ExpiryId::try_from("entry-1").unwrap().as_str(), "entry-1");
}

#[test]
fn expiry_id_rejects_empty_text() {
    assert_eq!(
        ExpiryId::try_from(""),
        Err(OpaqueIdError::Empty {
            type_name: "ExpiryId"
        })
    );
}

#[test]
fn cursor_keeps_its_text() {
    assert_eq!(Cursor::try_from("after:17").unwrap().as_str(), "after:17");
}

#[test]
fn cursor_rejects_empty_text() {
    assert_eq!(
        Cursor::try_from(""),
        Err(OpaqueIdError::Empty {
            type_name: "Cursor"
        })
    );
}

#[test]
fn opaque_id_is_built_from_an_owned_string() {
    assert_eq!(
        SessionId::try_from(String::from("s-1")),
        SessionId::try_from("s-1")
    );
}

#[test]
fn opaque_id_debug_names_its_type() {
    assert_eq!(
        format!("{:?}", ClaimId::try_from("claim-7").unwrap()),
        "ClaimId(\"claim-7\")"
    );
}

#[test]
fn generated_claim_ids_are_not_empty_and_never_equal() {
    let first = ClaimId::generate();
    let second = ClaimId::generate();

    assert!(!first.as_str().is_empty());
    assert_ne!(first, second);
}
