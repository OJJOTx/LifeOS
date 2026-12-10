use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;

use rcgen::{
    BasicConstraints, Certificate, CertificateParams, CertificateSigningRequestParams, DnType,
    ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose, PKCS_ECDSA_P256_SHA256, SanType,
};
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PkiError(pub String);

impl std::fmt::Display for PkiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PkiError {}

pub type Result<T> = std::result::Result<T, PkiError>;

pub fn cert_fingerprint_hex(der: &[u8]) -> String {
    hex::encode(Sha256::digest(der))
}

/// Validates that an IP address is safe for opt-in LifeOS sync binding:
/// strictly loopback (`127.0.0.0/8`, `::1`), RFC1918 private LAN (`10/8`, `172.16/12`, `192.168/16`),
/// Tailscale CGNAT (`100.64.0.0/10`), or IPv6 ULA (`fc00::/7`).
/// Refuses unspecified (`0.0.0.0`, `::`) and public IPs.
pub fn is_allowed_private_bind(ip: IpAddr) -> bool {
    if ip.is_unspecified() {
        return false;
    }
    if ip.is_loopback() {
        return true;
    }
    match ip {
        IpAddr::V4(v4) => is_private_or_cgnat_v4(v4),
        IpAddr::V6(v6) => is_ula_v6(v6),
    }
}

fn is_private_or_cgnat_v4(v4: Ipv4Addr) -> bool {
    if v4.is_private() {
        return true;
    }
    // Tailscale / CGNAT 100.64.0.0/10
    (u32::from(v4) & 0xFFC0_0000) == 0x6440_0000
}

