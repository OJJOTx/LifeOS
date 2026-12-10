use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::Duration;

use rustls::server::WebPkiClientVerifier;
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned,
    version::TLS13,
};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, ServerName};

use crate::pki::{IssuedCert, cert_fingerprint_hex, is_allowed_private_bind};
use crate::protocol::MAX_FRAME;

const MAX_CONCURRENT_CONNS: usize = 8;
const SOCKET_TIMEOUT: Duration = Duration::from_secs(5);

#[allow(deprecated)]
fn ring_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerAuth {
    pub peer_id: String,
    pub scopes: Vec<String>,
    pub fingerprint: String,
}

impl PeerAuth {
    pub fn has_scope(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == scope)
    }
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn ok_text(text: &str) -> Self {
        Self {
            status: 200,
            content_type: "text/plain; charset=utf-8",
            body: text.as_bytes().to_vec(),
        }
    }

    pub fn ok_json(bytes: Vec<u8>) -> Self {
        Self {
            status: 200,
            content_type: "application/json",
            body: bytes,
        }
    }

    pub fn denied(msg: &str) -> Self {
        Self {
            status: 403,
            content_type: "text/plain; charset=utf-8",
            body: msg.as_bytes().to_vec(),
        }
    }

    pub fn bad_request(msg: &str) -> Self {
        Self {
            status: 400,
            content_type: "text/plain; charset=utf-8",
            body: msg.as_bytes().to_vec(),
        }
    }

    pub fn not_found() -> Self {
        Self {
            status: 404,
            content_type: "text/plain; charset=utf-8",
            body: b"NOT_FOUND".to_vec(),
        }
    }
}

pub type RequestHandler =
    Arc<dyn Fn(&str, &str, Option<&PeerAuth>, &[u8]) -> HttpResponse + Send + Sync>;

pub struct MtlsServerHandle {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    peers: Arc<RwLock<BTreeMap<String, PeerAuth>>>,
    active_sockets: Arc<Mutex<Vec<(String, TcpStream)>>>,
    thread: Option<JoinHandle<()>>,
}

