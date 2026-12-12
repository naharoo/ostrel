//! What a conversation forwards of a stream's channels to its client: the entries the other client wrote, and the
//! credits it granted on what this client sends. The caller's `Invoke` and the Responder's Session both forward
//! this way, each writing the frames it turns the result into.

use ostrel_core::stream_reader::{ChannelReader, CreditForwarder, Credits, StreamItem};

use crate::gateway::use_cases::{ReadStream, TellCredits};

/// Why a stream is forwarded: something told the conversation of activity, or the poll came due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cause {
    Woken,
    Due,
}

impl Cause {
    /// The cause that carries both: a wake and a poll that came due together are one pass, and a pass for a wake
    /// reads the grant too.
    pub(crate) fn merged(self, other: Self) -> Self {
        if self == Self::Woken || other == Self::Woken {
            Self::Woken
        } else {
            Self::Due
        }
    }
}

/// What one pass over a stream found, to be written to the client in this order: the entries, then the credits.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Passed {
    /// The entries the other client wrote since the last pass, in `seq` order, the end marker last.
    pub(crate) entries: Vec<StreamItem>,
    /// What the grant grew by since the client was told.
    pub(crate) credits: Option<Credits>,
    /// Whether the pass could not read to the end of what the channel holds: a read failed, or the channel holds a
    /// gap. Entries after that point were not forwarded.
    pub(crate) incomplete: bool,
}

/// The reading of the channel a client receives on and the credits of the channel it sends on, kept between
/// passes.
#[derive(Clone)]
pub(crate) struct StreamForward {
    /// Reads until the end marker was found or the channel was found with a gap.
    reader: Option<ChannelReader>,
    /// Whether the channel was found with a gap, so that what follows it is never forwarded.
    broken: bool,
    told: Option<CreditForwarder>,
    /// Whether the client has used all the credit it was told, which is when the grant is read at each poll.
    blocked: bool,
}

impl StreamForward {
    pub(crate) fn new(reader: Option<ChannelReader>, told: Option<CreditForwarder>) -> Self {
        Self {
            reader,
            broken: false,
            told,
            blocked: false,
        }
    }

    /// Whether the channels are read again at the poll: the other client may still write, or this client waits
    /// for credit.
    pub(crate) fn polls(&self) -> bool {
        self.reader.is_some() || self.blocked
    }

    /// Reads what the other client wrote, batch after batch while a read filled its batch, and the grant: at a
    /// wake always, at a poll only while the client has used all it was told. A read the Backend failed is left
    /// to the next wake and the entries read before it are returned.
    pub(crate) async fn pass(
        mut self,
        read: ReadStream,
        tell: TellCredits,
        cause: Cause,
    ) -> (Self, Passed) {
        let mut passed = Passed::default();
        passed.incomplete = !self.read_entries(&read, &mut passed).await;
        self.read_credits(&tell, cause, &mut passed).await;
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

    async fn read_credits(&mut self, tell: &TellCredits, cause: Cause, passed: &mut Passed) {
        if cause == Cause::Due && !self.blocked {
            return;
        }
        let Some(forwarder) = self.told.take() else {
            return;
        };
        let (forwarder, told) = tell(forwarder).await;
        self.told = Some(forwarder);
        match told {
            Ok(forward) => {
                self.blocked = forward.blocked;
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
