use lifeos_core::automation::{
    ack_focus_command_on, ack_on, consent_on, ingest_on, pending_for_target_on,
    poll_focus_command_on, set_focus_control_feature_on, state_on,
};
use lifeos_storage::Storage;
use serde_json::json;

#[test]
fn stage_g_target_partition_nonce_binding_backfill_block_and_stop_override() {
    let mut storage = Storage::open_in_memory().unwrap();
    let now_sec = 1_760_000_000i64;
    let now_ms = now_sec * 1000;

    // Enroll a dummy Android device so FK on focus_poll_nonces(peer_id) is satisfied
    let peer_id = uuid::Uuid::new_v4();
    let peer_str = peer_id.hyphenated().to_string();
    let other_peer = uuid::Uuid::new_v4().hyphenated().to_string();
    storage
        .ensure_device(
            peer_id,
            lifeos_contracts::Platform::Android,
            "Redmi Note 10S",
            now_ms,
        )
        .unwrap();

    // Remote focus control MUST default to OFF
    let st0 = state_on(storage.connection()).unwrap();
    assert!(!st0.focus_control_feature_enabled);
    assert!(!st0.consent);

    consent_on(storage.connection_mut()).unwrap();

    // 1. Backfill / replay origin NEVER triggers live focus or notification
    let backfill_ev = json!({
        "id": "ev-backfill-1",
        "type": "focus.start",
        "source": "user",
        "time": now_sec,
        "origin": "backfill",
        "data": { "session": "s-backfill", "duration": 1500 },
    });
    assert_eq!(
        ingest_on(storage.connection_mut(), "user", &backfill_ev, now_sec).unwrap(),
        "historical"
    );
    assert!(
        state_on(storage.connection())
            .unwrap()
            .focus_session
            .is_none()
    );

    // 2. Start live focus session linked to lecture "lec-42"
    let start_ev = json!({
        "id": "ev-start-1",
        "type": "focus.start",
        "source": "user",
        "time": now_sec,
        "origin": "live",
        "data": { "session": "s-live-1", "duration": 1500, "lecture_id": "lec-42" },
    });
    assert_eq!(
        ingest_on(storage.connection_mut(), "user", &start_ev, now_sec).unwrap(),
        "started"
    );
    // Duplicate replay of exact same event returns cached receipt without repeating
    assert_eq!(
        ingest_on(storage.connection_mut(), "user", &start_ev, now_sec).unwrap(),
        "started"
    );

    // 3. Sustained high-confidence off-plan enqueues local_tray notification EVEN while remote focus flag is OFF!
    let offplan_ev = json!({
        "id": "ev-offplan-1",
        "type": "context.off_plan",
        "source": "context",
        "time": now_sec + 40,
        "origin": "live",
        "data": {
            "session": "s-live-1",
            "confidence": "high",
            "sustained_seconds": 40,
            "private": false,
            "conflict": false,
            "quiet": false,
        },
    });
    assert_eq!(
        ingest_on(
            storage.connection_mut(),
            "context",
            &offplan_ev,
            now_sec + 40
        )
        .unwrap(),
        "notified"
    );

    // Target partitioning: local_tray sees ONLY notification.show (does NOT steal phone focus.apply!)
    let tray_cmd = pending_for_target_on(storage.connection_mut(), "local_tray", now_sec + 40)
        .unwrap()
        .expect("local_tray notification pending");
    assert_eq!(tray_cmd.action, "notification.show");
    ack_on(
        storage.connection_mut(),
        &tray_cmd.id,
        "shown",
        now_sec + 41,
    )
    .unwrap();

    // Second local_tray poll returns None even though phone focus.apply is still pending!
    assert!(
        pending_for_target_on(storage.connection_mut(), "local_tray", now_sec + 42)
            .unwrap()
            .is_none()
    );

    // 4. Context clear cancels pending local notification before dispatch
    let offplan_ev2 = json!({
        "id": "ev-offplan-2",
        "type": "context.off_plan",
        "source": "context",
        "time": now_sec + 700,
        "origin": "live",
        "data": {
            "session": "s-live-1",
            "confidence": "high",
            "sustained_seconds": 35,
            "private": false,
            "conflict": false,
            "quiet": false,
        },
    });
    assert_eq!(
        ingest_on(
            storage.connection_mut(),
            "context",
            &offplan_ev2,
            now_sec + 700
        )
        .unwrap(),
        "notified"
    );
    let clear_ev = json!({
        "id": "ev-clear-2",
        "type": "context.cleared",
        "source": "context",
        "time": now_sec + 702,
        "origin": "live",
        "data": { "session": "s-live-1" },
    });
    assert_eq!(
        ingest_on(
            storage.connection_mut(),
            "context",
            &clear_ev,
            now_sec + 702
        )
        .unwrap(),
        "context cleared"
    );
    assert!(
        pending_for_target_on(storage.connection_mut(), "local_tray", now_sec + 703)
            .unwrap()
            .is_none()
    );

    // 5. While remote focus feature flag is OFF, poll_focus_command_on returns None (and consumes nonce)
    let nonce_off = "nonce-disabled-feature-0001";
    let disabled_poll = poll_focus_command_on(
        storage.connection_mut(),
        &peer_str,
        "epoch-1",
        1,
        nonce_off,
        (now_sec + 705) * 1000,
    )
    .unwrap();
    assert!(disabled_poll.is_none());

    // Replaying the same nonce MUST be rejected
    assert!(
        poll_focus_command_on(
            storage.connection_mut(),
            &peer_str,
            "epoch-1",
            1,
            nonce_off,
            (now_sec + 706) * 1000,
        )
        .is_err()
    );

    // Invalid short nonce MUST be rejected
    assert!(
        poll_focus_command_on(
            storage.connection_mut(),
            &peer_str,
            "epoch-1",
            1,
            "short",
            (now_sec + 706) * 1000,
        )
        .is_err()
    );

    // 6. Enable remote focus feature flag (simulating post-safety-gate opt-in)
    set_focus_control_feature_on(storage.connection_mut(), true).unwrap();

    let nonce_1 = "nonce-phone-poll-00000001";
    let cmd1 = poll_focus_command_on(
        storage.connection_mut(),
        &peer_str,
        "epoch-1",
        1,
        nonce_1,
        (now_sec + 710) * 1000,
    )
    .unwrap()
    .expect("bound focus command");
    assert_eq!(cmd1.action, "focus.apply");
    assert_eq!(cmd1.peer_id, peer_str);
    assert_eq!(cmd1.grant_epoch, "epoch-1");
    assert_eq!(cmd1.grant_revision, 1);
    assert_eq!(cmd1.nonce, nonce_1);
    assert!(cmd1.lease_seconds > 0 && cmd1.lease_seconds <= 120);

    // ACK with wrong peer or wrong nonce MUST fail
    assert!(
        ack_focus_command_on(
            storage.connection_mut(),
            &other_peer,
            &cmd1.id,
            nonce_1,
            "applied",
            (now_sec + 711) * 1000,
        )
        .is_err()
    );
    assert!(
        ack_focus_command_on(
            storage.connection_mut(),
            &peer_str,
            &cmd1.id,
            "nonce-wrong-000000000000",
            "applied",
            (now_sec + 711) * 1000,
        )
        .is_err()
    );

    // Exact ACK succeeds
    ack_focus_command_on(
        storage.connection_mut(),
        &peer_str,
        &cmd1.id,
        nonce_1,
        "applied",
        (now_sec + 711) * 1000,
    )
    .unwrap();

    // 7. Subsequent poll with a fresh nonce issues a fresh renewal command ID!
    let nonce_2 = "nonce-phone-poll-00000002";
    let cmd2 = poll_focus_command_on(
        storage.connection_mut(),
        &peer_str,
        "epoch-1",
        1,
        nonce_2,
        (now_sec + 750) * 1000,
    )
    .unwrap()
    .expect("fresh renewal command");
    assert_eq!(cmd2.action, "focus.apply");
    assert_ne!(
        cmd2.id, cmd1.id,
        "renewal must carry a fresh immutable command ID"
    );
    assert_eq!(cmd2.nonce, nonce_2);

    // 8. Verified lecture.ended releases the linked focus session; unverified does not
    let unverified_end = json!({
        "id": "ev-lec-unverified",
        "type": "lecture.ended",
        "source": "student",
        "time": now_sec + 755,
        "origin": "live",
        "data": { "session": "s-live-1", "lecture_id": "lec-42", "verified": false },
    });
    assert_eq!(
        ingest_on(
            storage.connection_mut(),
            "student",
            &unverified_end,
            now_sec + 755
        )
        .unwrap(),
        "observed"
    );
    assert_eq!(
        state_on(storage.connection())
            .unwrap()
            .focus_session
            .as_deref(),
        Some("s-live-1")
    );

    let verified_end = json!({
        "id": "ev-lec-verified",
        "type": "lecture.ended",
        "source": "student",
        "time": now_sec + 760,
        "origin": "live",
        "data": { "session": "s-live-1", "lecture_id": "lec-42", "verified": true },
    });
    assert_eq!(
        ingest_on(
            storage.connection_mut(),
            "student",
            &verified_end,
            now_sec + 760
        )
        .unwrap(),
        "stopped"
    );
    assert!(
        state_on(storage.connection())
            .unwrap()
            .focus_session
            .is_none()
    );

    // Next phone poll prioritizes focus.release!
    let nonce_3 = "nonce-phone-poll-00000003";
    let rel_cmd = poll_focus_command_on(
        storage.connection_mut(),
        &peer_str,
        "epoch-1",
        1,
        nonce_3,
        (now_sec + 761) * 1000,
    )
    .unwrap()
    .expect("release command");
    assert_eq!(rel_cmd.action, "focus.release");
    assert_eq!(rel_cmd.lease_seconds, 0);
}
