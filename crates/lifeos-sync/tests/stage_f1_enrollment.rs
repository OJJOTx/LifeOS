use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};

use lifeos_storage::Storage;
use lifeos_sync::pki::{CertAuthority, generate_client_csr};
use lifeos_sync::protocol::{
    InvitePollStatus, active_peer_registry_on, approve_and_issue_invite_on,
    claim_invite_with_csr_on, create_invite_on, ingest_op_on, poll_invite_status_on, revoke_on,
};
use lifeos_sync::tls::{HttpResponse, MtlsServerHandle, PeerAuth, mtls_http_request};
use rustls_pki_types::CertificateDer;
use serde_json::json;

#[test]
fn real_tls13_enrollment_issues_client_cert_enables_mtls_and_revokes_immediately() {
    let now = 1_760_000_000_000i64;
    let storage = Arc::new(Mutex::new(Storage::open_in_memory().unwrap()));
    let ca = CertAuthority::generate("LifeOS-Test-CA").unwrap();
    let srv_cert = ca
        .issue_server_cert("lifeos.local", &[IpAddr::V4(Ipv4Addr::LOCALHOST)])
        .unwrap();

    // 1. Start dedicated server-authenticated enrollment-only TLS 1.3 listener
    let st_enroll = storage.clone();
    let enroll_srv = MtlsServerHandle::start(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        &ca.ca_cert_der,
        &srv_cert,
        BTreeMap::new(),
        false,
        Arc::new(move |method, path, _peer, body| {
            let mut st = st_enroll.lock().unwrap();
            match (method, path) {
                ("POST", "/v1/pair/claim") => {
                    let v: serde_json::Value = serde_json::from_slice(body).unwrap();
                    let scopes: Vec<String> = v["scopes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|s| s.as_str().unwrap().to_string())
                        .collect();
                    match claim_invite_with_csr_on(
                        st.connection_mut(),
                        v["invite_id"].as_str().unwrap(),
                        v["token"].as_str().unwrap(),
                        v["csr_pem"].as_str().unwrap(),
                        &scopes,
                        now,
                    ) {
                        Ok(Some(claimed)) => HttpResponse::ok_json(
                            serde_json::to_vec(&json!({
                                "claimed": true,
                                "invite_id": claimed.invite_id,
                                "csr_fingerprint": claimed.csr_fingerprint,
                                "poll_secret": claimed.poll_secret,
                            }))
                            .unwrap(),
                        ),
                        _ => HttpResponse::denied("DENIED"),
                    }
                }
                ("POST", "/v1/pair/status") => {
                    let v: serde_json::Value = serde_json::from_slice(body).unwrap();
                    let res = poll_invite_status_on(
                        st.connection_mut(),
                        v["invite_id"].as_str().unwrap(),
                        v["poll_secret"].as_str().unwrap(),
                        v["csr_fingerprint"].as_str().unwrap(),
                        now + 1000,
                    )
                    .unwrap();
                    HttpResponse::ok_json(serde_json::to_vec(&res).unwrap())
                }
                _ => HttpResponse::not_found(),
            }
        }),
    )
    .unwrap();

    // 2. Start dedicated strict mTLS data listener (require_client_cert = true)
    let st_data = storage.clone();
    let data_srv = MtlsServerHandle::start(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        &ca.ca_cert_der,
        &srv_cert,
        BTreeMap::new(),
        true,
        Arc::new(move |method, path, peer, body| {
            let Some(peer_auth) = peer else {
                return HttpResponse::denied("DENIED");
            };
            let mut st = st_data.lock().unwrap();
            match (method, path) {
                ("GET", "/v1/health") => HttpResponse::ok_json(
                    serde_json::to_vec(&json!({
                        "ok": true,
                        "peer": peer_auth.peer_id,
                    }))
                    .unwrap(),
                ),
                ("POST", "/v1/sync/op") => {
                    if !peer_auth.has_scope("usage:write") {
                        return HttpResponse::denied("DENIED");
                    }
                    let op: serde_json::Value = serde_json::from_slice(body).unwrap();
                    match ingest_op_on(st.connection_mut(), &peer_auth.peer_id, &op, now + 2000) {
                        Ok(ack) => HttpResponse::ok_json(serde_json::to_vec(&ack).unwrap()),
                        Err(e) => HttpResponse::bad_request(&e.to_string()),
                    }
                }
                _ => HttpResponse::not_found(),
            }
        }),
    )
    .unwrap();

    // 3. Owner creates a one-time invite
    let invite = create_invite_on(
        storage.lock().unwrap().connection_mut(),
        now,
        Some(&ca.ca_fingerprint),
    )
    .unwrap();
    let token = invite.token.clone().unwrap();

    // 4. Phone generates local keypair + PKCS#10 CSR
    let (csr_pem, _csr_der, csr_fp, client_key_pem) =
        generate_client_csr("redmi-note-10s").unwrap();

    // Wrong logical hostname MUST fail TLS verification
    assert!(
        mtls_http_request(
            enroll_srv.addr(),
            "wrong.local",
            &ca.ca_cert_der,
            None,
            "POST",
            "/v1/pair/claim",
            b"{}",
        )
        .is_err()
    );

    // Enrollment listener MUST NOT serve data endpoints
    let (st_404, tls_ver, _) = mtls_http_request(
        enroll_srv.addr(),
        "lifeos.local",
        &ca.ca_cert_der,
        None,
        "GET",
        "/v1/health",
        b"",
    )
    .unwrap();
    assert_eq!(st_404, 404);
    assert_eq!(tls_ver, "TLSv1.3");

    // 5. Phone submits /v1/pair/claim over TLS 1.3
    let claim_body = serde_json::to_vec(&json!({
        "invite_id": invite.invite_id,
        "token": token,
        "csr_pem": csr_pem,
        "scopes": ["usage:write", "snapshot:read"],
    }))
    .unwrap();
    let (status, ver, resp_bytes) = mtls_http_request(
        enroll_srv.addr(),
        "lifeos.local",
        &ca.ca_cert_der,
        None,
        "POST",
        "/v1/pair/claim",
        &claim_body,
    )
    .unwrap();
    assert_eq!(status, 200);
    assert_eq!(ver, "TLSv1.3");
    let claim_resp: serde_json::Value = serde_json::from_slice(&resp_bytes).unwrap();
    assert_eq!(claim_resp["csr_fingerprint"], csr_fp);
    let poll_secret = claim_resp["poll_secret"].as_str().unwrap().to_string();

    // Replaying /v1/pair/claim with the same invite token MUST fail
    let (replay_status, _, _) = mtls_http_request(
        enroll_srv.addr(),
        "lifeos.local",
        &ca.ca_cert_der,
        None,
        "POST",
        "/v1/pair/claim",
        &claim_body,
    )
    .unwrap();
    assert_eq!(replay_status, 403);

    // Polling before owner approval returns Pending
    let poll_body = serde_json::to_vec(&json!({
        "invite_id": invite.invite_id,
        "poll_secret": poll_secret,
        "csr_fingerprint": csr_fp,
    }))
    .unwrap();
    let (p_status, _, p_bytes) = mtls_http_request(
        enroll_srv.addr(),
        "lifeos.local",
        &ca.ca_cert_der,
        None,
        "POST",
        "/v1/pair/status",
        &poll_body,
    )
    .unwrap();
    assert_eq!(p_status, 200);
    let parsed_pending: InvitePollStatus = serde_json::from_slice(&p_bytes).unwrap();
    assert_eq!(parsed_pending, InvitePollStatus::Pending);

    // Scope escalation (requesting focus:receive when phone did not request it) MUST fail
    assert!(
        approve_and_issue_invite_on(
            storage.lock().unwrap().connection_mut(),
            &ca,
            &invite.invite_id,
            &csr_fp,
            &["usage:write".to_string(), "focus:receive".to_string()],
            "Redmi Note 10S",
            now + 500,
        )
        .is_err()
    );

    // 6. Owner approves exact CSR fingerprint & subset of scopes -> real CA-signed cert issued!
    let issued = approve_and_issue_invite_on(
        storage.lock().unwrap().connection_mut(),
        &ca,
        &invite.invite_id,
        &csr_fp,
        &["usage:write".to_string()],
        "Redmi Note 10S",
        now + 500,
    )
    .unwrap();
    assert_ne!(
        issued.issued_cert_fingerprint, csr_fp,
        "must bind actual issued X.509 cert fingerprint, not CSR fingerprint"
    );

    // Refresh mTLS data server peer registry
    let peers: BTreeMap<String, PeerAuth> =
        active_peer_registry_on(storage.lock().unwrap().connection())
            .unwrap()
            .into_iter()
            .map(|(fp, (peer_id, scopes))| {
                (
                    fp.clone(),
                    PeerAuth {
                        peer_id,
                        scopes,
                        fingerprint: fp,
                    },
                )
            })
            .collect();
    data_srv.set_peers(peers);

    // 7. Phone polls /v1/pair/status and receives signed client certificate ONCE
    let (a_status, _, a_bytes) = mtls_http_request(
        enroll_srv.addr(),
        "lifeos.local",
        &ca.ca_cert_der,
        None,
        "POST",
        "/v1/pair/status",
        &poll_body,
    )
    .unwrap();
    assert_eq!(a_status, 200);
    let approved: InvitePollStatus = serde_json::from_slice(&a_bytes).unwrap();
    let (peer_id, epoch, rev, cert_pem) = match approved {
        InvitePollStatus::Approved {
            peer_id,
            epoch,
            revision,
            client_cert_pem,
            issued_cert_fingerprint,
            ..
        } => {
            assert_eq!(issued_cert_fingerprint, issued.issued_cert_fingerprint);
            (peer_id, epoch, revision, client_cert_pem)
        }
        other => panic!("expected Approved, got {other:?}"),
    };

    // Second poll MUST be rejected (one-time delivery wiped staged cert & secret)
    let (_, _, second_bytes) = mtls_http_request(
        enroll_srv.addr(),
        "lifeos.local",
        &ca.ca_cert_der,
        None,
        "POST",
        "/v1/pair/status",
        &poll_body,
    )
    .unwrap();
    let second_poll: InvitePollStatus = serde_json::from_slice(&second_bytes).unwrap();
    assert!(matches!(second_poll, InvitePollStatus::Rejected { .. }));

    // 8. Phone connects to strict mTLS data listener using its CA-signed cert + local private key
    let mut cert_cur = std::io::Cursor::new(cert_pem.as_bytes());
    let client_cert_der: CertificateDer<'static> = rustls_pemfile::certs(&mut cert_cur)
        .next()
        .unwrap()
        .unwrap();
    let mut key_cur = std::io::Cursor::new(client_key_pem.as_bytes());
    let client_key_der = rustls_pemfile::private_key(&mut key_cur).unwrap().unwrap();

    // Unauthenticated call to mTLS data listener MUST fail handshake
    assert!(
        mtls_http_request(
            data_srv.addr(),
            "lifeos.local",
            &ca.ca_cert_der,
            None,
            "GET",
            "/v1/health",
            b"",
        )
        .is_err()
    );

    // Authenticated mTLS call succeeds!
    let (h_status, h_ver, h_body) = mtls_http_request(
        data_srv.addr(),
        "lifeos.local",
        &ca.ca_cert_der,
        Some((client_cert_der.clone(), client_key_der.clone_key())),
        "GET",
        "/v1/health",
        b"",
    )
    .unwrap();
    assert_eq!(h_status, 200);
    assert_eq!(h_ver, "TLSv1.3");
    let h_json: serde_json::Value = serde_json::from_slice(&h_body).unwrap();
    assert_eq!(h_json["peer"], peer_id);

    // Real mTLS /v1/sync/op open generation succeeds with exact commit ACK
    let gen_id = uuid::Uuid::new_v4().hyphenated().to_string();
    let op_id = uuid::Uuid::new_v4().hyphenated().to_string();
    let open_body = json!({
        "generation_id": gen_id,
        "anchor_utc_ms": now,
        "clock_basis": "monotonic",
        "boot_key": "android-boot-1",
        "session_key": "user-0",
    });
    let sync_op = json!({
        "version": 1,
        "peer": peer_id,
        "epoch": epoch,
        "revision": rev,
        "seq": 1,
        "op_id": op_id,
        "kind": "open",
        "body": open_body,
    });
    let op_digest = lifeos_sync::protocol::digest(&sync_op).unwrap();
    let (op_status, _, op_resp_bytes) = mtls_http_request(
        data_srv.addr(),
        "lifeos.local",
        &ca.ca_cert_der,
        Some((client_cert_der.clone(), client_key_der.clone_key())),
        "POST",
        "/v1/sync/op",
        &serde_json::to_vec(&sync_op).unwrap(),
    )
    .unwrap();
    assert_eq!(op_status, 200);
    let op_ack: serde_json::Value = serde_json::from_slice(&op_resp_bytes).unwrap();
    assert_eq!(op_ack["result"], "opened");
    assert_eq!(op_ack["seq"], 1);
    assert_eq!(op_ack["digest"], op_digest);

    // 9. Owner revokes peer -> immediate fingerprint revocation denies subsequent mTLS requests
    let revoked_fp = revoke_on(
        storage.lock().unwrap().connection_mut(),
        &peer_id,
        false,
        now + 5000,
    )
    .unwrap()
    .unwrap();
    assert_eq!(revoked_fp, issued.issued_cert_fingerprint);
    data_srv.revoke_fingerprint(&revoked_fp);

    let (denied_status, _, _) = mtls_http_request(
        data_srv.addr(),
        "lifeos.local",
        &ca.ca_cert_der,
        Some((client_cert_der, client_key_der)),
        "GET",
        "/v1/health",
        b"",
    )
    .unwrap();
    assert_eq!(denied_status, 403);

    enroll_srv.stop();
    data_srv.stop();
}
