use crate::container_name::unique;

#[test]
fn two_names_for_one_role_differ() {
    assert_ne!(unique("redis"), unique("redis"));
}

#[test]
fn a_name_carries_the_process_that_started_the_container_and_its_role() {
    let name = unique("redis");

    assert!(
        name.starts_with(&format!("ostrel-redis-tests-redis-{}-", std::process::id())),
        "{name}"
    );
}

#[test]
fn a_name_is_one_docker_accepts() {
    let name = unique("redis");

    assert!(
        name.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
            && name.starts_with(|c: char| c.is_ascii_alphanumeric()),
        "{name}"
    );
}

fn identity_of(name: &str) -> &str {
    name.strip_prefix("ostrel-redis-tests-redis-")
        .unwrap_or_else(|| panic!("{name} does not start with its role prefix"))
}

#[test]
fn a_name_ends_in_an_identity_no_other_process_can_draw() {
    let name = unique("redis");

    let identity = uuid::Uuid::try_parse(identity_of(&name))
        .unwrap_or_else(|error| panic!("{name} does not end in a uuid: {error}"));
    assert_eq!(identity.get_version_num(), 7, "{name}");
}

#[test]
fn two_names_made_in_one_process_differ_in_their_identity() {
    let first = unique("redis");
    let second = unique("redis");

    assert_ne!(identity_of(&first), identity_of(&second));
}

#[test]
fn a_name_does_not_depend_on_the_process_id() {
    let name = unique("redis");

    assert_eq!(
        name.len(),
        "ostrel-redis-tests-redis-".len() + 32,
        "{name}: only the role and a simple uuid, no process id or counter"
    );
}