fn is_ula_v6(v6: Ipv6Addr) -> bool {
    (v6.segments()[0] & 0xFE00) == 0xFC00
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssuedCert {
    pub cert_pem: String,
    pub key_pem: String,
    pub cert_der: Vec<u8>,
    pub fingerprint: String,
}

impl IssuedCert {
    pub fn as_rustls(&self) -> Result<(CertificateDer<'static>, PrivateKeyDer<'static>)> {
        let cert_der = CertificateDer::from(self.cert_der.clone());
        let mut cursor = std::io::Cursor::new(self.key_pem.as_bytes());
        let key_der = rustls_pemfile::private_key(&mut cursor)
            .map_err(|e| PkiError(format!("parse private key pem: {e}")))?
            .ok_or_else(|| PkiError("empty private key pem".to_string()))?;
        Ok((cert_der, key_der))
    }
}

pub struct CertAuthority {
    pub ca_cert_pem: String,
    pub ca_cert_der: Vec<u8>,
    pub ca_fingerprint: String,
    ca_key_pem: String,
    ca_cert: Certificate,
    ca_key: KeyPair,
}

impl CertAuthority {
    pub fn generate(label: &str) -> Result<Self> {
        let ca_key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
            .map_err(|e| PkiError(format!("generate ca key: {e}")))?;
        let mut params = CertificateParams::new(Vec::<String>::new())
            .map_err(|e| PkiError(format!("ca params: {e}")))?;
        params.distinguished_name.push(DnType::CommonName, label);
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![
            KeyUsagePurpose::DigitalSignature,
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::CrlSign,
        ];
        let ca_cert = params
            .self_signed(&ca_key)
            .map_err(|e| PkiError(format!("self sign ca: {e}")))?;
        let ca_cert_der = ca_cert.der().to_vec();
        let ca_fingerprint = cert_fingerprint_hex(&ca_cert_der);
        let ca_cert_pem = ca_cert.pem();
        let ca_key_pem = ca_key.serialize_pem();
        Ok(Self {
            ca_cert_pem,
            ca_cert_der,
            ca_fingerprint,
            ca_key_pem,
            ca_cert,
            ca_key,
        })
    }

    pub fn from_pem(ca_cert_pem: &str, ca_key_pem: &str) -> Result<Self> {
        let ca_key =
            KeyPair::from_pem(ca_key_pem).map_err(|e| PkiError(format!("load ca key: {e}")))?;
        let params = CertificateParams::from_ca_cert_pem(ca_cert_pem)
            .map_err(|e| PkiError(format!("load ca params: {e}")))?;
        let ca_cert = params
            .self_signed(&ca_key)
            .map_err(|e| PkiError(format!("reconstruct ca cert: {e}")))?;
        let mut cur = std::io::Cursor::new(ca_cert_pem.as_bytes());
        let certs: Vec<_> = rustls_pemfile::certs(&mut cur)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| PkiError(format!("parse ca cert pem: {e}")))?;
        let ca_cert_der = certs
            .into_iter()
            .next()
            .ok_or_else(|| PkiError("missing ca cert".to_string()))?
            .to_vec();
        let ca_fingerprint = cert_fingerprint_hex(&ca_cert_der);
        Ok(Self {
            ca_cert_pem: ca_cert_pem.to_string(),
            ca_cert_der,
            ca_fingerprint,
            ca_key_pem: ca_key_pem.to_string(),
            ca_cert,
            ca_key,
        })
    }

    pub fn ca_key_pem(&self) -> &str {
        &self.ca_key_pem
    }

    pub fn issue_server_cert(&self, label: &str, extra_ips: &[IpAddr]) -> Result<IssuedCert> {
        let leaf_key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
            .map_err(|e| PkiError(format!("server key: {e}")))?;
        let mut params = CertificateParams::new(vec![label.to_string()])
            .map_err(|e| PkiError(format!("server params: {e}")))?;
        params.distinguished_name.push(DnType::CommonName, label);
        params.is_ca = IsCa::ExplicitNoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        for &ip in extra_ips {
            params.subject_alt_names.push(SanType::IpAddress(ip));
        }
        let cert = params
            .signed_by(&leaf_key, &self.ca_cert, &self.ca_key)
            .map_err(|e| PkiError(format!("sign server cert: {e}")))?;
        let cert_der = cert.der().to_vec();
        Ok(IssuedCert {
            fingerprint: cert_fingerprint_hex(&cert_der),
            cert_pem: cert.pem(),
            key_pem: leaf_key.serialize_pem(),
            cert_der,
        })
    }

    pub fn issue_client_cert(&self, label: &str) -> Result<IssuedCert> {
        let leaf_key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
            .map_err(|e| PkiError(format!("client key: {e}")))?;
        let mut params = CertificateParams::new(Vec::<String>::new())
            .map_err(|e| PkiError(format!("client params: {e}")))?;
        params.distinguished_name.push(DnType::CommonName, label);
        params.is_ca = IsCa::ExplicitNoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        let cert = params
            .signed_by(&leaf_key, &self.ca_cert, &self.ca_key)
            .map_err(|e| PkiError(format!("sign client cert: {e}")))?;
        let cert_der = cert.der().to_vec();
        Ok(IssuedCert {
            fingerprint: cert_fingerprint_hex(&cert_der),
            cert_pem: cert.pem(),
            key_pem: leaf_key.serialize_pem(),
            cert_der,
        })
    }

    pub fn sign_csr_der(&self, csr_der: &[u8]) -> Result<(Vec<u8>, String, String)> {
        let csr_typed = rustls_pki_types::CertificateSigningRequestDer::from(csr_der);
        let mut csr = CertificateSigningRequestParams::from_der(&csr_typed)
            .map_err(|e| PkiError(format!("invalid csr der: {e}")))?;
        csr.params.is_ca = IsCa::ExplicitNoCa;
        csr.params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        csr.params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        let cert = csr
            .signed_by(&self.ca_cert, &self.ca_key)
            .map_err(|e| PkiError(format!("sign csr: {e}")))?;
        let der = cert.der().to_vec();
        let fp = cert_fingerprint_hex(&der);
        Ok((der, cert.pem(), fp))
    }
}

