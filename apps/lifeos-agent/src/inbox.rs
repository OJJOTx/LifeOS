use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Bounded dual-lane inbox:
/// - Priority lane for hard session/power/privacy/stop/revoke control boundaries.
/// - Normal lane for high-volume foreground/presence telemetry and regular IPC/HTTP traffic.
///
/// Priority messages are always dequeued ahead of normal telemetry, and any normal-lane
/// overflow atomically raises `gap_recovery_needed` so the core loop invalidates evidence
/// from the last trusted boundary, closes with `CloseReason::Gap`, and re-queries live OS state.
pub struct PrioritizedInbox<T> {
    inner: Arc<InboxInner<T>>,
}

struct InboxInner<T> {
    state: Mutex<QueueState<T>>,
    cvar: Condvar,
    priority_cap: usize,
    normal_cap: usize,
    telemetry_drops: AtomicU64,
    priority_drops: AtomicU64,
    gap_recovery_needed: AtomicBool,
}

struct QueueState<T> {
    priority: VecDeque<T>,
    normal: VecDeque<T>,
    closed: bool,
}

impl<T> Clone for PrioritizedInbox<T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecvOutcome<T> {
    Msg(T),
    GapRecovery,
    Timeout,
    Closed,
}

impl<T> PrioritizedInbox<T> {
    pub fn new(priority_cap: usize, normal_cap: usize) -> Self {
        Self {
            inner: Arc::new(InboxInner {
                state: Mutex::new(QueueState {
                    priority: VecDeque::with_capacity(priority_cap.min(256)),
                    normal: VecDeque::with_capacity(normal_cap.min(1024)),
                    closed: false,
                }),
                cvar: Condvar::new(),
                priority_cap: priority_cap.max(1),
                normal_cap: normal_cap.max(1),
                telemetry_drops: AtomicU64::new(0),
                priority_drops: AtomicU64::new(0),
                gap_recovery_needed: AtomicBool::new(false),
            }),
        }
    }

    pub fn try_send_priority(&self, msg: T) -> bool {
        let Ok(mut g) = self.inner.state.lock() else {
            return false;
        };
        if g.closed || g.priority.len() >= self.inner.priority_cap {
            self.inner.priority_drops.fetch_add(1, Ordering::Relaxed);
            self.inner.gap_recovery_needed.store(true, Ordering::SeqCst);
            self.inner.cvar.notify_one();
            return false;
        }
        g.priority.push_back(msg);
        self.inner.cvar.notify_one();
        true
    }

    pub fn try_send_normal(&self, msg: T, triggers_gap_on_drop: bool) -> bool {
        let Ok(mut g) = self.inner.state.lock() else {
            return false;
        };
        if g.closed || g.normal.len() >= self.inner.normal_cap {
            if triggers_gap_on_drop {
                self.inner.telemetry_drops.fetch_add(1, Ordering::Relaxed);
                self.inner.gap_recovery_needed.store(true, Ordering::SeqCst);
                self.inner.cvar.notify_one();
            }
            return false;
        }
        g.normal.push_back(msg);
        self.inner.cvar.notify_one();
        true
    }

    pub fn recv_timeout(&self, timeout: Duration) -> RecvOutcome<T> {
        let deadline = Instant::now() + timeout;
        let Ok(mut g) = self.inner.state.lock() else {
            return RecvOutcome::Closed;
        };
        loop {
            // 1. Always drain priority boundaries first
            if let Some(msg) = g.priority.pop_front() {
                return RecvOutcome::Msg(msg);
            }
            // 2. If normal telemetry overflowed, surface explicit gap recovery immediately
            if self.inner.gap_recovery_needed.swap(false, Ordering::SeqCst) {
                // Discard stale queued normal messages after overflow so we re-anchor cleanly
                g.normal.clear();
                return RecvOutcome::GapRecovery;
            }
            // 3. Normal lane
            if let Some(msg) = g.normal.pop_front() {
                return RecvOutcome::Msg(msg);
            }
            if g.closed {
                return RecvOutcome::Closed;
            }
            let now = Instant::now();
            if now >= deadline {
                return RecvOutcome::Timeout;
            }
            let wait = deadline.saturating_duration_since(now);
            let Ok((next_g, res)) = self.inner.cvar.wait_timeout(g, wait) else {
                return RecvOutcome::Closed;
            };
            g = next_g;
            if res.timed_out()
                && g.priority.is_empty()
                && g.normal.is_empty()
                && !self.inner.gap_recovery_needed.load(Ordering::SeqCst)
            {
                return RecvOutcome::Timeout;
            }
        }
    }

    pub fn telemetry_drops(&self) -> u64 {
        self.inner.telemetry_drops.load(Ordering::Relaxed)
            + self.inner.priority_drops.load(Ordering::Relaxed)
    }

    #[allow(dead_code)]
    pub fn close(&self) {
        if let Ok(mut g) = self.inner.state.lock() {
            g.closed = true;
            self.inner.cvar.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priority_boundaries_preempt_saturated_telemetry_and_trigger_gap_recovery() {
        let inbox = PrioritizedInbox::<&'static str>::new(8, 2);
        // Saturate normal telemetry lane
        assert!(inbox.try_send_normal("fg-1", true));
        assert!(inbox.try_send_normal("fg-2", true));
        // Third telemetry event overflows -> sets gap_recovery_needed
        assert!(!inbox.try_send_normal("fg-3", true));
        assert_eq!(inbox.telemetry_drops(), 1);

        // Hard boundary (e.g. SessionLocked) MUST still be accepted on priority lane
        assert!(inbox.try_send_priority("lock-boundary"));

        // Priority boundary dequeued BEFORE gap recovery or stale telemetry
        assert_eq!(
            inbox.recv_timeout(Duration::from_millis(50)),
            RecvOutcome::Msg("lock-boundary")
        );
        // Next wakeup signals GapRecovery and flushes stale overflowed telemetry
        assert_eq!(
            inbox.recv_timeout(Duration::from_millis(50)),
            RecvOutcome::GapRecovery
        );
        assert_eq!(
            inbox.recv_timeout(Duration::from_millis(20)),
            RecvOutcome::Timeout
        );
    }
}
