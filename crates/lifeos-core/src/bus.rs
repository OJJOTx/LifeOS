use std::collections::{HashMap, VecDeque};

use lifeos_contracts::{BusEventDto, BusPollResult, DailySnapshot};
use uuid::Uuid;

pub const SUBSCRIBER_QUEUE_CAPACITY: usize = 64;

pub type BusEvent = BusEventDto;
pub type SubscriberPoll = BusPollResult;

struct SubscriberState {
    queue: VecDeque<BusEvent>,
    resync_required: bool,
}

pub struct EventBus {
    engine_epoch: Uuid,
    snapshot_seq: u64,
    latest_snapshot: Option<DailySnapshot>,
    next_sub_id: u64,
    subscribers: HashMap<u64, SubscriberState>,
}

impl EventBus {
    pub fn new(engine_epoch: Uuid) -> Self {
        Self {
            engine_epoch,
            snapshot_seq: 0,
            latest_snapshot: None,
            next_sub_id: 1,
            subscribers: HashMap::new(),
        }
    }

    pub fn engine_epoch(&self) -> Uuid {
        self.engine_epoch
    }

    pub fn next_snapshot_seq(&mut self) -> u64 {
        self.snapshot_seq += 1;
        self.snapshot_seq
    }

    pub fn latest_snapshot(&self) -> Option<&DailySnapshot> {
        self.latest_snapshot.as_ref()
    }

    pub fn subscribe(&mut self) -> u64 {
        let id = self.next_sub_id;
        self.next_sub_id += 1;
        self.subscribers.insert(
            id,
            SubscriberState {
                queue: VecDeque::with_capacity(SUBSCRIBER_QUEUE_CAPACITY),
                resync_required: true,
            },
        );
        id
    }

    pub fn unsubscribe(&mut self, id: u64) {
        self.subscribers.remove(&id);
    }

    pub fn publish_snapshot(&mut self, snapshot: DailySnapshot) {
        let ev = BusEvent::SnapshotPublished {
            seq: snapshot.snapshot_seq,
            as_of_ms: snapshot.as_of_ms,
        };
        self.latest_snapshot = Some(snapshot);
        self.publish_event(ev);
    }

    pub fn publish_event(&mut self, ev: BusEvent) {
        for sub in self.subscribers.values_mut() {
            if sub.resync_required {
                continue;
            }
            if sub.queue.len() >= SUBSCRIBER_QUEUE_CAPACITY {
                sub.queue.clear();
                sub.resync_required = true;
            } else {
                sub.queue.push_back(ev.clone());
            }
        }
    }

    pub fn poll_subscriber(&mut self, id: u64) -> Option<SubscriberPoll> {
        let sub = self.subscribers.get_mut(&id)?;
        let resync = sub.resync_required;
        sub.resync_required = false;
        let events: Vec<BusEvent> = sub.queue.drain(..).collect();
        Some(SubscriberPoll {
            engine_epoch: self.engine_epoch,
            events,
            resync_required: resync,
            latest_snapshot: if resync {
                self.latest_snapshot.clone()
            } else {
                None
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use lifeos_contracts::{
        SnapshotFocus, SnapshotHealth, SnapshotOutcomes, SnapshotPrivacy, SnapshotScore,
        SnapshotStudy, TaskStatus,
    };

    use super::*;

    fn dummy_snapshot(epoch: Uuid, seq: u64) -> DailySnapshot {
        DailySnapshot {
            schema_version: 1,
            engine_epoch: epoch,
            snapshot_seq: seq,
            local_date: "2026-12-10".to_string(),
            zone: "Africa/Cairo".to_string(),
            as_of_ms: 1_796_889_600_000 + seq as i64 * 1000,
            plan_status: "in_progress".to_string(),
            plan_revision: 1,
            rule_version: 1,
            study: SnapshotStudy {
                aligned_ms: Some(0),
                target_ms: Some(3_600_000),
                coverage: Some(1.0),
                observed_total_ms: Some(0),
            },
            outcomes: SnapshotOutcomes {
                completed: Some(0),
                planned: Some(1),
            },
            focus: SnapshotFocus {
                state: "idle".to_string(),
                phone_actual: "unavailable".to_string(),
                phone_confirmed_fresh: false,
            },
            health: SnapshotHealth {
                desktop: "available".to_string(),
                browser: "unknown".to_string(),
                student_tracker: "unknown".to_string(),
                android: "unavailable".to_string(),
            },
            wallpaper_tasks: vec![],
            score: SnapshotScore {
                status: "in_progress".to_string(),
                value: None,
                lower: None,
                upper: None,
            },
            privacy: SnapshotPrivacy {
                projection: "wallpaper-redacted".to_string(),
                paused: false,
            },
        }
    }

    #[test]
    fn lagging_subscriber_triggers_full_snapshot_resync_and_domain_events_deliver() {
        let epoch = Uuid::new_v4();
        let mut bus = EventBus::new(epoch);
        let sub_id = bus.subscribe();
        let first = bus.poll_subscriber(sub_id).unwrap();
        assert!(first.resync_required);

        // Domain events delivered in order when not lagging
        bus.publish_event(BusEvent::TaskChanged {
            task_id: "task-1".to_string(),
            status: TaskStatus::Done,
            revision: 2,
            utc_ms: 1_000,
        });
        bus.publish_event(BusEvent::LectureEvent {
            lecture_id: "lec-1".to_string(),
            media_id: "med-1".to_string(),
            state: "playing".to_string(),
            utc_ms: 2_000,
        });
        let p = bus.poll_subscriber(sub_id).unwrap();
        assert!(!p.resync_required);
        assert_eq!(p.events.len(), 2);

        // Overflow bounded queue (> 64 events)
        for i in 1..=70 {
            let seq = bus.next_snapshot_seq();
            bus.publish_snapshot(dummy_snapshot(epoch, seq));
            assert_eq!(seq, i);
        }

        let poll = bus.poll_subscriber(sub_id).unwrap();
        assert!(poll.resync_required);
        assert!(poll.events.is_empty());
        let snap = poll
            .latest_snapshot
            .expect("resync returns latest snapshot");
        assert_eq!(snap.snapshot_seq, 70);
    }
}