impl MtlsServerHandle {
    pub fn start(
        bind_addr: SocketAddr,
        ca_cert_der: &[u8],
        server_cert: &IssuedCert,
        initial_peers: BTreeMap<String, PeerAuth>,
        require_client_cert: bool,
        handler: RequestHandler,
    ) -> Result<Self, String> {
        if !is_allowed_private_bind(bind_addr.ip()) {
            return Err(format!(
                "refusing non-private bind address '{}' (must be loopback, RFC1918 LAN, or Tailscale CGNAT)",
                bind_addr.ip()
            ));
        }

        let provider = ring_provider();
        let mut root_store = RootCertStore::empty();
        root_store
            .add(CertificateDer::from(ca_cert_der.to_vec()))
            .map_err(|e| format!("add ca root: {e}"))?;
        let root_arc = Arc::new(root_store);

        let (srv_der, srv_key) = server_cert.as_rustls().map_err(|e| e.to_string())?;
        let mut srv_cfg = if require_client_cert {
            let verifier = WebPkiClientVerifier::builder_with_provider(root_arc, provider.clone())
                .build()
                .map_err(|e| format!("client verifier: {e}"))?;
            ServerConfig::builder_with_provider(provider)
                .with_protocol_versions(&[&TLS13])
                .map_err(|e| format!("tls13 config: {e}"))?
                .with_client_cert_verifier(verifier)
                .with_single_cert(vec![srv_der], srv_key)
                .map_err(|e| format!("server cert: {e}"))?
        } else {
            let verifier = WebPkiClientVerifier::builder_with_provider(root_arc, provider.clone())
                .allow_unauthenticated()
                .build()
                .map_err(|e| format!("optional verifier: {e}"))?;
            ServerConfig::builder_with_provider(provider)
                .with_protocol_versions(&[&TLS13])
                .map_err(|e| format!("tls13 config: {e}"))?
                .with_client_cert_verifier(verifier)
                .with_single_cert(vec![srv_der], srv_key)
                .map_err(|e| format!("server cert: {e}"))?
        };
        srv_cfg.send_tls13_tickets = 0;
        srv_cfg.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
        let tls_config = Arc::new(srv_cfg);

        let listener = TcpListener::bind(bind_addr)
            .map_err(|e| format!("bind mTLS listener on {bind_addr}: {e}"))?;
        let local_addr = listener
            .local_addr()
            .map_err(|e| format!("local_addr: {e}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("set_nonblocking: {e}"))?;

        let stop = Arc::new(AtomicBool::new(false));
        let peers = Arc::new(RwLock::new(initial_peers));
        let active_sockets = Arc::new(Mutex::new(Vec::<(String, TcpStream)>::new()));
        let active_count = Arc::new(AtomicUsize::new(0));

        let stop_c = stop.clone();
        let peers_c = peers.clone();
        let sockets_c = active_sockets.clone();
        let thread = std::thread::Builder::new()
            .name("lifeos-mtls-server".to_string())
            .spawn(move || {
                while !stop_c.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            if active_count.load(Ordering::SeqCst) >= MAX_CONCURRENT_CONNS {
                                let _ = stream.shutdown(Shutdown::Both);
                                continue;
                            }
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(SOCKET_TIMEOUT));
                            let _ = stream.set_write_timeout(Some(SOCKET_TIMEOUT));

                            let tls_cfg = tls_config.clone();
                            let peers_w = peers_c.clone();
                            let sockets_w = sockets_c.clone();
                            let handler_w = handler.clone();
                            let count_w = active_count.clone();
                            count_w.fetch_add(1, Ordering::SeqCst);
                            let _ = std::thread::Builder::new()
                                .name("lifeos-mtls-worker".to_string())
                                .spawn(move || {
                                    serve_conn(stream, tls_cfg, peers_w, sockets_w, handler_w);
                                    count_w.fetch_sub(1, Ordering::SeqCst);
                                });
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        Err(_) => {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                    }
                }
            })
            .map_err(|e| format!("spawn mTLS server: {e}"))?;

        Ok(Self {
            addr: local_addr,
            stop,
            peers,
            active_sockets,
            thread: Some(thread),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn set_peers(&self, next: BTreeMap<String, PeerAuth>) {
        if let Ok(mut guard) = self.peers.write() {
            *guard = next;
        }
    }

    pub fn revoke_fingerprint(&self, fp: &str) {
        if let Ok(mut guard) = self.peers.write() {
            guard.remove(fp);
        }
        if let Ok(mut socks) = self.active_sockets.lock() {
            for (s_fp, sock) in socks.iter() {
                if s_fp == fp {
                    let _ = sock.shutdown(Shutdown::Both);
                }
            }
            socks.retain(|(s_fp, _)| s_fp != fp);
        }
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(mut socks) = self.active_sockets.lock() {
            for (_, sock) in socks.drain(..) {
                let _ = sock.shutdown(Shutdown::Both);
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for MtlsServerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(mut socks) = self.active_sockets.lock() {
            for (_, sock) in socks.drain(..) {
                let _ = sock.shutdown(Shutdown::Both);
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn serve_conn(
    mut tcp: TcpStream,
    tls_cfg: Arc<ServerConfig>,
    peers: Arc<RwLock<BTreeMap<String, PeerAuth>>>,
    active_sockets: Arc<Mutex<Vec<(String, TcpStream)>>>,
    handler: RequestHandler,
) {
    let Ok(mut conn) = ServerConnection::new(tls_cfg) else {
        return;
    };
    while conn.is_handshaking() {
        if conn.complete_io(&mut tcp).is_err() {
            return;
        }
    }
    let peer_fp = conn
        .peer_certificates()
        .and_then(|certs| certs.first())
        .map(|c| cert_fingerprint_hex(c.as_ref()))
        .unwrap_or_default();

    if !peer_fp.is_empty()
        && let Ok(dup) = tcp.try_clone()
        && let Ok(mut guard) = active_sockets.lock()
    {
        guard.push((peer_fp.clone(), dup));
    }

    let mut tls = StreamOwned::new(conn, tcp);
    while let Ok(Some((method, path, body))) = read_http_request(&mut tls) {
        let peer_auth = peers.read().ok().and_then(|map| map.get(&peer_fp).cloned());
        let resp = handler(&method, &path, peer_auth.as_ref(), &body);
        if write_http_response(&mut tls, &resp).is_err() {
            break;
        }
    }

    if let Ok(mut guard) = active_sockets.lock() {
        guard.retain(|(fp, _)| fp != &peer_fp);
    }
}

fn read_http_request<R: Read>(r: &mut R) -> Result<Option<(String, String, Vec<u8>)>, ()> {
    let mut header_buf = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    loop {
        match r.read(&mut byte) {
            Ok(0) => {
                if header_buf.is_empty() {
                    return Ok(None);
                }
                return Err(());
            }
            Ok(_) => {
                header_buf.push(byte[0]);
                if header_buf.len() > 16 * 1024 {
                    return Err(());
                }
                if header_buf.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => return Err(()),
        }
    }

    let header_str = std::str::from_utf8(&header_buf).map_err(|_| ())?;
    let mut lines = header_str.split("\r\n");
    let req_line = lines.next().ok_or(())?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next().ok_or(())?.to_string();
    let path = parts.next().ok_or(())?.to_string();

    let mut content_len: usize = 0;
    for line in lines {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            content_len = v.trim().parse::<usize>().map_err(|_| ())?;
            if content_len > MAX_FRAME {
                return Err(());
            }
        }
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        r.read_exact(&mut body).map_err(|_| ())?;
    }
    Ok(Some((method, path, body)))
}

fn write_http_response<W: Write>(w: &mut W, resp: &HttpResponse) -> std::io::Result<()> {
    let reason = match resp.status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        resp.status,
        reason,
        resp.content_type,
        resp.body.len()
    );
    w.write_all(head.as_bytes())?;
    w.write_all(&resp.body)?;
    w.flush()
}

pub fn mtls_http_request(
    addr: SocketAddr,
    hostname: &str,
    ca_cert_der: &[u8],
    client_cert: Option<(CertificateDer<'static>, PrivateKeyDer<'static>)>,
    method: &str,
    path: &str,
    body: &[u8],
) -> Result<(u16, String, Vec<u8>), String> {
    let provider = ring_provider();
    let mut root_store = RootCertStore::empty();
    root_store
        .add(CertificateDer::from(ca_cert_der.to_vec()))
        .map_err(|e| format!("client root add: {e}"))?;

    let builder = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&TLS13])
        .map_err(|e| format!("client tls13: {e}"))?
        .with_root_certificates(root_store);
    let client_cfg = match client_cert {
        Some((cert, key)) => builder
            .with_client_auth_cert(vec![cert], key)
            .map_err(|e| format!("client auth cert: {e}"))?,
        None => builder.with_no_client_auth(),
    };

    let server_name =
        ServerName::try_from(hostname.to_string()).map_err(|e| format!("server name: {e}"))?;
    let tcp = TcpStream::connect_timeout(&addr, SOCKET_TIMEOUT).map_err(|e| e.to_string())?;
    let _ = tcp.set_read_timeout(Some(SOCKET_TIMEOUT));
    let _ = tcp.set_write_timeout(Some(SOCKET_TIMEOUT));

    let conn =
        ClientConnection::new(Arc::new(client_cfg), server_name).map_err(|e| e.to_string())?;
    let mut tls = StreamOwned::new(conn, tcp);
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {hostname}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    tls.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    if !body.is_empty() {
        tls.write_all(body).map_err(|e| e.to_string())?;
    }
    tls.flush().map_err(|e| e.to_string())?;

    let mut raw_resp = Vec::new();
    let _ = tls.read_to_end(&mut raw_resp);
    let version_str = match tls.conn.protocol_version() {
        Some(rustls::ProtocolVersion::TLSv1_3) => "TLSv1.3",
        Some(rustls::ProtocolVersion::TLSv1_2) => "TLSv1.2",
        _ => "unknown",
    }
    .to_string();

    let Some(split_pos) = raw_resp.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Err("incomplete HTTP response".to_string());
    };
    let head = std::str::from_utf8(&raw_resp[..split_pos]).map_err(|e| e.to_string())?;
    let first_line = head.lines().next().ok_or("empty status line")?;
    let status: u16 = first_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or("invalid status code")?;
    let resp_body = raw_resp[split_pos + 4..].to_vec();
    Ok((status, version_str, resp_body))
}
