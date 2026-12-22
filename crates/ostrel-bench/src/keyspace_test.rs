use super::Keyspace;

#[test]
fn a_shared_backends_keys_all_begin_with_the_prefix_the_environment_gave() {
    let keys = Keyspace::under("redis://backend.invalid:6379", "bench-prefix:");
    for name in ["claim", "branches", "waiters", "herd", "sweep"] {
        let prefix = keys.key_prefix(name, "id-1");
        assert!(prefix.starts_with("bench-prefix:"), "{name}: {prefix}");
        assert_eq!(prefix, format!("bench-prefix:{name}-id-1:"));
    }
}

#[test]
fn the_local_backends_keys_are_what_they_always_were() {
    assert_eq!(
        Keyspace::local("redis://127.0.0.1:1").key_prefix("claim", "id-1"),
        "bench-claim-id-1:"
    );
}

#[test]
fn two_backends_of_one_benchmark_never_share_a_prefix() {
    let keys = Keyspace::under("redis://backend.invalid:6379", "p:");
    assert_ne!(keys.key_prefix("claim", "a"), keys.key_prefix("claim", "b"));
}