/// Parses a PKCS#10 CSR PEM, validates its DER structure and proof-of-possession signature
/// via `rcgen::CertificateSigningRequestParams::from_der`, and returns `(csr_der, csr_sha256_hex)`.
pub fn parse_and_verify_csr_pem(csr_pem: &str) -> Result<(Vec<u8>, String)> {
    let mut cur = std::io::Cursor::new(csr_pem.as_bytes());
    let mut csr_der: Option<Vec<u8>> = None;
    while let Some(item) =
        rustls_pemfile::read_one(&mut cur).map_err(|e| PkiError(format!("parse csr pem: {e}")))?
    {
        if let rustls_pemfile::Item::Csr(der) = item {
            csr_der = Some(der.to_vec());
            break;
        }
    }
    let der = csr_der.ok_or_else(|| PkiError("missing CERTIFICATE REQUEST block".to_string()))?;
    if der.is_empty() || der.len() > 16 * 1024 {
        return Err(PkiError("csr der length out of bounds".to_string()));
    }
    let typed = rustls_pki_types::CertificateSigningRequestDer::from(der.as_slice());
    let _ = CertificateSigningRequestParams::from_der(&typed)
        .map_err(|e| PkiError(format!("invalid csr proof-of-possession: {e}")))?;
    let fp = cert_fingerprint_hex(&der);
    Ok((der, fp))
}

/// Generates a fresh ECDSA P-256 keypair and PKCS#10 CSR for client enrollment.
/// Returns `(csr_pem, csr_der, csr_fingerprint_hex, client_private_key_pem)`.
pub fn generate_client_csr(label: &str) -> Result<(String, Vec<u8>, String, String)> {
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
        .map_err(|e| PkiError(format!("client csr key: {e}")))?;
    let mut params = CertificateParams::new(Vec::<String>::new())
        .map_err(|e| PkiError(format!("client csr params: {e}")))?;
    params.distinguished_name.push(DnType::CommonName, label);
    let csr = params
        .serialize_request(&key)
        .map_err(|e| PkiError(format!("serialize csr: {e}")))?;
    let der = csr.der().to_vec();
    let fp = cert_fingerprint_hex(&der);
    let pem = csr.pem().map_err(|e| PkiError(format!("csr pem: {e}")))?;
    Ok((pem, der, fp, key.serialize_pem()))
}

pub fn load_or_create_persistent_pki(
    pki_dir: &Path,
    server_ips: &[IpAddr],
) -> Result<(CertAuthority, IssuedCert)> {
    std::fs::create_dir_all(pki_dir).map_err(|e| PkiError(format!("create pki dir: {e}")))?;
    let ca_cert_path = pki_dir.join("ca.pem");
    let ca_key_path = pki_dir.join("ca.key.dpapi");
    let srv_cert_path = pki_dir.join("server.pem");
    let srv_key_path = pki_dir.join("server.key.dpapi");

    let ca = if ca_cert_path.exists() && ca_key_path.exists() {
        let cert_pem = std::fs::read_to_string(&ca_cert_path)
            .map_err(|e| PkiError(format!("read ca.pem: {e}")))?;
        let enc_key =
            std::fs::read(&ca_key_path).map_err(|e| PkiError(format!("read ca.key.dpapi: {e}")))?;
        let raw_key = unprotect_secret(&enc_key)?;
        let key_pem =
            String::from_utf8(raw_key).map_err(|e| PkiError(format!("decode ca key utf8: {e}")))?;
        CertAuthority::from_pem(&cert_pem, &key_pem)?
    } else {
        let generated = CertAuthority::generate("LifeOS-Local-CA")?;
        std::fs::write(&ca_cert_path, &generated.ca_cert_pem)
            .map_err(|e| PkiError(format!("write ca.pem: {e}")))?;
        let enc = protect_secret(generated.ca_key_pem().as_bytes())?;
        write_restricted(&ca_key_path, &enc)?;
        generated
    };

    // Re-issue or load server cert pinned to current bind IPs.
    let srv = if srv_cert_path.exists() && srv_key_path.exists() && server_ips.is_empty() {
        let cert_pem = std::fs::read_to_string(&srv_cert_path)
            .map_err(|e| PkiError(format!("read server.pem: {e}")))?;
        let enc_key = std::fs::read(&srv_key_path)
            .map_err(|e| PkiError(format!("read server.key.dpapi: {e}")))?;
        let raw_key = unprotect_secret(&enc_key)?;
        let key_pem = String::from_utf8(raw_key)
            .map_err(|e| PkiError(format!("decode server key utf8: {e}")))?;
        let mut cur = std::io::Cursor::new(cert_pem.as_bytes());
        let cert_der = rustls_pemfile::certs(&mut cur)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| PkiError(format!("parse server cert pem: {e}")))?
            .into_iter()
            .next()
            .ok_or_else(|| PkiError("missing server cert".to_string()))?
            .to_vec();
        IssuedCert {
            fingerprint: cert_fingerprint_hex(&cert_der),
            cert_pem,
            key_pem,
            cert_der,
        }
    } else {
        let issued = ca.issue_server_cert("lifeos.local", server_ips)?;
        std::fs::write(&srv_cert_path, &issued.cert_pem)
            .map_err(|e| PkiError(format!("write server.pem: {e}")))?;
        let enc = protect_secret(issued.key_pem.as_bytes())?;
        write_restricted(&srv_key_path, &enc)?;
        issued
    };

    Ok((ca, srv))
}

