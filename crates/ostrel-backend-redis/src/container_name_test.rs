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
