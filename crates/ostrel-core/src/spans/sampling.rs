//! Which of the traces a node starts are sampled.

use crate::trace_context::TraceId;

/// The share of the traces a node starts that are sampled: a number from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampleRatio(f64);

#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[error("a sample ratio is a number from 0 to 1, not {ratio}")]
pub struct SampleRatioError {
    ratio: f64,
}

impl TryFrom<f64> for SampleRatio {
    type Error = SampleRatioError;

    fn try_from(ratio: f64) -> Result<Self, Self::Error> {
        if (0.0..=1.0).contains(&ratio) {
            Ok(Self(ratio))
        } else {
            Err(SampleRatioError { ratio })
        }
    }
}

impl SampleRatio {
    /// No trace the node starts is sampled.
    pub const NEVER: Self = Self(0.0);

    /// Whether `trace` is sampled: the first four bytes of the low half of its id, read as a fraction of
    /// 2^32, fall below the ratio. Only the id decides, so every node that starts or joins the trace agrees.
    pub fn samples(self, trace: TraceId) -> bool {
        let [.., a, b, c, d, _, _, _, _] = *trace.as_bytes();
        let fraction = f64::from(u32::from_be_bytes([a, b, c, d])) / 4_294_967_296.0;
        fraction < self.0
    }
}

#[cfg(test)]
#[path = "sampling_test.rs"]
mod sampling_test;
