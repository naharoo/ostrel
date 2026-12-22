use ostrel_e2e::redis::Redis;

use super::{UnlinkError, unlink_prefix};

const SEEDED_UNDER_THE_PREFIX: usize = 1_200;

async fn set_all(url: &str, keys: &[String]) {
    let client = redis::Client::open(url).expect("the url of the container is one");
    let mut connection = client
        .get_multiplexed_async_connection()
        .await
        .expect("the container answers");
    for key in keys {
        let _: () = redis::cmd("SET")
            .arg(key)
            .arg("v")
            .query_async(&mut connection)
            .await
            .expect("a key is set");
    }
}

#[tokio::test]
async fn every_key_under_the_prefix_goes_and_no_key_outside_it() {
    let redis = Redis::start().await.expect("a Redis starts");
    let under: Vec<String> = (0..SEEDED_UNDER_THE_PREFIX)
        .map(|n| format!("bench-one:call:{n}"))
        .collect();
    let outside = [
        "bench-two:call:1",
        "bench-one",
        "xbench-one:call:1",
        "BENCH-ONE:call:1",
        "other:bench-one:",
    ];
    set_all(redis.url(), &under).await;
    set_all(
        redis.url(),
        &outside
            .iter()
            .map(|key| (*key).to_owned())
            .collect::<Vec<_>>(),
    )
    .await;

    let removed = unlink_prefix(redis.url(), "bench-one:")
        .await
        .expect("the unlink succeeds");

    assert_eq!(removed, 1_200);
    let mut left = redis.keys("*").await.expect("the keys are listed");
    let mut expected: Vec<String> = outside.iter().map(|key| (*key).to_owned()).collect();
    left.sort();
    expected.sort();
    assert_eq!(left, expected);
}

#[tokio::test]
async fn a_prefix_with_glob_characters_matches_only_itself() {
    let redis = Redis::start().await.expect("a Redis starts");
    set_all(
        redis.url(),
        &[
            "we*ird?[x]:a".to_owned(),
            "we*ird?[x]:b".to_owned(),
            "weXirdY[x]:a".to_owned(),
            "we*ird?x:a".to_owned(),
        ],
    )
    .await;

    let removed = unlink_prefix(redis.url(), "we*ird?[x]:")
        .await
        .expect("the unlink succeeds");

    assert_eq!(removed, 2);
    assert_eq!(
        redis.keys("*").await.expect("the keys are listed"),
        ["we*ird?x:a", "weXirdY[x]:a"]
    );
}

#[tokio::test]
async fn a_prefix_nothing_lives_under_unlinks_nothing() {
    let redis = Redis::start().await.expect("a Redis starts");
    set_all(redis.url(), &["kept:1".to_owned()]).await;
    assert_eq!(
        unlink_prefix(redis.url(), "gone:").await.expect("succeeds"),
        0
    );
    assert_eq!(redis.keys("*").await.expect("listed"), ["kept:1"]);
}

#[tokio::test]
async fn an_empty_prefix_is_refused_before_anything_is_touched() {
    let redis = Redis::start().await.expect("a Redis starts");
    set_all(redis.url(), &["kept:1".to_owned()]).await;
    let refused = unlink_prefix(redis.url(), "").await;
    assert!(matches!(refused, Err(UnlinkError::EmptyPrefix)));
    assert_eq!(
        UnlinkError::EmptyPrefix.to_string(),
        "an empty key prefix would unlink every key of the Backend: refused"
    );
    assert_eq!(redis.keys("*").await.expect("listed"), ["kept:1"]);
}

#[tokio::test]
async fn a_url_that_is_not_one_is_refused_by_name() {
    let refused = unlink_prefix("not a url", "p:").await;
    assert!(matches!(refused, Err(UnlinkError::Url(_))));
}

#[tokio::test]
async fn a_prefix_that_does_not_end_in_a_delimiter_is_refused_and_nothing_is_unlinked() {
    let redis = Redis::start().await.expect("a Redis starts");
    let keys = ["bench:call:1", "bench2:call:1", "bench-other:call:1"].map(str::to_owned);
    set_all(redis.url(), &keys).await;
    let refused = unlink_prefix(redis.url(), "bench").await;
    assert!(
        matches!(&refused, Err(UnlinkError::UndelimitedPrefix(prefix)) if prefix == "bench"),
        "{refused:?}"
    );
    assert_eq!(
        UnlinkError::UndelimitedPrefix("bench".to_owned()).to_string(),
        "the key prefix `bench` does not end in `:` or `-`: it would also unlink the keys of every prefix that begins with it"
    );
    let client = redis::Client::open(redis.url()).expect("a url");
    let mut connection = client
        .get_multiplexed_async_connection()
        .await
        .expect("connects");
    let left: u64 = redis::cmd("DBSIZE")
        .query_async(&mut connection)
        .await
        .expect("DBSIZE answers");
    assert_eq!(left, 3);
}

#[tokio::test]
async fn a_prefix_that_ends_in_a_dash_unlinks_every_prefix_that_begins_with_it_and_no_other_key() {
    let redis = Redis::start().await.expect("a Redis starts");
    set_all(
        redis.url(),
        &[
            "bench-one:call:1".to_owned(),
            "bench-two:call:1".to_owned(),
            "bench:call:1".to_owned(),
            "xbench-one:call:1".to_owned(),
        ],
    )
    .await;
    let removed = unlink_prefix(redis.url(), "bench-")
        .await
        .expect("the unlink succeeds");
    assert_eq!(removed, 2);
    assert_eq!(
        redis.keys("*").await.expect("listed"),
        ["bench:call:1", "xbench-one:call:1"]
    );
}

// The build carries both `ring` and `aws-lc-rs`, so rustls has no process default and a TLS client that does not name
// one panics inside redis-rs. The peer here speaks no TLS at all: the only acceptable outcome is an error.
#[tokio::test]
async fn a_tls_url_to_a_peer_that_speaks_no_tls_fails_with_an_error_and_never_panics() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a local port is free");
    let port = listener.local_addr().expect("the port is readable").port();
    std::thread::spawn(move || {
        while let Ok((socket, _)) = listener.accept() {
            drop(socket);
        }
    });
    let failed = unlink_prefix(&format!("rediss://127.0.0.1:{port}/#insecure"), "p:").await;
    assert!(matches!(failed, Err(UnlinkError::Backend(_))), "{failed:?}");
}
