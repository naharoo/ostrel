use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::task::{Context, Poll};

/// The steps that reached the shards of a rig, each as the span between two readings of one counter, so that a test
/// reads which steps were awaited one after another and which together, whatever the speed of the machine.
#[derive(Debug, Default)]
pub struct StepTape {
    counter: AtomicU64,
    spans: Mutex<Vec<(u64, u64)>>,
}

impl StepTape {
    /// How many steps were taken.
    pub fn steps(&self) -> usize {
        self.spans().len()
    }

    /// The most steps one after another: the longest run in which each step began after the one before it ended.
    pub fn sequential_steps(&self) -> usize {
        let mut spans = self.spans().clone();
        spans.sort_by_key(|(_, ended)| *ended);
        let mut longest: Vec<usize> = Vec::with_capacity(spans.len());
        for (index, (began, _)) in spans.iter().enumerate() {
            let before = spans
                .iter()
                .take(index)
                .zip(&longest)
                .filter(|((_, ended), _)| ended < began)
                .map(|(_, chain)| *chain)
                .max()
                .unwrap_or(0);
            longest.push(before + 1);
        }
        longest.into_iter().max().unwrap_or(0)
    }

    /// Forgets every step taken so far.
    pub fn clear(&self) {
        self.spans().clear();
    }

    /// Runs `step` as one step of the tape: it begins when it is first polled and the others that are polled
    /// before it answers began with it.
    pub(crate) async fn take<T>(&self, step: impl Future<Output = T>) -> T {
        let began = self.counter.fetch_add(1, Ordering::SeqCst);
        YieldOnce::default().await;
        let answer = step.await;
        let ended = self.counter.fetch_add(1, Ordering::SeqCst);
        self.spans().push((began, ended));
        answer
    }

    fn spans(&self) -> std::sync::MutexGuard<'_, Vec<(u64, u64)>> {
        self.spans.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Lets every step polled together begin before any of them ends.
#[derive(Default)]
struct YieldOnce(bool);

impl Future for YieldOnce {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            return Poll::Ready(());
        }
        self.0 = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

#[cfg(test)]
#[path = "step_tape_test.rs"]
mod step_tape_test;
