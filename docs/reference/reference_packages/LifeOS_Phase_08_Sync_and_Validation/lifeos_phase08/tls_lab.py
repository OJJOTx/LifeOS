"""Actual loopback TLS 1.3 mutual authentication lab.
Ephemeral synthetic CA and certificates; never use these fixtures in production.
Reads/writes no personal data, binds only IPv4 loopback, and uses system OpenSSL.
"""
from datetime import datetime, timedelta, timezone
from pathlib import Path
import tempfile, threading, socket, ssl, hashlib
from cryptography import x509
from cryptography.x509.oid import NameOID, ExtendedKeyUsageOID
from cryptography.hazmat.primitives import serialization, hashes
from cryptography.hazmat.primitives.asymmetric import ec

class Lab:
    def __init__(self):
        self.tmp=tempfile.TemporaryDirectory()
        self.path=Path(self.tmp.name)
        self.ca=self.issue("lab-ca",ca=True)
        self.other=self.issue("unknown-ca",ca=True)
        self.server=self.issue("lifeos.test",issuer=self.ca,server=True)
        self.phone=self.issue("paired-phone",issuer=self.ca)
        self.unenrolled=self.issue("not-paired",issuer=self.ca)
        self.foreign=self.issue("foreign",issuer=self.other)
        self.allowed={self.phone[2]}
    def issue(self,label,issuer=None,ca=False,server=False):
        k=ec.generate_private_key(ec.SECP256R1())
        now=datetime.now(timezone.utc)
        name=x509.Name([x509.NameAttribute(NameOID.COMMON_NAME,label)])
        b=x509.CertificateBuilder().subject_name(name).issuer_name(issuer[1].subject if issuer else name).public_key(k.public_key()).serial_number(x509.random_serial_number()).not_valid_before(now-timedelta(minutes=5)).not_valid_after(now+timedelta(hours=1)).add_extension(x509.BasicConstraints(ca=ca,path_length=0 if ca else None),critical=True)
        b=b.add_extension(x509.KeyUsage(digital_signature=True,content_commitment=False,key_encipherment=False,data_encipherment=False,key_agreement=False,key_cert_sign=ca,crl_sign=ca,encipher_only=False,decipher_only=False),critical=True)
        if not ca:
            b=b.add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.SERVER_AUTH if server else ExtendedKeyUsageOID.CLIENT_AUTH]),critical=False)
        if server:b=b.add_extension(x509.SubjectAlternativeName([x509.DNSName(label)]),critical=False)
        cert=b.sign(issuer[0] if issuer else k,hashes.SHA256())
        cpath=self.path/(label+".pem");kpath=self.path/(label+".key")
        cpath.write_bytes(cert.public_bytes(serialization.Encoding.PEM))
        # Ephemeral temporary lab keys, protected by directory and permissions.
        kpath.write_bytes(k.private_bytes(serialization.Encoding.PEM,serialization.PrivateFormat.PKCS8,serialization.NoEncryption()))
        kpath.chmod(0o600)
        return (k,cert,cert.fingerprint(hashes.SHA256()).hex(),str(cpath),str(kpath))
    def request(self,client=None,trust=None,hostname="lifeos.test"):
        server=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        server.minimum_version=ssl.TLSVersion.TLSv1_3
        server.maximum_version=ssl.TLSVersion.TLSv1_3
        server.load_cert_chain(self.server[3],self.server[4])
        server.load_verify_locations(self.ca[3])
        server.verify_mode=ssl.CERT_REQUIRED
        server.num_tickets=0
        client_ctx=ssl.create_default_context(ssl.Purpose.SERVER_AUTH,cafile=(trust or self.ca)[3])
        client_ctx.minimum_version=ssl.TLSVersion.TLSv1_3
        client_ctx.maximum_version=ssl.TLSVersion.TLSv1_3
        if client:client_ctx.load_cert_chain(client[3],client[4])
        result={}
        with socket.socket(socket.AF_INET,socket.SOCK_STREAM) as listener:
            listener.bind(("127.0.0.1",0));listener.listen(1);listener.settimeout(5)
            addr=listener.getsockname()
            def serve():
                try:
                    conn,_=listener.accept()
                    with conn:
                        conn.settimeout(5)
                        with server.wrap_socket(conn,server_side=True) as tls:
                            fp=hashlib.sha256(tls.getpeercert(binary_form=True)).hexdigest()
                            result["server_version"]=tls.version()
                            # A trusted certificate alone is not a current authorization grant.
                            authorized=fp in self.allowed
                            if tls.recv(20)==b"hello":tls.sendall(b"OK" if authorized else b"DENIED")
                except (OSError,ssl.SSLError) as e:result["server_error"]=type(e).__name__
            t=threading.Thread(target=serve);t.start()
            try:
                with socket.create_connection(addr,timeout=5) as conn:
                    with client_ctx.wrap_socket(conn,server_hostname=hostname) as tls:
                        tls.sendall(b"hello");result["reply"]=tls.recv(20).decode()
                        result["client_version"]=tls.version()
            except (OSError,ssl.SSLError) as e:result["client_error"]=type(e).__name__
            finally:t.join(6)
            if t.is_alive():raise RuntimeError("lab thread timeout")
        return result
    def close(self): self.tmp.cleanup()
