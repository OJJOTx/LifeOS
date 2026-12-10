use std::time::{Instant, SystemTime, UNIX_EPOCH};

use lifeos_contracts::{
    Batch, ClockBasis, CloseReason, Coverage, IngestError, MAX_BATCH_ITEMS, PROTOCOL_VERSION,
    PayloadMap, Span, StreamKind,
};
use lifeos_storage::Storage;
use uuid::Uuid;

pub mod analytics;
pub mod automation;
pub mod bus;
pub mod context;

pub const CLOCK_JUMP_THRESHOLD_MS: i64 = 2_000;

pub trait Clock: Send + Sync {
    fn now_utc_ms(&self) -> i64;
    fn mono_ms(&self) -> i64;
}

pub struct SystemClock {
    epoch: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            epoch: Instant::now(),
        }
    }

    pub fn from_epoch(epoch: Instant) -> Self {
        Self { epoch }
    }

    pub fn epoch(&self) -> Instant {
        self.epoch
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now_utc_ms(&self) -> i64 {
        let dur = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        dur.as_millis() as i64
    }

    fn mono_ms(&self) -> i64 {
        self.epoch.elapsed().as_millis() as i64
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamState {
    pub coverage: Coverage,
    pub state_key: Option<String>,
    pub subject_key: Option<String>,
    pub payload_version: u32,
    pub payload: PayloadMap,
    pub reason: Option<String>,
}

impl StreamState {
    pub fn observed(state_key: impl Into<String>, subject_key: Option<String>) -> Self {
        Self {
            coverage: Coverage::Observed,
            state_key: Some(state_key.into()),
            subject_key,
            payload_version: 1,
            payload: PayloadMap::new(),
            reason: None,
        }
    }

    pub fn estimated(
        state_key: impl Into<String>,
        subject_key: Option<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            coverage: Coverage::Estimated,
            state_key: Some(state_key.into()),
            subject_key,
            payload_version: 1,
            payload: PayloadMap::new(),
            reason: Some(reason.into()),
        }
    }

    pub fn gap(coverage: Coverage, reason: impl Into<String>) -> Self {
        Self {
            coverage,
            state_key: None,
            subject_key: None,
            payload_version: 1,
            payload: PayloadMap::new(),
            reason: Some(reason.into()),
        }
    }
}

#[derive(Debug, Clone)]
struct OpenGeneration {
    generation_id: Uuid,
    anchor_mono_ms: i64,
    covered_until_offset_ms: i64,
    next_seq: u64,
    pending_cursor_offset_ms: i64,
    current_state: Option<StreamState>,
    pending_spans: Vec<Span>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointResult {
    NoOp,
    Committed { offset_ms: i64 },
    Failed,
}

pub struct StreamRecorder {
    pub stream_id: i64,
    pub stream_key: String,
    pub kind: StreamKind,
    boot_key: String,
    session_key: String,
    open_gen: Option<OpenGeneration>,
    pending_gap_reopen: bool,
    pub ingest_failures: u64,
    pub last_commit_utc_ms: Option<i64>,
    pub last_observed_utc_ms: Option<i64>,
    pub last_observed_mono_ms: Option<i64>,
}

impl StreamRecorder {
    pub fn new(
        stream_id: i64,
        stream_key: impl Into<String>,
        kind: StreamKind,
        boot_key: impl Into<String>,
        session_key: impl Into<String>,
    ) -> Self {
        Self {
            stream_id,
            stream_key: stream_key.into(),
            kind,
            boot_key: boot_key.into(),
            session_key: session_key.into(),
            open_gen: None,
            pending_gap_reopen: false,
            ingest_failures: 0,
            last_commit_utc_ms: None,
            last_observed_utc_ms: None,
            last_observed_mono_ms: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open_gen.is_some()
    }

    pub fn open_generation_id(&self) -> Option<Uuid> {
        self.open_gen.as_ref().map(|g| g.generation_id)
    }

    pub fn covered_until_offset_ms(&self) -> Option<i64> {
        self.open_gen.as_ref().map(|g| g.covered_until_offset_ms)
    }

    pub fn current_state(&self) -> Option<&StreamState> {
        self.open_gen
            .as_ref()
            .and_then(|g| g.current_state.as_ref())
    }

    pub fn update_session_key(&mut self, session_key: impl Into<String>) {
        self.session_key = session_key.into();
    }

    pub fn open(
        &mut self,
        storage: &mut Storage,
        clock: &dyn Clock,
        initial_state: Option<StreamState>,
    ) -> Result<Uuid, IngestError> {
        self.open_at(storage, clock.mono_ms(), clock.now_utc_ms(), initial_state)
    }

    pub fn open_at(
        &mut self,
        storage: &mut Storage,
        mono_ms: i64,
        utc_ms: i64,
        initial_state: Option<StreamState>,
    ) -> Result<Uuid, IngestError> {
        if let Some(ref g) = self.open_gen {
            return Ok(g.generation_id);
        }
        let gen_id = storage.open_generation(
            self.stream_id,
            &self.boot_key,
            &self.session_key,
            ClockBasis::Monotonic,
            utc_ms,
        )?;
        self.open_gen = Some(OpenGeneration {
            generation_id: gen_id,
            anchor_mono_ms: mono_ms,
            covered_until_offset_ms: 0,
            next_seq: 1,
            pending_cursor_offset_ms: 0,
            current_state: initial_state,
            pending_spans: Vec::new(),
        });
        self.pending_gap_reopen = false;
        self.last_observed_utc_ms = Some(utc_ms);
        self.last_observed_mono_ms = Some(mono_ms);
        Ok(gen_id)
    }

    pub fn set_state(
        &mut self,
        storage: &mut Storage,
        clock: &dyn Clock,
        new_state: StreamState,
    ) -> CheckpointResult {
        self.set_state_at(storage, clock.mono_ms(), clock.now_utc_ms(), new_state)
    }

    pub fn set_state_at(
        &mut self,
        storage: &mut Storage,
        mono_ms: i64,
        utc_ms: i64,
        new_state: StreamState,
    ) -> CheckpointResult {
        if self.pending_gap_reopen {
            self.recover_from_gap(storage, mono_ms, utc_ms, Some(new_state.clone()));
            return CheckpointResult::NoOp;
        }
        let Some(ref mut open) = self.open_gen else {
            return CheckpointResult::NoOp;
        };

        if open.current_state.as_ref() == Some(&new_state) {
            return CheckpointResult::NoOp;
        }

        let now_offset = (mono_ms - open.anchor_mono_ms).max(open.pending_cursor_offset_ms);
        if let Some(old_state) = open.current_state.take()
            && now_offset > open.pending_cursor_offset_ms
        {
            open.pending_spans.push(Span {
                start_offset_ms: open.pending_cursor_offset_ms,
                end_offset_ms: now_offset,
                coverage: old_state.coverage,
                state_key: old_state.state_key,
                subject_key: old_state.subject_key,
                payload_version: old_state.payload_version,
                payload: old_state.payload,
                reason: old_state.reason,
            });
            open.pending_cursor_offset_ms = now_offset;
        }
        open.current_state = Some(new_state);
        self.last_observed_utc_ms = Some(utc_ms);
        self.last_observed_mono_ms = Some(mono_ms);

        self.flush_pending(storage, utc_ms)
    }

    pub fn touch_observed(&mut self, mono_ms: i64, utc_ms: i64) {
        self.last_observed_mono_ms = Some(mono_ms);
        self.last_observed_utc_ms = Some(utc_ms);
    }

    pub fn checkpoint(&mut self, storage: &mut Storage, clock: &dyn Clock) -> CheckpointResult {
        self.checkpoint_at(storage, clock.mono_ms(), clock.now_utc_ms())
    }

    pub fn checkpoint_at(
        &mut self,
        storage: &mut Storage,
        mono_ms: i64,
        utc_ms: i64,
    ) -> CheckpointResult {
        if self.pending_gap_reopen {
            let carry = self.open_gen.as_ref().and_then(|g| g.current_state.clone());
            self.recover_from_gap(storage, mono_ms, utc_ms, carry);
            return CheckpointResult::NoOp;
        }
        let Some(ref mut open) = self.open_gen else {
            return CheckpointResult::NoOp;
        };

        let now_offset = (mono_ms - open.anchor_mono_ms).max(open.pending_cursor_offset_ms);
        if let Some(ref state) = open.current_state
            && now_offset > open.pending_cursor_offset_ms
        {
            open.pending_spans.push(Span {
                start_offset_ms: open.pending_cursor_offset_ms,
                end_offset_ms: now_offset,
                coverage: state.coverage,
                state_key: state.state_key.clone(),
                subject_key: state.subject_key.clone(),
                payload_version: state.payload_version,
                payload: state.payload.clone(),
                reason: state.reason.clone(),
            });
            open.pending_cursor_offset_ms = now_offset;
        }

        self.flush_pending(storage, utc_ms)
    }

    pub fn close(&mut self, storage: &mut Storage, clock: &dyn Clock, reason: CloseReason) {
        self.close_at(storage, clock.mono_ms(), clock.now_utc_ms(), reason);
    }

    /// Close the active generation using the boundary event's occurrence monotonic timestamp
    /// (conservatively clamped so backwards timestamps never fabricate or corrupt intervals).
    pub fn close_at(
        &mut self,
        storage: &mut Storage,
        mono_ms: i64,
        utc_ms: i64,
        reason: CloseReason,
    ) {
        if self.open_gen.is_none() {
            return;
        }
        if !self.pending_gap_reopen && reason != CloseReason::Gap {
            let _ = self.checkpoint_at(storage, mono_ms, utc_ms);
        }
        if let Some(open) = self.open_gen.take() {
            let effective_reason = if self.pending_gap_reopen {
                CloseReason::Gap
            } else {
                reason
            };
            let _ = storage.close_generation(open.generation_id, effective_reason, None);
            self.pending_gap_reopen = false;
        }
    }

    /// Invalidate unsent evidence from the last trusted committed boundary and close with
    /// `CloseReason::Gap` without extending coverage to the current wall/monotonic clock.
    pub fn invalidate_and_close_gap(&mut self, storage: &mut Storage) {
        if let Some(open) = self.open_gen.take() {
            let _ = storage.close_generation(open.generation_id, CloseReason::Gap, None);
            self.pending_gap_reopen = false;
        }
    }

    fn recover_from_gap(
        &mut self,
        storage: &mut Storage,
        mono_ms: i64,
        utc_ms: i64,
        carry_state: Option<StreamState>,
    ) {
        let Some(old) = self.open_gen.as_ref() else {
            self.pending_gap_reopen = false;
            return;
        };
        if storage
            .close_generation(old.generation_id, CloseReason::Gap, None)
            .is_err()
        {
            self.ingest_failures += 1;
            return;
        }
        self.open_gen = None;
        self.pending_gap_reopen = false;
        match storage.open_generation(
            self.stream_id,
            &self.boot_key,
            &self.session_key,
            ClockBasis::Monotonic,
            utc_ms,
        ) {
            Ok(gen_id) => {
                self.open_gen = Some(OpenGeneration {
                    generation_id: gen_id,
                    anchor_mono_ms: mono_ms,
                    covered_until_offset_ms: 0,
                    next_seq: 1,
                    pending_cursor_offset_ms: 0,
                    current_state: carry_state,
                    pending_spans: Vec::new(),
                });
            }
            Err(_) => {
                self.ingest_failures += 1;
            }
        }
    }

    fn flush_pending(&mut self, storage: &mut Storage, utc_ms: i64) -> CheckpointResult {
        let Some(ref mut open) = self.open_gen else {
            return CheckpointResult::NoOp;
        };
        if open.pending_spans.is_empty() {
            return CheckpointResult::NoOp;
        }

        let mut last_committed = open.covered_until_offset_ms;
        let chunks: Vec<Vec<Span>> = open
            .pending_spans
            .chunks(MAX_BATCH_ITEMS)
            .map(|c| c.to_vec())
            .collect();

        for chunk in chunks {
            let batch = Batch {
                protocol_version: PROTOCOL_VERSION,
                generation_id: open.generation_id,
                sequence: open.next_seq,
                batch_id: Uuid::new_v4(),
                spans: chunk,
                markers: Vec::new(),
            };
            match storage.ingest(&batch, utc_ms) {
                Ok(ack) => {
                    open.covered_until_offset_ms = ack.committed_offset_ms;
                    open.next_seq += 1;
                    last_committed = ack.committed_offset_ms;
                    self.last_commit_utc_ms = Some(utc_ms);
                }
                Err(_) => {
                    // Bounded failure policy: drop unsent pending spans and mark for gap close/reopen.
                    open.pending_spans.clear();
                    open.pending_cursor_offset_ms = open.covered_until_offset_ms;
                    self.pending_gap_reopen = true;
                    self.ingest_failures += 1;
                    return CheckpointResult::Failed;
                }
            }
        }

        open.pending_spans.clear();
        CheckpointResult::Committed {
            offset_ms: last_committed,
        }
    }
}

pub struct ClockJumpDetector {
    last_utc_ms: i64,
    last_mono_ms: i64,
}

impl ClockJumpDetector {
    pub fn new(clock: &dyn Clock) -> Self {
        Self {
            last_utc_ms: clock.now_utc_ms(),
            last_mono_ms: clock.mono_ms(),
        }
    }

    pub fn check_jump(&mut self, clock: &dyn Clock) -> Option<i64> {
        let now_utc = clock.now_utc_ms();
        let now_mono = clock.mono_ms();
        let d_utc = now_utc - self.last_utc_ms;
        let d_mono = now_mono - self.last_mono_ms;
        self.last_utc_ms = now_utc;
        self.last_mono_ms = now_mono;
        let drift = d_utc - d_mono;
        if drift.abs() > CLOCK_JUMP_THRESHOLD_MS {
            Some(drift)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, Ordering};

    use lifeos_contracts::Platform;
    use rusqlite::params;

    use super::*;

    struct FakeClock {
        utc: AtomicI64,
        mono: AtomicI64,
    }

    impl FakeClock {
        fn new(utc: i64, mono: i64) -> Self {
            Self {
                utc: AtomicI64::new(utc),
                mono: AtomicI64::new(mono),
            }
        }

        fn advance(&self, ms: i64) {
            self.utc.fetch_add(ms, Ordering::SeqCst);
            self.mono.fetch_add(ms, Ordering::SeqCst);
        }

        fn jump_utc(&self, delta_ms: i64) {
            self.utc.fetch_add(delta_ms, Ordering::SeqCst);
        }
    }

    impl Clock for FakeClock {
        fn now_utc_ms(&self) -> i64 {
            self.utc.load(Ordering::SeqCst)
        }

        fn mono_ms(&self) -> i64 {
            self.mono.load(Ordering::SeqCst)
        }
    }

    fn setup() -> (Storage, i64, Uuid) {
        let mut storage = Storage::open_in_memory().unwrap();
        let dev = Uuid::new_v4();
        storage
            .ensure_device(dev, Platform::Windows, "test-pc", 1_796_889_600_000)
            .unwrap();
        let stream_id = storage
            .ensure_stream(dev, "windows.foreground", StreamKind::Foreground)
            .unwrap();
        (storage, stream_id, dev)
    }

    #[test]
    fn transitions_and_compression() {
        let (mut storage, stream_id, _dev) = setup();
        let clock = FakeClock::new(1_796_889_600_000, 1_000);
        let mut rec = StreamRecorder::new(
            stream_id,
            "windows.foreground",
            StreamKind::Foreground,
            "b1",
            "s1",
        );

        rec.open(
            &mut storage,
            &clock,
            Some(StreamState::observed(
                "focused",
                Some("notepad.exe".to_string()),
            )),
        )
        .unwrap();

        for _ in 0..5 {
            clock.advance(10_000);
            assert!(matches!(
                rec.checkpoint(&mut storage, &clock),
                CheckpointResult::Committed { .. }
            ));
        }

        clock.advance(5_000);
        rec.set_state(
            &mut storage,
            &clock,
            StreamState::observed("focused", Some("code.exe".to_string())),
        );
        clock.advance(10_000);
        rec.close(&mut storage, &clock, CloseReason::Normal);

        let rows = storage
            .timeline(1_796_889_600_000, 1_796_889_700_000, None, 100, None)
            .unwrap()
            .rows;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].subject_key.as_deref(), Some("notepad.exe"));
        assert_eq!(rows[0].end_utc_ms - rows[0].start_utc_ms, 55_000);
        assert_eq!(rows[1].subject_key.as_deref(), Some("code.exe"));
        assert_eq!(rows[1].end_utc_ms - rows[1].start_utc_ms, 10_000);
    }

    #[test]
    fn clock_jump_triggers_generation_rotation() {
        let (mut storage, stream_id, _dev) = setup();
        let clock = FakeClock::new(1_796_889_600_000, 0);
        let mut detector = ClockJumpDetector::new(&clock);
        let mut rec = StreamRecorder::new(
            stream_id,
            "windows.foreground",
            StreamKind::Foreground,
            "b1",
            "s1",
        );
        let g1 = rec
            .open(
                &mut storage,
                &clock,
                Some(StreamState::observed(
                    "focused",
                    Some("notepad.exe".to_string()),
                )),
            )
            .unwrap();

        clock.advance(10_000);
        assert!(detector.check_jump(&clock).is_none());
        rec.checkpoint(&mut storage, &clock);

        clock.advance(1_000);
        clock.jump_utc(60_000);
        assert!(detector.check_jump(&clock).is_some());

        let state = rec.current_state().cloned();
        rec.close(&mut storage, &clock, CloseReason::ClockJump);
        let g2 = rec.open(&mut storage, &clock, state).unwrap();
        assert_ne!(g1, g2);

        clock.advance(5_000);
        rec.close(&mut storage, &clock, CloseReason::Normal);

        let reason: String = storage
            .connection()
            .query_row(
                "SELECT close_reason FROM generations WHERE generation_id = ?1",
                params![g1.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(reason, "clock_jump");
    }

    #[test]
    fn ingest_failure_drops_pending_and_creates_gap_on_recovery() {
        let (mut storage, stream_id, dev) = setup();
        let clock = FakeClock::new(1_796_889_600_000, 0);
        let mut rec = StreamRecorder::new(
            stream_id,
            "windows.foreground",
            StreamKind::Foreground,
            "b1",
            "s1",
        );
        let g1 = rec
            .open(
                &mut storage,
                &clock,
                Some(StreamState::observed(
                    "focused",
                    Some("notepad.exe".to_string()),
                )),
            )
            .unwrap();

        clock.advance(10_000);
        assert!(matches!(
            rec.checkpoint(&mut storage, &clock),
            CheckpointResult::Committed { offset_ms: 10_000 }
        ));

        // Simulate write failure by disabling device
        storage
            .connection()
            .execute(
                "UPDATE devices SET enabled = 0 WHERE device_id = ?1",
                params![dev.to_string()],
            )
            .unwrap();
        clock.advance(10_000);
        assert_eq!(
            rec.checkpoint(&mut storage, &clock),
            CheckpointResult::Failed
        );
        assert_eq!(rec.ingest_failures, 1);

        // Re-enable device and advance 20s; recovery closes g1 with 'gap' and opens g2
        storage
            .connection()
            .execute(
                "UPDATE devices SET enabled = 1 WHERE device_id = ?1",
                params![dev.to_string()],
            )
            .unwrap();
        clock.advance(20_000);
        rec.checkpoint(&mut storage, &clock);
        let g2 = rec.open_generation_id().unwrap();
        assert_ne!(g1, g2);

        let reason: String = storage
            .connection()
            .query_row(
                "SELECT close_reason FROM generations WHERE generation_id = ?1",
                params![g1.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(reason, "gap");

        clock.advance(5_000);
        rec.close(&mut storage, &clock, CloseReason::Normal);
        let rows = storage
            .timeline(1_796_889_600_000, 1_796_889_700_000, None, 100, None)
            .unwrap()
            .rows;
        assert_eq!(rows.len(), 2);
        // g1 covers [0, 10_000); gap [10_000, 40_000) is NOT attributed; g2 covers [40_000, 45_000)
        assert_eq!(rows[0].end_utc_ms - rows[0].start_utc_ms, 10_000);
        assert_eq!(rows[1].start_utc_ms - rows[0].end_utc_ms, 30_000);
        assert_eq!(rows[1].end_utc_ms - rows[1].start_utc_ms, 5_000);
    }

    #[test]
    fn close_at_uses_occurrence_monotonic_time_and_gap_invalidation_fabricates_nothing() {
        let (mut storage, stream_id, _dev) = setup();
        let clock = FakeClock::new(1_796_889_600_000, 1_000);
        let mut rec = StreamRecorder::new(
            stream_id,
            "windows.foreground",
            StreamKind::Foreground,
            "b1",
            "s1",
        );
        let g1 = rec
            .open(
                &mut storage,
                &clock,
                Some(StreamState::observed(
                    "focused",
                    Some("code.exe".to_string()),
                )),
            )
            .unwrap();

        // Suppose lock occurred at mono=6_000 (5s after open), but handler processes it at mono=15_000
        clock.advance(14_000);
        rec.close_at(&mut storage, 6_000, 1_796_889_605_000, CloseReason::Lock);
        assert!(!rec.is_open());

        let rows = storage
            .timeline(1_796_889_600_000, 1_796_889_700_000, None, 100, None)
            .unwrap()
            .rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].end_utc_ms - rows[0].start_utc_ms, 5_000);

        // Open g2 at 15s, commit 3s, then simulate queue overflow 20s later:
        // invalidate_and_close_gap MUST NOT fabricate the 20s unverified interval.
        let g2 = rec
            .open(
                &mut storage,
                &clock,
                Some(StreamState::observed(
                    "focused",
                    Some("code.exe".to_string()),
                )),
            )
            .unwrap();
        assert_ne!(g1, g2);
        clock.advance(3_000);
        rec.checkpoint(&mut storage, &clock);
        clock.advance(20_000);
        rec.invalidate_and_close_gap(&mut storage);
        assert!(!rec.is_open());

        let rows2 = storage
            .timeline(1_796_889_600_000, 1_796_889_700_000, None, 100, None)
            .unwrap()
            .rows;
        assert_eq!(rows2.len(), 2);
        assert_eq!(rows2[1].end_utc_ms - rows2[1].start_utc_ms, 3_000);
    }
}
