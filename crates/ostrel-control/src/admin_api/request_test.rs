use bytes::Bytes;

use super::*;

fn json(text: &str) -> Bytes {
    Bytes::from(text.to_owned())
}

#[test]
fn a_json_body_names_the_package_the_descriptor_set_and_the_force_flag() {
    let upload = from_json(&json(
        r#"{"package":"acme.orders.v1","descriptor_set":"AQID","force":true}"#,
    ))
    .unwrap();

    assert_eq!(
        upload,
        ContractUpload {
            package: "acme.orders.v1".to_owned(),
            descriptor_set: Bytes::from_static(&[1, 2, 3]),
            force: true,
        }
    );
}

#[test]
fn a_json_body_without_a_force_flag_is_not_a_forced_push() {
    let upload = from_json(&json(
        r#"{"package":"acme.orders.v1","descriptor_set":"AQID"}"#,
    ))
    .unwrap();

    assert!(!upload.force);
}

#[test]
fn a_json_body_without_a_package_is_refused() {
    assert_eq!(
        from_json(&json(r#"{"descriptor_set":"AQID"}"#)).err(),
        Some(UploadError::MissingField { field: "package" })
    );
}

#[test]
fn a_json_body_without_a_descriptor_set_is_refused() {
    assert_eq!(
        from_json(&json(r#"{"package":"acme.orders.v1"}"#)).err(),
        Some(UploadError::MissingField {
            field: "descriptor_set"
        })
    );
}

#[test]
fn a_json_body_with_an_unknown_field_is_refused() {
    assert_eq!(
        from_json(&json(
            r#"{"package":"acme.orders.v1","descriptor_set":"AQID","revision":2}"#
        ))
        .err(),
        Some(UploadError::UnknownField {
            field: "revision".to_owned()
        })
    );
}

#[test]
fn a_json_body_that_is_not_json_is_refused() {
    assert_eq!(
        from_json(&json("not json")).err(),
        Some(UploadError::InvalidJson {
            detail: "expected ident at line 1 column 2".to_owned()
        })
    );
}

#[test]
fn a_json_body_that_is_not_an_object_is_refused() {
    assert_eq!(
        from_json(&json("[]")).err(),
        Some(UploadError::InvalidJson {
            detail: "the request body is not a JSON object".to_owned()
        })
    );
}

#[test]
fn a_json_package_that_is_not_a_string_is_refused() {
    assert_eq!(
        from_json(&json(r#"{"package":7,"descriptor_set":"AQID"}"#)).err(),
        Some(UploadError::InvalidField {
            field: "package",
            detail: "it is not a string".to_owned()
        })
    );
}

#[test]
fn a_json_force_flag_that_is_not_a_boolean_is_refused() {
    assert_eq!(
        from_json(&json(
            r#"{"package":"acme.orders.v1","descriptor_set":"AQID","force":"yes"}"#
        ))
        .err(),
        Some(UploadError::InvalidField {
            field: "force",
            detail: "it is not a boolean".to_owned()
        })
    );
}

#[test]
fn a_descriptor_set_that_is_not_base64_is_refused() {
    assert_eq!(
        from_json(&json(
            r#"{"package":"acme.orders.v1","descriptor_set":"not base64"}"#
        ))
        .err(),
        Some(UploadError::InvalidBase64)
    );
}

#[test]
fn multipart_parts_carry_the_package_the_descriptor_set_and_the_force_flag() {
    let upload = from_parts(vec![
        ("package".to_owned(), Bytes::from_static(b"acme.orders.v1")),
        ("descriptor_set".to_owned(), Bytes::from_static(&[1, 2, 3])),
        ("force".to_owned(), Bytes::from_static(b"true")),
    ])
    .unwrap();

    assert_eq!(
        upload,
        ContractUpload {
            package: "acme.orders.v1".to_owned(),
            descriptor_set: Bytes::from_static(&[1, 2, 3]),
            force: true,
        }
    );
}

#[test]
fn multipart_parts_without_a_force_flag_are_not_a_forced_push() {
    let upload = from_parts(vec![
        ("package".to_owned(), Bytes::from_static(b"acme.orders.v1")),
        ("descriptor_set".to_owned(), Bytes::from_static(&[1, 2, 3])),
    ])
    .unwrap();

    assert!(!upload.force);
}

#[test]
fn multipart_parts_without_a_package_are_refused() {
    assert_eq!(
        from_parts(vec![(
            "descriptor_set".to_owned(),
            Bytes::from_static(&[1])
        )])
        .err(),
        Some(UploadError::MissingField { field: "package" })
    );
}

#[test]
fn multipart_parts_without_a_descriptor_set_are_refused() {
    assert_eq!(
        from_parts(vec![(
            "package".to_owned(),
            Bytes::from_static(b"acme.orders.v1")
        )])
        .err(),
        Some(UploadError::MissingField {
            field: "descriptor_set"
        })
    );
}

#[test]
fn multipart_parts_with_an_unknown_part_are_refused() {
    assert_eq!(
        from_parts(vec![
            ("package".to_owned(), Bytes::from_static(b"acme.orders.v1")),
            ("descriptor_set".to_owned(), Bytes::from_static(&[1])),
            ("revision".to_owned(), Bytes::from_static(b"2")),
        ])
        .err(),
        Some(UploadError::UnknownField {
            field: "revision".to_owned()
        })
    );
}

#[test]
fn multipart_parts_with_a_part_twice_are_refused() {
    assert_eq!(
        from_parts(vec![
            ("package".to_owned(), Bytes::from_static(b"acme.orders.v1")),
            ("package".to_owned(), Bytes::from_static(b"acme.billing.v1")),
            ("descriptor_set".to_owned(), Bytes::from_static(&[1])),
        ])
        .err(),
        Some(UploadError::RepeatedField {
            field: "package".to_owned()
        })
    );
}

#[test]
fn a_multipart_package_that_is_not_text_is_refused() {
    assert_eq!(
        from_parts(vec![
            ("package".to_owned(), Bytes::from_static(&[0xff, 0xfe])),
            ("descriptor_set".to_owned(), Bytes::from_static(&[1])),
        ])
        .err(),
        Some(UploadError::InvalidField {
            field: "package",
            detail: "it is not text".to_owned()
        })
    );
}

#[test]
fn a_multipart_force_flag_that_is_not_a_boolean_is_refused() {
    assert_eq!(
        from_parts(vec![
            ("package".to_owned(), Bytes::from_static(b"acme.orders.v1")),
            ("descriptor_set".to_owned(), Bytes::from_static(&[1])),
            ("force".to_owned(), Bytes::from_static(b"yes")),
        ])
        .err(),
        Some(UploadError::InvalidField {
            field: "force",
            detail: "it is not `true` or `false`".to_owned()
        })
    );
}

#[test]
fn upload_error_messages_name_the_field_and_the_problem() {
    assert_eq!(
        [
            UploadError::MissingField { field: "package" }.to_string(),
            UploadError::UnknownField {
                field: "revision".to_owned()
            }
            .to_string(),
            UploadError::RepeatedField {
                field: "package".to_owned()
            }
            .to_string(),
            UploadError::InvalidBase64.to_string(),
            UploadError::InvalidField {
                field: "force",
                detail: "it is not a boolean".to_owned()
            }
            .to_string(),
            UploadError::UnsupportedMediaType {
                content_type: "text/plain".to_owned()
            }
            .to_string(),
            UploadError::PayloadTooLarge { limit: 10 }.to_string(),
        ],
        [
            "the request names no `package`",
            "the request has an unknown field `revision`",
            "the request names `package` twice",
            "the descriptor set is not base64",
            "the request's `force` is invalid: it is not a boolean",
            "the request's content type `text/plain` is not supported",
            "the request body is larger than 10 bytes",
        ]
    );
}

#[test]
fn a_json_descriptor_set_that_is_not_a_string_is_refused() {
    assert_eq!(
        from_json(&json(r#"{"package":"acme.orders.v1","descriptor_set":7}"#)).err(),
        Some(UploadError::InvalidField {
            field: "descriptor_set",
            detail: "it is not a string".to_owned()
        })
    );
}

#[test]
fn multipart_parts_with_the_descriptor_set_twice_are_refused() {
    assert_eq!(
        from_parts(vec![
            ("package".to_owned(), Bytes::from_static(b"acme.orders.v1")),
            ("descriptor_set".to_owned(), Bytes::from_static(&[1])),
            ("descriptor_set".to_owned(), Bytes::from_static(&[2])),
        ])
        .err(),
        Some(UploadError::RepeatedField {
            field: "descriptor_set".to_owned()
        })
    );
}

#[test]
fn multipart_parts_with_the_force_flag_twice_are_refused() {
    assert_eq!(
        from_parts(vec![
            ("package".to_owned(), Bytes::from_static(b"acme.orders.v1")),
            ("descriptor_set".to_owned(), Bytes::from_static(&[1])),
            ("force".to_owned(), Bytes::from_static(b"true")),
            ("force".to_owned(), Bytes::from_static(b"false")),
        ])
        .err(),
        Some(UploadError::RepeatedField {
            field: "force".to_owned()
        })
    );
}

#[test]
fn multipart_parts_with_a_force_flag_of_false_are_not_a_forced_push() {
    let upload = from_parts(vec![
        ("package".to_owned(), Bytes::from_static(b"acme.orders.v1")),
        ("descriptor_set".to_owned(), Bytes::from_static(&[1])),
        ("force".to_owned(), Bytes::from_static(b"false")),
    ])
    .unwrap();

    assert!(!upload.force);
}
