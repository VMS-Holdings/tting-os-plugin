//! A line-based connection to a mail server.
use crate::net::Fail;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

const CONNECT: Duration = Duration::from_secs(10);
const WAIT: Duration = Duration::from_secs(30);
const MAX_LINE: u64 = 8 * 1024 * 1024;

enum Stream {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.read(buf),
            Stream::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(s) => s.write(buf),
            Stream::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Stream::Plain(s) => s.flush(),
            Stream::Tls(s) => s.flush(),
        }
    }
}

pub struct Wire {
    stream: BufReader<Stream>,
    host: String,
}

/// `Said("tls")`: the server has no encryption, or its certificate is not one to trust.
pub fn no_tls() -> Fail {
    Fail::Said("tls".into())
}

/// `imap.example.com` or `imap.example.com:993`.
pub fn split(server: &str, port: u16) -> Result<(String, u16), Fail> {
    let bad = || Fail::Said("server".into());
    let s = server.trim();
    let (host, port) = match s.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().map_err(|_| bad())?),
        None => (s, port),
    };
    let fine = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    if host.is_empty() || !host.chars().all(fine) {
        return Err(bad());
    }
    Ok((host.to_lowercase(), port))
}

/// Debug builds talk to a server on this computer without encryption, for tests.
#[cfg(debug_assertions)]
fn plain(host: &str) -> bool {
    host == "127.0.0.1"
}
#[cfg(not(debug_assertions))]
fn plain(_host: &str) -> bool {
    false
}

fn secure(host: &str, mut tcp: TcpStream) -> Result<Stream, Fail> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    // ring already comes with ureq; the provider rustls now prefers would be a second one to build.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| no_tls())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name =
        ServerName::try_from(host.to_string()).map_err(|_| Fail::Said("server".to_string()))?;
    let mut conn = ClientConnection::new(Arc::new(config), name).map_err(|_| no_tls())?;
    while conn.is_handshaking() {
        if let Err(e) = conn.complete_io(&mut tcp) {
            let refused = e.get_ref().is_some_and(|e| e.is::<rustls::Error>());
            return Err(if refused { no_tls() } else { Fail::Network });
        }
    }
    Ok(Stream::Tls(Box::new(StreamOwned::new(conn, tcp))))
}

impl Wire {
    /// `later`: the encryption starts with `upgrade`.
    pub fn open(host: &str, port: u16, later: bool) -> Result<Self, Fail> {
        let tcp = (host, port)
            .to_socket_addrs()
            .map_err(|_| Fail::Network)?
            .take(4)
            .find_map(|a| TcpStream::connect_timeout(&a, CONNECT).ok())
            .ok_or(Fail::Network)?;
        tcp.set_read_timeout(Some(WAIT))
            .and_then(|_| tcp.set_write_timeout(Some(WAIT)))
            .map_err(|_| Fail::Network)?;
        let stream = if later || plain(host) {
            Stream::Plain(tcp)
        } else {
            secure(host, tcp)?
        };
        Ok(Wire {
            stream: BufReader::new(stream),
            host: host.to_string(),
        })
    }

    /// Anyone on the way can still read what goes over it.
    pub fn open_to_all(&self) -> bool {
        matches!(self.stream.get_ref(), Stream::Plain(_)) && !plain(&self.host)
    }

    pub fn upgrade(self) -> Result<Self, Fail> {
        // Words sent ahead of the encryption could be someone else's.
        if !self.stream.buffer().is_empty() {
            return Err(no_tls());
        }
        let Stream::Plain(tcp) = self.stream.into_inner() else {
            return Err(no_tls());
        };
        Ok(Wire {
            stream: BufReader::new(secure(&self.host, tcp)?),
            host: self.host,
        })
    }

    /// One line without its end.
    pub fn line(&mut self) -> Result<Vec<u8>, Fail> {
        let mut out = vec![];
        (&mut self.stream)
            .take(MAX_LINE)
            .read_until(b'\n', &mut out)
            .map_err(|_| Fail::Network)?;
        if out.pop() != Some(b'\n') {
            return Err(Fail::Network);
        }
        if out.last() == Some(&b'\r') {
            out.pop();
        }
        Ok(out)
    }

    pub fn exact(&mut self, n: usize) -> Result<Vec<u8>, Fail> {
        let mut out = vec![0; n];
        self.stream
            .read_exact(&mut out)
            .map_err(|_| Fail::Network)?;
        Ok(out)
    }

    pub fn send(&mut self, bytes: &[u8]) -> Result<(), Fail> {
        let s = self.stream.get_mut();
        s.write_all(bytes)
            .and_then(|_| s.flush())
            .map_err(|_| Fail::Network)
    }
}