fn write_restricted(path: &Path, bytes: &[u8]) -> Result<()> {
    std::fs::write(path, bytes).map_err(|e| PkiError(format!("write secret file: {e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| PkiError(format!("chmod secret file: {e}")))?;
    }
    Ok(())
}

#[cfg(windows)]
pub fn protect_secret(plaintext: &[u8]) -> Result<Vec<u8>> {
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    };

    let data_in = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(plaintext.len()).map_err(|_| PkiError("secret too large".into()))?,
        pbData: plaintext.as_ptr() as *mut u8,
    };
    let mut data_out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // SAFETY: valid input blob pointers for duration of synchronous DPAPI call.
    let ok = unsafe {
        CryptProtectData(
            &data_in,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut data_out,
        )
    };
    if ok == 0 {
        return Err(PkiError("CryptProtectData failed".to_string()));
    }
    // SAFETY: data_out.pbData is allocated by DPAPI with length data_out.cbData; freed via LocalFree.
    let out = unsafe {
        let slice = std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize);
        let copy = slice.to_vec();
        LocalFree(data_out.pbData as _);
        copy
    };
    Ok(out)
}

#[cfg(windows)]
pub fn unprotect_secret(ciphertext: &[u8]) -> Result<Vec<u8>> {
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };

    let data_in = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(ciphertext.len()).map_err(|_| PkiError("secret too large".into()))?,
        pbData: ciphertext.as_ptr() as *mut u8,
    };
    let mut data_out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // SAFETY: valid input blob pointers for duration of synchronous DPAPI call.
    let ok = unsafe {
        CryptUnprotectData(
            &data_in,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut data_out,
        )
    };
    if ok == 0 {
        return Err(PkiError("CryptUnprotectData failed".to_string()));
    }
    // SAFETY: data_out.pbData is allocated by DPAPI with length data_out.cbData; freed via LocalFree.
    let out = unsafe {
        let slice = std::slice::from_raw_parts(data_out.pbData, data_out.cbData as usize);
        let copy = slice.to_vec();
        LocalFree(data_out.pbData as _);
        copy
    };
    Ok(out)
}

#[cfg(not(windows))]
pub fn protect_secret(plaintext: &[u8]) -> Result<Vec<u8>> {
    Ok(plaintext.to_vec())
}

#[cfg(not(windows))]
pub fn unprotect_secret(ciphertext: &[u8]) -> Result<Vec<u8>> {
    Ok(ciphertext.to_vec())
}
