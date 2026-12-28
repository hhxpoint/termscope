//! Background sampler thread.
//!
//! A plain OS thread owns the `sysinfo` handles (sampling is blocking work),
//! publishes each [`Snapshot`] through a `tokio::watch` channel and keeps a
//! bounded [`HistoryRing`] for dashboards.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use termscope_core::{HistoryRing, HistorySample, Snapshot};
use termscope_sys::Monitor;
use tokio::sync::watch;

#[derive(Debug, Clone)]
pub struct CollectorConfig {
    /// Time between samples. Clamped to at least 200 ms.
    pub interval: Duration,
    /// Number of samples kept in the history ring.
    pub history_capacity: usize,
}

impl Default for CollectorConfig {
    fn default() -> Self {
        Self {
            interval: Duration::from_millis(1000),
            history_capacity: 900,
        }
    }
}

/// Joinable handle to the sampler thread. Dropping it stops and joins the
/// thread, so a daemon can never leave an orphaned sampler behind.
pub struct CollectorHandle {
    snapshots: watch::Receiver<Option<Arc<Snapshot>>>,
    history: Arc<Mutex<HistoryRing>>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl CollectorHandle {
    /// A fresh receiver that observes every snapshot published from now on.
    pub fn subscribe(&self) -> watch::Receiver<Option<Arc<Snapshot>>> {
        self.snapshots.clone()
    }

    /// The most recent snapshot, if one has been produced yet.
    pub fn latest(&self) -> Option<Arc<Snapshot>> {
        self.snapshots.borrow().as_ref().cloned()
    }

    /// Shared history ring (used by the API to answer `/api/history`).
    pub fn history_store(&self) -> Arc<Mutex<HistoryRing>> {
        Arc::clone(&self.history)
    }

    /// A copy of the recent samples, oldest first.
    pub fn history(&self) -> Vec<HistorySample> {
        self.history
            .lock()
            .map(|ring| ring.to_vec())
            .unwrap_or_default()
    }

    /// Stops the sampler and waits for the thread to exit.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for CollectorHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Starts the sampler thread and returns immediately. The first snapshot is
/// published as soon as the initial warm-up completes (a few hundred ms).
pub fn spawn_collector(config: CollectorConfig) -> std::io::Result<CollectorHandle> {
    let interval = config.interval.max(Duration::from_millis(200));
    let (tx, rx) = watch::channel::<Option<Arc<Snapshot>>>(None);
    let history = Arc::new(Mutex::new(HistoryRing::new(config.history_capacity)));
    let stop = Arc::new(AtomicBool::new(false));

    let history_for_thread = Arc::clone(&history);
    let stop_for_thread = Arc::clone(&stop);
    let join = thread::Builder::new()
        .name("termscope-collector".to_string())
        .spawn(move || {
            let mut monitor = Monitor::new();
            while !stop_for_thread.load(Ordering::SeqCst) {
                let snapshot = Arc::new(monitor.sample());
                if let Ok(mut ring) = history_for_thread.lock() {
                    ring.push(HistorySample::from_snapshot(&snapshot));
                }
                let _ = tx.send_replace(Some(snapshot));
                sleep_interruptible(interval, &stop_for_thread);
            }
            tracing::debug!("collector thread stopped");
        })?;

    Ok(CollectorHandle {
        snapshots: rx,
        history,
        stop,
        join: Some(join),
    })
}

/// Sleeps up to `total`, waking early when `stop` flips: shutdown latency is
/// bounded by the 50 ms slice regardless of the sampling interval.
fn sleep_interruptible(total: Duration, stop: &AtomicBool) {
    let deadline = Instant::now() + total;
    loop {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let now = Instant::now();
        if now >= deadline {
            return;
        }
        thread::sleep((deadline - now).min(Duration::from_millis(50)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn collector_publishes_snapshots_and_history() {
        let collector = spawn_collector(CollectorConfig {
            interval: Duration::from_millis(100),
            history_capacity: 5,
        })
        .expect("spawn collector");

        // Wait for the first snapshot. The initial sample includes the
        // CPU/GPU counter warm-up and a full process refresh, which can take
        // several seconds on a loaded machine or slow CI runner.
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut rx = collector.subscribe();
        let first = loop {
            if let Some(snap) = collector.latest() {
                break snap;
            }
            assert!(Instant::now() < deadline, "timed out waiting for first snapshot");
            thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(first.schema_version, termscope_core::SNAPSHOT_SCHEMA_VERSION);
        assert!(first.system.process_count > 0);

        // A second snapshot should arrive shortly and advance the sequence.
        let second = rx
            .wait_for(|value| matches!(value, Some(snap) if snap.seq > first.seq))
            .await
            .expect("second snapshot");
        let second = second.as_ref().expect("some").clone();
        assert!(second.seq > first.seq);

        let history = collector.history();
        assert!(!history.is_empty());
        assert!(history.len() <= 5);
        assert!(history.windows(2).all(|w| w[0].seq < w[1].seq));

        collector.stop();
    }
}
