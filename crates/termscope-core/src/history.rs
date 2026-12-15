//! Fixed-capacity ring buffer for recent system samples (dashboard sparklines).

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::model::Snapshot;

/// A compact per-tick summary kept for history charts.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HistorySample {
    pub seq: u64,
    pub taken_at_ms: u64,
    pub cpu_percent: f32,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub process_count: usize,
}

impl HistorySample {
    pub fn from_snapshot(snapshot: &Snapshot) -> Self {
        Self {
            seq: snapshot.seq,
            taken_at_ms: snapshot.taken_at_ms,
            cpu_percent: snapshot.system.cpu_percent,
            mem_used_bytes: snapshot.system.mem_used_bytes,
            mem_total_bytes: snapshot.system.mem_total_bytes,
            process_count: snapshot.system.process_count,
        }
    }
}

/// Bounded FIFO of [`HistorySample`]s. Pushing past capacity drops the oldest.
#[derive(Debug, Clone)]
pub struct HistoryRing {
    buf: VecDeque<HistorySample>,
    capacity: usize,
}

impl HistoryRing {
    /// A capacity of zero is clamped to one so the ring always holds the
    /// latest sample.
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            buf: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    pub fn push(&mut self, sample: HistorySample) {
        if self.buf.len() == self.capacity {
            self.buf.pop_front();
        }
        self.buf.push_back(sample);
    }

    /// Oldest-first iterator, suitable for plotting left to right.
    pub fn iter(&self) -> impl Iterator<Item = &HistorySample> {
        self.buf.iter()
    }

    pub fn to_vec(&self) -> Vec<HistorySample> {
        self.buf.iter().copied().collect()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(seq: u64) -> HistorySample {
        HistorySample {
            seq,
            taken_at_ms: seq * 1000,
            cpu_percent: seq as f32,
            mem_used_bytes: seq,
            mem_total_bytes: 100,
            process_count: 1,
        }
    }

    #[test]
    fn ring_keeps_latest_samples_in_order() {
        let mut ring = HistoryRing::new(3);
        for seq in 1..=5 {
            ring.push(sample(seq));
        }
        assert_eq!(ring.len(), 3);
        assert_eq!(ring.capacity(), 3);
        let seqs: Vec<u64> = ring.iter().map(|s| s.seq).collect();
        assert_eq!(seqs, vec![3, 4, 5]);
        assert_eq!(ring.to_vec(), vec![sample(3), sample(4), sample(5)]);
    }

    #[test]
    fn zero_capacity_is_clamped() {
        let mut ring = HistoryRing::new(0);
        assert_eq!(ring.capacity(), 1);
        ring.push(sample(1));
        ring.push(sample(2));
        assert_eq!(ring.to_vec(), vec![sample(2)]);
    }

    #[test]
    fn empty_ring_is_empty() {
        let ring = HistoryRing::new(10);
        assert!(ring.is_empty());
        assert_eq!(ring.len(), 0);
    }
}
