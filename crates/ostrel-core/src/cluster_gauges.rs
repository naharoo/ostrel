//! The four gauges that are facts of the cluster, not of a node, and the registry that holds them apart from the
//! node's other metrics: they carry no `node` label, so a sum over nodes is the truth and not a multiple of it.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::Hash;
use std::sync::{Mutex, PoisonError};

use ostrel_backend::types::ClusterCounts;
use ostrel_gateway_proto::identifiers::OpId;
use prometheus_client::encoding::{
    EncodeLabel as _, EncodeLabelSet, LabelSetEncoder, prometheus_text, text,
};
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::registry::Registry;

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct OpLabels {
    op: String,
}

/// The labels of a gauge by op and group, whose `group` is left out where the config turns it off.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct OpGroupLabels {
    op: String,
    group: Option<String>,
}

impl EncodeLabelSet for OpGroupLabels {
    fn encode(&self, encoder: &mut LabelSetEncoder<'_>) -> Result<(), fmt::Error> {
        ("op", self.op.as_str()).encode(encoder.encode_label())?;
        if let Some(group) = &self.group {
            ("group", group.as_str()).encode(encoder.encode_label())?;
        }
        Ok(())
    }
}

/// The label sets each gauge shows now, which tell what a new reading takes away.
#[derive(Default)]
struct Shown {
    in_flight: HashSet<OpLabels>,
    queue_depth: HashSet<OpGroupLabels>,
    registrations: HashSet<OpGroupLabels>,
    free_credits: HashSet<OpGroupLabels>,
}

pub(crate) struct ClusterSeries {
    registry: Registry,
    group_label: bool,
    in_flight: Family<OpLabels, Gauge>,
    queue_depth: Family<OpGroupLabels, Gauge>,
    registrations: Family<OpGroupLabels, Gauge>,
    free_credits: Family<OpGroupLabels, Gauge>,
    shown: Mutex<Shown>,
}

impl fmt::Debug for ClusterSeries {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClusterSeries")
            .finish_non_exhaustive()
    }
}

impl ClusterSeries {
    pub(crate) fn new(group_label: bool) -> Self {
        let mut registry = Registry::default();
        let in_flight = Family::default();
        let queue_depth = Family::default();
        let registrations = Family::default();
        let free_credits = Family::default();
        registry.register(
            "ostrel_calls_in_flight",
            "Calls admitted and not yet terminal, as the Backend counts them",
            in_flight.clone(),
        );
        registry.register(
            "ostrel_queue_depth",
            "Invocations dispatched and not yet claimed",
            queue_depth.clone(),
        );
        registry.register(
            "ostrel_registrations",
            "Live registrations of responders",
            registrations.clone(),
        );
        registry.register(
            "ostrel_responder_free_credits",
            "Credits the live registrations of responders last advertised",
            free_credits.clone(),
        );
        Self {
            registry,
            group_label,
            in_flight,
            queue_depth,
            registrations,
            free_credits,
            shown: Mutex::new(Shown::default()),
        }
    }

    /// Shows exactly these counts: every series of an earlier reading that is not among them goes.
    pub(crate) fn show(&self, counts: &ClusterCounts) {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        replace(
            &self.in_flight,
            &mut shown.in_flight,
            counts
                .calls_in_flight
                .iter()
                .map(|(op, count)| (OpLabels { op: op.to_string() }, *count)),
        );
        replace(
            &self.queue_depth,
            &mut shown.queue_depth,
            counts
                .queue_depth
                .iter()
                .map(|((op, queue), count)| (self.labels(op, &queue.to_string()), *count)),
        );
        replace(
            &self.registrations,
            &mut shown.registrations,
            counts
                .registrations
                .iter()
                .map(|((op, group), count)| (self.labels(op, &group.to_string()), *count)),
        );
        replace(
            &self.free_credits,
            &mut shown.free_credits,
            counts
                .free_credits
                .iter()
                .map(|((op, group), count)| (self.labels(op, &group.to_string()), *count)),
        );
    }

    /// Shows nothing.
    pub(crate) fn hide(&self) {
        self.show(&ClusterCounts::default());
    }

    fn labels(&self, op: &OpId, group: &str) -> OpGroupLabels {
        OpGroupLabels {
            op: op.to_string(),
            group: self.group_label.then(|| group.to_owned()),
        }
    }

    /// The series as `OpenMetrics`, without the end marker the whole document ends with.
    pub(crate) fn render_openmetrics_into(&self, exposition: &mut String) -> fmt::Result {
        let _whole_reading = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        text::encode_registry(exposition, &self.registry)
    }

    pub(crate) fn render_into(&self, exposition: &mut String) -> fmt::Result {
        let _whole_reading = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        prometheus_text::encode(exposition, &self.registry)
    }
}

/// Makes `family` show exactly `next`: a label set it showed that is not in `next` goes, and where several of
/// `next` have one label set (the groups of an op, with the group label off) their counts are summed.
fn replace<Labels>(
    family: &Family<Labels, Gauge>,
    shown: &mut HashSet<Labels>,
    next: impl Iterator<Item = (Labels, u64)>,
) where
    Labels: Clone + Hash + Eq + EncodeLabelSet + fmt::Debug + Send + Sync + 'static,
{
    let mut summed: HashMap<Labels, u64> = HashMap::new();
    for (labels, count) in next {
        let total = summed.entry(labels).or_insert(0);
        *total = total.saturating_add(count);
    }
    for gone in shown.iter().filter(|labels| !summed.contains_key(*labels)) {
        family.remove(gone);
    }
    for (labels, count) in &summed {
        family
            .get_or_create(labels)
            .set(i64::try_from(*count).unwrap_or(i64::MAX));
    }
    *shown = summed.into_keys().collect();
}

#[cfg(test)]
#[path = "cluster_gauges_test.rs"]
mod cluster_gauges_test;
