//! HTTP for every connection. Connections take a `&dyn Http`, so tests answer from memory.
use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::time::Duration;

const MAX_BODY: u64 = 40 * 1024 * 1024;

pub enum Body {
    Json(Value),
    Form(Vec<(String, String)>),
    Bytes(String, Vec<u8>),
}

pub struct Req {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Body>,
    /// The address came from a page or a file: refuse ones inside this computer's network.
    pub public_only: bool,
}

impl Req {
    pub fn get(url: impl Into<String>) -> Self {
        Req {
            method: "GET",
            url: url.into(),
            headers: vec![],
            body: None,
            public_only: false,
        }
    }

    pub fn post(url: impl Into<String>, body: Body) -> Self {
        Req {
            method: "POST",
            body: Some(body),
            ..Req::get(url)
        }
    }

    pub fn header(mut self, k: &str, v: impl Into<String>) -> Self {
        self.headers.push((k.into(), v.into()));
        self
    }

    pub fn public(mut self) -> Self {
        self.public_only = true;
        self
    }
}

#[derive(Debug, Clone, Default)]
pub struct Resp {
    pub status: u16,
    /// Lowercase names.
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

/// Why a call to another service did not work.
#[derive(Debug, Clone, PartialEq)]
pub enum Fail {
    /// The key is wrong, ended or lacks a permission.
    Auth,
    /// Asked to wait this many seconds.
    Rate(u64),
    /// No answer. The other side may or may not have done what was asked.
    Network,
    Http(u16),
    /// An answer this version cannot read.
    Bad,
    Gone,
    /// The service's own words, shown as they are.
    Said(String),
}

impl Fail {
    pub fn key(&self) -> &'static str {
        match self {
            Fail::Auth => "error.auth",
            Fail::Rate(_) => "error.rate",
            Fail::Network => "error.network",
            Fail::Http(_) => "error.http",
            Fail::Bad => "error.bad_response",
            Fail::Gone => "error.not_there",
            Fail::Said(_) => "error.said",
        }
    }

    /// The service's words or status, for the line under the message.
    pub fn detail(&self) -> String {
        match self {
            Fail::Said(s) => crate::util::clip(s, 300),
            Fail::Http(n) => n.to_string(),
            _ => String::new(),
        }
    }
}

pub trait Http: Send + Sync {
    /// Any status is an `Ok`; `Err` is only `Fail::Network`.
    fn send(&self, req: Req) -> Result<Resp, Fail>;
}

/// JSON of a 2xx answer, or why it is not one.
pub fn json(r: Resp) -> Result<Value, Fail> {
    match r.status {
        200..=299 if r.body.is_empty() => Ok(Value::Null),
        200..=299 => serde_json::from_slice(&r.body).map_err(|_| Fail::Bad),
        401 | 403 => Err(Fail::Auth),
        404 | 410 => Err(Fail::Gone),
        429 => Err(Fail::Rate(
            r.headers
                .get("retry-after")
                .and_then(|v| v.trim().parse::<f64>().ok())
                .map(|v| v.ceil() as u64)
                .unwrap_or(60)
                .clamp(1, 3600),
        )),
        n => Err(Fail::Http(n)),
    }
}

pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_broadcast()
                || v.is_documentation()
                || v.is_multicast()
                || v.is_unspecified()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1])))
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let s = v.segments();
            !(v.is_loopback()
                || v.is_unspecified()
                || v.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80)
        }
    }
}

fn public_addresses(netloc: &str) -> std::io::Result<Vec<SocketAddr>> {
    let found: Vec<SocketAddr> = netloc
        .to_socket_addrs()?
        .filter(|a| is_public(a.ip()))
        .collect();
    if found.is_empty() {
        return Err(std::io::Error::other("not a public address"));
    }
    Ok(found)
}

pub struct Real;

