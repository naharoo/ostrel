use super::*;

const SECRET: &str = "eyJhbGciOiJSUzI1NiJ9.a-secret-payload.a-secret-signature";

fn token() -> ForwardedToken {
    ForwardedToken::new(Bytes::from_static(SECRET.as_bytes()))
}

#[test]
fn debug_output_names_the_type_and_never_the_token() {
    assert_eq!(format!("{:?}", token()), "ForwardedToken(<redacted>)");
}

#[test]
fn pretty_debug_output_never_shows_the_token() {
    assert_eq!(format!("{:#?}", token()), "ForwardedToken(<redacted>)");
}

#[test]
fn the_holder_of_a_token_prints_without_it() {
    #[derive(Debug)]
    #[expect(dead_code, reason = "read only through its Debug output")]
    struct Holder {
        token: Option<ForwardedToken>,
    }
    let held = format!(
        "{:?}",
        Holder {
            token: Some(token())
        }
    );

    assert!(!held.contains("secret"), "{held}");
    assert_eq!(held, "Holder { token: Some(ForwardedToken(<redacted>)) }");
}

#[test]
fn the_token_is_read_back_whole() {
    assert_eq!(token().expose().as_ref(), SECRET.as_bytes());
}
