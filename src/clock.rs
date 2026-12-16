//! Business timestamps only. Timeouts and elapsed real work still use Instant.
use crate::Result;
use std::time::{SystemTime, UNIX_EPOCH};

pub trait Clock {
    fn now_ms(&self) -> u64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }
}

#[derive(Debug)]
pub struct VirtualClock {
    millis: u64,
}

impl VirtualClock {
    pub fn new(start_ms: u64) -> Self {
        Self { millis: start_ms }
    }

    pub fn advance_to(&mut self, at_ms: u64) -> Result<()> {
        if at_ms < self.millis {
            return Err("虚拟时间不能倒退".into());
        }
        self.millis = at_ms;
        Ok(())
    }

    pub fn advance_by(&mut self, elapsed_ms: u64) -> Result<()> {
        self.advance_to(
            self.millis
                .checked_add(elapsed_ms)
                .ok_or("虚拟时间超出范围")?,
        )
    }
}

impl Clock for VirtualClock {
    fn now_ms(&self) -> u64 {
        self.millis
    }
}
