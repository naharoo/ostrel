//! The time of an SDK client or Responder that follows the manual clock of a cluster: the clock its nodes read,
//! as the SDK's [`TimeSource`], with every wait announced in the registry of loops of the process.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use ostrel_backend::Clock;
use ostrel_core::armed_waits::{instance, tally};
use ostrel_sdk::{Moment, Sleep, TimeSource};

use crate::armed_loops::{ENDED, STARTED, wait_tally};
use crate::shared_clock::FileClock;

/// A [`FileClock`] read as the time of an SDK party. A wait is announced as a loop instance named for its timer
/// from the moment it is first polled until it ends or is dropped, so that a scenario orders its move of the
/// clock on the timer being asleep.
#[derive(Debug, Clone)]
pub struct FileTime {
    clock: Arc<FileClock>,
}

impl FileTime {
    pub fn new(clock: Arc<FileClock>) -> Self {
        Self { clock }
    }
}

impl TimeSource for FileTime {
    fn now(&self) -> Moment {
        Moment::after_start(self.clock.elapsed())
    }

    fn wall(&self) -> SystemTime {
        let micros = u64::try_from(self.clock.now().unix_micros()).unwrap_or(0);
        SystemTime::UNIX_EPOCH + Duration::from_micros(micros)
    }

    fn sleep_until(&self, until: Moment, wait: &'static str) -> Sleep {
        let clock = Arc::clone(&self.clock);
        Box::pin(async move {
            tally(&wait_tally(wait, STARTED));
            let announced = instance(&wait);
            match clock.after_start(until.since_start()) {
                Some(at) => announced.announced(clock.sleep_until(at)).await,
                None => announced.announced(std::future::pending()).await,
            }
            tally(&wait_tally(wait, ENDED));
        })
    }
}

#[cfg(test)]
#[path = "file_time_test.rs"]
mod file_time_test;