/// Debug builds send every call to `SHOP_MOCK` instead: `https://a.com/b` becomes `<mock>/a.com/b`.
fn target(url: &str) -> String {
    #[cfg(debug_assertions)]
    if let Ok(mock) = std::env::var("SHOP_MOCK")
        && let Some((_, rest)) = url.split_once("://")
    {
        return format!("{mock}/{rest}");
    }
    url.to_string()
}

impl Http for Real {
    fn send(&self, req: Req) -> Result<Resp, Fail> {
        let url = target(&req.url);
        let mut agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout(Duration::from_secs(45))
            .redirects(5);
        if req.public_only && url == req.url {
            agent = agent.resolver(public_addresses);
        }
        let mut call = agent.build().request(req.method, &url);
        for (k, v) in &req.headers {
            call = call.set(k, v);
        }
        let sent = match req.body {
            None => call.call(),
            Some(Body::Json(v)) => call
                .set("Content-Type", "application/json")
                .send_string(&v.to_string()),
            Some(Body::Form(f)) => {
                let pairs: Vec<(&str, &str)> =
                    f.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                call.send_form(&pairs)
            }
            Some(Body::Bytes(mime, b)) => call.set("Content-Type", &mime).send_bytes(&b),
        };
        let r = match sent {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(ureq::Error::Transport(e)) => {
                eprintln!("http {:?}", e.kind());
                return Err(Fail::Network);
            }
        };
        let status = r.status();
        let headers = r
            .headers_names()
            .into_iter()
            .filter_map(|n| r.header(&n).map(|v| (n.to_lowercase(), v.to_string())))
            .collect();
        let mut body = Vec::new();
        r.into_reader()
            .take(MAX_BODY)
            .read_to_end(&mut body)
            .map_err(|_| Fail::Network)?;
        Ok(Resp {
            status,
            headers,
            body,
        })
    }
}

/// Answers from a function and keeps what was asked.
#[cfg(test)]
pub struct Mock<F: Fn(&Req) -> Resp + Send + Sync> {
    pub answer: F,
    pub asked: std::sync::Mutex<Vec<String>>,
}

#[cfg(test)]
impl<F: Fn(&Req) -> Resp + Send + Sync> Mock<F> {
    pub fn new(answer: F) -> Self {
        Mock {
            answer,
            asked: Default::default(),
        }
    }
}

#[cfg(test)]
impl<F: Fn(&Req) -> Resp + Send + Sync> Http for Mock<F> {
    fn send(&self, req: Req) -> Result<Resp, Fail> {
        self.asked
            .lock()
            .unwrap()
            .push(format!("{} {}", req.method, req.url));
        let r = (self.answer)(&req);
        if r.status == 0 { Err(Fail::Network) } else { Ok(r) }
    }
}

#[cfg(test)]
pub fn ok(v: Value) -> Resp {
    Resp {
        status: 200,
        headers: HashMap::new(),
        body: v.to_string().into_bytes(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_addresses_inside_the_network() {
        for a in ["127.0.0.1", "10.0.0.8", "192.168.1.1", "169.254.169.254", "100.64.0.1", "::1", "fd00::1", "fe80::1", "::ffff:10.0.0.1"] {
            assert!(!is_public(a.parse().unwrap()), "{a}");
        }
        for a in ["8.8.8.8", "2606:4700::1111"] {
            assert!(is_public(a.parse().unwrap()), "{a}");
        }
    }

    #[test]
    fn says_why_an_answer_is_not_usable() {
        let r = |status, retry: Option<&str>| Resp {
            status,
            headers: retry.map(|v| ("retry-after".to_string(), v.to_string())).into_iter().collect(),
            body: b"{}".to_vec(),
        };
        assert_eq!(json(r(401, None)), Err(Fail::Auth));
        assert_eq!(json(r(429, Some("2.4"))), Err(Fail::Rate(3)));
        assert_eq!(json(r(500, None)), Err(Fail::Http(500)));
        assert!(json(r(200, None)).is_ok());
    }
}
