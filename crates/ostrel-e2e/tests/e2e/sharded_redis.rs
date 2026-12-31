//! A node over several real Redis servers, each its own shard: what the composition root does with a shard that
//! stops, which a refused connection of a single server never shows.

use std::error::Error;

use ostrel::node::readiness::BACKEND_FRESHNESS;
use ostrel_backend::{ShardCount, ShardIndex, SlotMap};
use ostrel_core::armed_waits::BACKEND_PROBE_LABEL;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::redis::Redis;
use std::time::Duration;

use crate::support::{Test, options, with_contracts};

const SHARDS: u16 = 3;
const A_MICROSECOND: Duration = Duration::from_micros(1);

/// Where the shards of a cluster of [`SHARDS`] servers hold their slots.
fn slot_map() -> Result<SlotMap, Box<dyn Error>> {
    Ok(SlotMap::new(ShardCount::new(SHARDS)?))
}

/// The longest command timeout the configuration accepts over [`SHARDS`] shards. A stopped container refuses
/// connections at once, so no scenario here waits for it.
const LONGEST_COMMAND_TIMEOUT: Duration = Duration::from_secs(4);

async fn sharded(mut options: ClusterOptions) -> Result<Cluster, Box<dyn Error>> {
    options.extra.redis_command_timeout = Some(LONGEST_COMMAND_TIMEOUT);
    with_contracts(Cluster::start_sharded(options, None, usize::from(SHARDS)).await?).await
}

fn on_a_manual_clock() -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(1)
    }
}

/// The shard that holds what belongs to no call, as the slot map of [`SHARDS`] servers says.
fn home() -> Result<u16, Box<dyn Error>> {
    Ok(slot_map()?.home_shard().get())
}

fn server(cluster: &Cluster, shard: u16) -> Result<&Redis, Box<dyn Error>> {
    match shard {
        0 => Ok(&cluster.redis),
        other => cluster
            .more_shards
            .get(usize::from(other) - 1)
            .ok_or_else(|| format!("the cluster has no shard {other}").into()),
    }
}

/// One shard of `GET /shards`, as the Admin API words it.
#[derive(Debug, PartialEq, Eq)]
struct Listed {
    shard: u64,
    endpoint: String,
    first_slot: u64,
    last_slot: u64,
    health: String,
}

async fn listing(cluster: &Cluster) -> Result<Vec<Listed>, Box<dyn Error>> {
    let answer = cluster.admin_get(0, "/shards").await?;
    if answer.status != 200 {
        return Err(format!("GET /shards answered {}: {}", answer.status, answer.body).into());
    }
    let field = |item: &serde_json::Value, name: &str| item.get(name).cloned().unwrap_or_default();
    answer
        .body
        .get("items")
        .and_then(serde_json::Value::as_array)
        .ok_or("GET /shards lists no items")?
        .iter()
        .map(|item| {
            Ok(Listed {
                shard: field(item, "shard").as_u64().ok_or("no shard index")?,
                endpoint: field(item, "endpoint")
                    .as_str()
                    .ok_or("no endpoint")?
                    .to_owned(),
                first_slot: field(item, "firstSlot").as_u64().ok_or("no first slot")?,
                last_slot: field(item, "lastSlot").as_u64().ok_or("no last slot")?,
                health: field(item, "health")
                    .as_str()
                    .ok_or("no health")?
                    .to_owned(),
            })
        })
        .collect()
}

/// What the listing of a cluster says of each shard when every shard but those in `down` is up.
fn expected_listing(cluster: &Cluster, down: &[u16]) -> Result<Vec<Listed>, Box<dyn Error>> {
    let map = slot_map()?;
    (0..SHARDS)
        .map(|shard| {
            let slots = map
                .slots_of(ShardIndex::new(shard))
                .ok_or("a shard of the map holds no slots")?;
            let address = server(cluster, shard)?
                .url()
                .strip_prefix("redis://")
                .ok_or("a shard's url is not a redis url")?
                .to_owned();
            Ok(Listed {
                shard: u64::from(shard),
                endpoint: address,
                first_slot: u64::from(slots.start),
                last_slot: u64::from(slots.end - 1),
                health: if down.contains(&shard) {
                    "unreachable"
                } else {
                    "reachable"
                }
                .to_owned(),
            })
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_stays_ready_past_the_freshness_window_when_a_shard_other_than_its_home_is_stopped()
-> Test {
    let cluster = sharded(on_a_manual_clock()).await?;
    let asleep = cluster.until_asleep(0, BACKEND_PROBE_LABEL).await?;
    assert_eq!(cluster.node(0).ready_status().await, Ok(Some(200)));

    server(&cluster, 1)?.kill().await?;
    cluster
        .advance_clock(BACKEND_FRESHNESS + A_MICROSECOND)
        .await?;
    cluster
        .until_asleep_after(0, BACKEND_PROBE_LABEL, asleep)
        .await?;

    assert_eq!(cluster.node(0).ready_status().await, Ok(Some(200)));
    assert_eq!(listing(&cluster).await?, expected_listing(&cluster, &[1])?);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_is_unready_once_its_home_shard_is_stopped_whatever_the_other_shards_answer() -> Test
{
    let cluster = sharded(on_a_manual_clock()).await?;
    let asleep = cluster.until_asleep(0, BACKEND_PROBE_LABEL).await?;
    assert_eq!(cluster.node(0).ready_status().await, Ok(Some(200)));

    let home = home()?;
    server(&cluster, home)?.kill().await?;
    cluster
        .move_clock(BACKEND_FRESHNESS + A_MICROSECOND)
        .await?;
    cluster
        .until_asleep_after(0, BACKEND_PROBE_LABEL, asleep)
        .await?;

    let refused =
        crate::http_support::Request::get(&format!("{}/readyz", cluster.node(0).ops_url()))
            .send()
            .await?;
    assert_eq!(
        (refused.status, refused.body.as_slice()),
        (503, br#"{"failing":["backend_reachable"]}"#.as_slice())
    );
    assert_eq!(
        listing(&cluster).await?,
        expected_listing(&cluster, &[home])?
    );
    Ok(())
}
