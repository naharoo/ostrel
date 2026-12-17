//! The files the UI serves are the ones that were vendored and written, and carry what the reference decided.

use std::collections::BTreeSet;

use axum::http::StatusCode;
use ring::digest::{SHA256, digest};

use super::test_support::*;

const HTMX_SHA256: &str = "e209dda5c8235479f3166defc7750e1dbcd5a5c1808b7792fc2e6733768fb447";

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .flat_map(|byte| [byte >> 4, byte & 0x0f])
        .map(|nibble| char::from_digit(u32::from(nibble), 16).unwrap())
        .collect()
}

#[tokio::test]
async fn htmx_is_the_file_whose_sha256_is_recorded_in_its_notice() {
    let h = harness().await;
    let _log = h.log.guard();

    let served = Browser::default()
        .get(&h.app, "/ui/assets/htmx.min.js")
        .await;

    assert_eq!(served.status, StatusCode::OK);
    assert_eq!(hex(digest(&SHA256, &served.bytes).as_ref()), HTMX_SHA256);
    let notice = include_str!("static/htmx.NOTICE.md");
    assert!(notice.contains(HTMX_SHA256));
    assert!(notice.contains("Zero-Clause BSD"));
    assert!(notice.contains("Version: 2.0.4"));
}

#[tokio::test]
async fn each_asset_is_served_with_its_type() {
    let h = harness().await;
    let _log = h.log.guard();

    for (path, content_type) in [
        ("/ui/assets/htmx.min.js", "text/javascript; charset=utf-8"),
        ("/ui/assets/ostrel.js", "text/javascript; charset=utf-8"),
        ("/ui/assets/ostrel.css", "text/css; charset=utf-8"),
    ] {
        let reply = Browser::default().get(&h.app, path).await;

        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert_eq!(reply.header("content-type"), Some(content_type), "{path}");
    }
}

#[tokio::test]
async fn an_asset_needs_no_session() {
    let h = harness().await;
    let _log = h.log.guard();

    let reply = Browser::default()
        .get(&h.app, "/ui/assets/ostrel.css")
        .await;

    assert_eq!(reply.status, StatusCode::OK);
}

#[tokio::test]
async fn an_asset_that_does_not_exist_is_not_found_and_a_path_into_the_files_is_not_a_path() {
    let h = harness().await;
    let _log = h.log.guard();

    for path in [
        "/ui/assets/nothing.js",
        "/ui/assets/",
        "/ui/assets/../signin",
        "/ui/assets/%2e%2e/signin",
    ] {
        let reply = Browser::default().get(&h.app, path).await;

        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
    }
}

/// Every custom property `text` declares, as name and value.
fn properties(text: &str) -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    for line in text.lines() {
        for chunk in line.split("--").skip(1) {
            let Some((name, tail)) = chunk.split_once(':') else {
                continue;
            };
            let valid = !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            if valid {
                let value = tail.split(';').next().unwrap_or("").trim();
                found.insert((format!("--{name}"), value.to_owned()));
            }
        }
    }
    found
}

#[tokio::test]
async fn the_product_stylesheet_keeps_every_token_of_the_reference_in_name_and_value() {
    let h = harness().await;
    let _log = h.log.guard();
    let reference = include_str!("../../../../docs/design/ui/styles.css");

    let product = Browser::default()
        .get(&h.app, "/ui/assets/ostrel.css")
        .await
        .body;

    let wanted = properties(reference);
    let kept = properties(&product);
    assert!(
        wanted.len() > 100,
        "the reference declares only {} properties",
        wanted.len()
    );
    let lost: Vec<_> = wanted.difference(&kept).collect();
    assert!(lost.is_empty(), "the product lost or changed: {lost:?}");
}

#[tokio::test]
async fn the_product_stylesheet_defines_both_themes_as_the_reference_does() {
    let h = harness().await;
    let _log = h.log.guard();

    let product = Browser::default()
        .get(&h.app, "/ui/assets/ostrel.css")
        .await
        .body;

    assert!(product.contains("color-scheme: light dark;"));
    assert!(product.contains("light-dark("));
    assert!(product.contains(".sprite { position: absolute; }"));
}
