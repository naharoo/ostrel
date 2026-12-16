//! The ids of the spans a node stores on the calls it admits and on the attempts it dispatches, and of the progress
//! reports it receives from its responders.

use std::num::NonZeroU64;

use ostrel_backend::types::{ReportId, SpanId};

use crate::trace_context::TraceId;

/// Which span ids a node gives: a draw answering a number below the bound it is given. A number at or above the
/// bound wraps, so no draw leaves the ids, and an id is the number plus one, so none is zero.
#[derive(Clone, Copy)]
pub struct SpanIdDraw<'a> {
    pub below: &'a (dyn Fn(NonZeroU64) -> u64 + Sync),
}

impl SpanIdDraw<'static> {
    /// Every id is as likely as any other.
    pub const RANDOM: Self = Self { below: &random };
}

fn random(bound: NonZeroU64) -> u64 {
    rand::random_range(0..bound.get())
}

impl SpanIdDraw<'_> {
    pub fn draw(&self) -> SpanId {
        SpanId::from_nonzero(self.number())
    }

    /// An id for a progress report, drawn as a span id is.
    pub fn draw_report_id(&self) -> ReportId {
        ReportId::from_nonzero(self.number())
    }

    /// The id of a trace a node starts, drawn as a span id is.
    pub(crate) fn draw_trace_id(&self) -> TraceId {
        TraceId::from_halves(self.number(), self.number().get())
    }

    fn number(&self) -> NonZeroU64 {
        let bound = NonZeroU64::MAX;
        let number = (self.below)(bound) % bound;
        NonZeroU64::MIN.saturating_add(number)
    }
}

#[cfg(test)]
#[path = "span_id_draw_test.rs"]
mod span_id_draw_test;
