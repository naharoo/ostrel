//! The draws a node takes its randomness from, gathered in one value the composition root builds once and
//! hands to every component that draws.

pub use ostrel_core::retry_decision::BackoffDraw;
pub use ostrel_core::span_id_draw::SpanIdDraw;

/// Where a node's backoff jitter and span ids come from.
#[derive(Clone, Copy)]
pub struct Draws {
    pub backoff: BackoffDraw<'static>,
    pub span_ids: SpanIdDraw<'static>,
}

impl Draws {
    /// Every delay and every id is as likely as any other: what a node that serves draws from.
    pub const RANDOM: Self = Self {
        backoff: BackoffDraw::UNIFORM,
        span_ids: SpanIdDraw::RANDOM,
    };
}
