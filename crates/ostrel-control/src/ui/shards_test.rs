//! The shards of the Backend, which the Nodes page lists and the overview names when one does not answer.

use axum::http::StatusCode;
use ostrel_core::membership_listing::ShardInfo;

use super::pages_test::{everything, page_as};
use super::test_support::*;
use crate::admin_api::test_support::scripted_read;
use crate::admin_api::{AdminReads, ReadError};

fn shard(index: u16, endpoint: &str, reachable: bool) -> ShardInfo {
    ShardInfo {
        shard: index,
        endpoint: endpoint.to_owned(),
        first_slot: index * 512,
        last_slot: index * 512 + 511,
        reachable,
        home: index == 0,
    }
}

fn two(second_up: bool) -> AdminReads {
    AdminReads {
        shards: scripted_read(move || {
            Ok(vec![
                shard(0, "redis-0:6379", true),
                shard(1, "redis-1:6379", second_up),
            ])
        })
        .0,
        ..everything()
    }
}

fn shards_panel(body: &str) -> &str {
    let (_before, rest) = body
        .split_once("<h2 id=\"p-shards\">")
        .unwrap_or_else(|| panic!("the Nodes page has a Shards panel: {body}"));
    rest.split_once("</section>").unwrap().0
}

fn attention(body: &str) -> &str {
    let (_before, rest) = body.split_once("<h2 id=\"p-attention\">").unwrap();
    rest.split_once("</section>").unwrap().0
}

fn row<'a>(panel: &'a str, endpoint: &str) -> &'a str {
    let (before, _after) = panel
        .split_once(endpoint)
        .unwrap_or_else(|| panic!("{endpoint}: {panel}"));
    let start = before.rfind("<tr>").unwrap();
    let (_, from_row) = panel.split_at(start);
    from_row.split_once("</tr>").unwrap().0
}

#[tokio::test]
async fn the_nodes_page_lists_each_shard_with_its_slots_its_health_and_which_is_home() {
    let (_h, page) = page_as(two(true), viewer(), "/ui/nodes").await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let panel = shards_panel(&page.body);
    let first = row(panel, "redis-0:6379");
    let second = row(panel, "redis-1:6379");
    assert!(first.contains(">0<") && first.contains("0–511"), "{first}");
    assert!(
        first.contains("reachable") && !first.contains("unreachable"),
        "{first}"
    );
    assert!(first.contains("home"), "{first}");
    assert!(
        second.contains(">1<") && second.contains("512–1023"),
        "{second}"
    );
    assert!(
        second.contains("reachable") && !second.contains("unreachable"),
        "{second}"
    );
    assert!(!second.contains("home"), "{second}");
    assert!(
        panel.contains("as this node last probed it"),
        "the health is what THIS node last probed: {panel}"
    );
}

#[tokio::test]
async fn a_shard_that_is_down_is_unreachable_on_the_nodes_page_and_named_in_needs_attention() {
    let (_h, page) = page_as(two(false), viewer(), "/ui/nodes").await;
    let (_h, overview) = page_as(two(false), viewer(), "/ui/").await;

    let panel = shards_panel(&page.body);
    let second = row(panel, "redis-1:6379");
    assert!(second.contains("unreachable"), "{second}");
    assert!(second.contains("oc-bad"), "{second}");
    assert!(!row(panel, "redis-0:6379").contains("unreachable"));
    let needs = attention(&overview.body);
    assert!(needs.contains("Shard 1"), "{needs}");
    assert!(needs.contains("redis-1:6379"), "{needs}");
    assert!(needs.contains("is unreachable"), "{needs}");
    assert!(needs.contains("href=\"/ui/nodes\""), "{needs}");
    assert!(!needs.contains("Shard 0"), "{needs}");
}

#[tokio::test]
async fn the_overview_names_no_shard_while_every_shard_answers() {
    let (_h, overview) = page_as(two(true), viewer(), "/ui/").await;

    assert!(
        !attention(&overview.body).to_lowercase().contains("shard"),
        "{}",
        overview.body
    );
}

#[tokio::test]
async fn a_backend_of_one_shard_has_no_shards_panel_and_the_overview_says_nothing_of_shards() {
    let reads = AdminReads {
        shards: scripted_read(|| Ok(Vec::new())).0,
        ..everything()
    };
    let (_h, page) = page_as(reads.clone(), viewer(), "/ui/nodes").await;
    let (_h, overview) = page_as(reads, viewer(), "/ui/").await;

    assert_eq!(page.status, StatusCode::OK);
    assert!(!page.body.contains("p-shards"), "{}", page.body);
    assert!(!page.body.contains("Shards"), "{}", page.body);
    assert!(!attention(&overview.body).to_lowercase().contains("shard"));
}

#[tokio::test]
async fn a_listing_that_fails_is_said_in_the_shards_panel_and_in_needs_attention_and_the_page_stays()
 {
    let reads = AdminReads {
        shards: scripted_read(|| {
            Err::<Vec<ShardInfo>, _>(ReadError::Unavailable(
                "the shards could not be probed".to_owned(),
            ))
        })
        .0,
        ..everything()
    };
    let (_h, page) = page_as(reads.clone(), viewer(), "/ui/nodes").await;
    let (_h, overview) = page_as(reads, viewer(), "/ui/").await;

    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    let panel = shards_panel(&page.body);
    assert!(panel.contains("callout-bad"), "{panel}");
    assert!(panel.contains("the shards could not be probed"), "{panel}");
    assert!(page.body.contains("1.4.2"), "the nodes are still listed");
    let needs = attention(&overview.body);
    assert!(needs.contains("Shards"), "{needs}");
    assert!(
        needs.contains("could not be read: the shards could not be probed"),
        "{needs}"
    );
    assert!(!needs.contains("Nothing needs attention."), "{needs}");
}

#[tokio::test]
async fn an_endpoint_is_text_like_any_other_and_a_shard_shows_nothing_but_what_the_listing_holds() {
    let reads = AdminReads {
        shards: scripted_read(|| {
            Ok(vec![
                shard(0, "<script>alert(1)</script>:6379", true),
                shard(1, "\"><img src=x>:6379", false),
            ])
        })
        .0,
        ..everything()
    };
    let (_h, page) = page_as(reads.clone(), viewer(), "/ui/nodes").await;
    let (_h, overview) = page_as(reads, viewer(), "/ui/").await;

    for body in [&page.body, &overview.body] {
        assert!(!body.contains("<script>alert(1)"), "{body}");
        assert!(!body.contains("<img src=x>"), "{body}");
    }
    assert!(
        page.body
            .contains("&lt;script&gt;alert(1)&lt;/script&gt;:6379")
            || page
                .body
                .contains("&#60;script&#62;alert(1)&#60;/script&#62;:6379"),
        "{}",
        page.body
    );
}
