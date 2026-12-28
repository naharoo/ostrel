use super::*;

#[test]
fn an_inner_id_is_tagged_with_the_shard_that_made_it() {
    assert_eq!(tag(ShardIndex::new(3), "abc"), "3:abc");
    assert_eq!(tag(ShardIndex::new(0), ""), "0:");
}

#[test]
fn a_tagged_id_gives_back_its_shard_and_the_inner_id() {
    assert_eq!(untag("3:abc"), Some((ShardIndex::new(3), "abc")));
    assert_eq!(untag("1023:x"), Some((ShardIndex::new(1023), "x")));
}

#[test]
fn an_inner_id_that_holds_the_separator_comes_back_whole() {
    assert_eq!(untag("2:a:b:"), Some((ShardIndex::new(2), "a:b:")));
    assert_eq!(
        untag(&tag(ShardIndex::new(7), "1:2")),
        Some((ShardIndex::new(7), "1:2"))
    );
}

#[test]
fn an_id_without_a_shard_number_is_not_tagged() {
    assert_eq!(untag("abc"), None);
    assert_eq!(untag(":abc"), None);
    assert_eq!(untag("x:abc"), None);
    assert_eq!(untag("-1:abc"), None);
    assert_eq!(untag("65536:abc"), None);
    assert_eq!(untag(""), None);
}

#[test]
fn a_shard_number_that_is_not_written_canonically_is_not_a_tag() {
    assert_eq!(untag("007:x"), None);
    assert_eq!(untag("00:x"), None);
    assert_eq!(untag("01:x"), None);
    assert_eq!(untag("0:x"), Some((ShardIndex::new(0), "x")));
}
