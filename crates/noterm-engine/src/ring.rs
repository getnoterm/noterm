//! Per-service log ring buffer: keeps the most recent N lines for
//! detail-page review

use crate::types::LogLine;
use std::collections::VecDeque;
use std::sync::Mutex;

const DEFAULT_CAPACITY: usize = 5000;

pub struct RingBuffer {
    inner: Mutex<VecDeque<LogLine>>,
    capacity: usize,
}

impl RingBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Mutex::new(VecDeque::with_capacity(capacity)),
            capacity,
        }
    }

    pub fn push(&self, line: LogLine) {
        let mut q = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if q.len() == self.capacity {
            q.pop_front();
        }
        q.push_back(line);
    }

    /// Clears the buffer (paired with file truncation on UI "Clear" or
    /// project deletion)
    pub fn clear(&self) {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// Takes the most recent n lines (oldest → newest)
    pub fn last_n(&self, n: usize) -> Vec<LogLine> {
        let q = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        q.iter().rev().take(n).rev().cloned().collect()
    }
}

impl Default for RingBuffer {
    fn default() -> Self {
        Self::new(DEFAULT_CAPACITY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{LogStream, now_ms};

    fn line(text: &str) -> LogLine {
        LogLine {
            ts_ms: now_ms(),
            seq: 0,
            stream: LogStream::Out,
            text: text.into(),
        }
    }

    #[test]
    fn evicts_oldest_beyond_capacity() {
        let ring = RingBuffer::new(3);
        for i in 0..5 {
            ring.push(line(&format!("line-{i}")));
        }
        let got = ring.last_n(10);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].text, "line-2");
        assert_eq!(got[2].text, "line-4");
    }

    #[test]
    fn last_n_returns_only_newest_n_in_order() {
        let ring = RingBuffer::default();
        for i in 0..10 {
            ring.push(line(&format!("{i}")));
        }
        let got = ring.last_n(2);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].text, "8");
        assert_eq!(got[1].text, "9");
    }
}
