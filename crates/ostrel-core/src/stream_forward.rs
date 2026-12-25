//! What a conversation forwards of a stream's channels to its client: the entries the other client wrote, and the
//! credits it granted on what this client sends. The caller's `Invoke` and the Responder's Session both forward
//! this way, each writing the frames it turns the result into.

pub use crate::call_conversation::Cause;
use crate::call_use_cases::{ReadStream, TellCredits};
use crate::stream_reader::{ChannelReader, CreditForwarder, Credits, StreamItem};

/// What one pass over a stream found, to be written to the client in this order: the entries, then the credits.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Passed {
    /// The entries the other client wrote since the last pass, in `seq` order, the end marker last.
    pub entries: Vec<StreamItem>,
    /// What the grant grew by since the client was told.
    pub credits: Option<Credits>,
    /// Whether the pass could not read to the end of what the channel holds: a read failed, or the channel holds a
    /// gap. Entries after that point were not forwarded.
    pub incomplete: bool,
    /// Whether the channel was found with a gap on this pass or an earlier one: the stream cannot be told whole,
    /// and the call ends `STREAM_INTERRUPTED` with the detail code `SEQ_GAP`.
    pub gap: bool,
}

/// The reading of the channel a client receives on and the credits of the channel it sends on, kept between
/// passes.
#[derive(Clone)]
pub struct StreamForward {
    /// Reads until the end marker was found or the channel was found with a gap.
    reader: Option<ChannelReader>,
    /// Whether the channel was found with a gap, so that what follows it is never forwarded.
    broken: bool,
    told: Option<CreditForwarder>,
    /// Whether the client closed its channel or the call is over, after which the stream no longer polls for credit.
    credits_closed: bool,
}

impl StreamForward {
    pub fn new(reader: Option<ChannelReader>, told: Option<CreditForwarder>) -> Self {
        Self {
            reader,
            broken: false,
            told,
            credits_closed: false,
        }
    }

    /// Whether the channels are read again at the poll: the other client may still write, or may be granted credit
    /// that no notification is certain to announce.
    pub fn polls(&self) -> bool {
        self.reader.is_some() || (self.told.is_some() && !self.credits_closed)
    }

    /// Reads what the other client wrote, batch after batch while a read filled its batch, and the grant: at a
    /// wake and at every poll, which a stream polls for while the client's channel is open or its reader still
    /// lives; only a grant read that found the channel closed ends the polling for credit. A read the Backend
    /// failed is left to the next wake and the entries read before it are returned.
    pub async fn pass(
        mut self,
        read: ReadStream,
        tell: TellCredits,
        _cause: Cause,
    ) -> (Self, Passed) {
        let mut passed = Passed::default();
        passed.incomplete = !self.read_entries(&read, &mut passed).await;
        passed.gap = self.broken;
        self.read_credits(&tell, &mut passed).await;
        (self, passed)
    }

    /// Whether the reading went as far as the channel holds, which is also true of a stream with no reader.
    async fn read_entries(&mut self, read: &ReadStream, passed: &mut Passed) -> bool {
        if self.broken {
            return false;
        }
        while let Some(reader) = self.reader.take() {
            let (reader, found) = read(reader).await;
            let batch = match found {
                Ok(batch) => batch,
                Err(failed) => {
                    tracing::warn!(reason = %failed, "the entries a client wrote could not be read; the next wake reads them");
                    self.reader = Some(reader);
                    return false;
                }
            };
            let ended = batch
                .entries
                .iter()
                .any(|entry| matches!(entry, StreamItem::End { .. }));
            passed.entries.extend(batch.entries);
            if batch.gap {
                tracing::error!(
                    "a channel holds a gap; nothing past it is forwarded to the client that receives it"
                );
                self.broken = true;
                return false;
            }
            if !ended {
                self.reader = Some(reader);
            }
            if !batch.more {
                return true;
            }
        }
        true
    }

    async fn read_credits(&mut self, tell: &TellCredits, passed: &mut Passed) {
        let Some(forwarder) = self.told.take() else {
            return;
        };
        let (forwarder, told) = tell(forwarder).await;
        self.told = Some(forwarder);
        match told {
            Ok(forward) => {
                self.credits_closed = forward.closed;
                passed.credits = forward.credits;
            }
            Err(failed) => {
                tracing::warn!(reason = %failed, "the credits a client was granted could not be read; the next wake reads them");
            }
        }
    }
}

#[cfg(test)]
#[path = "stream_forward_test.rs"]
mod stream_forward_test;
