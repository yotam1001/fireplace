//! Byte counting for the "bytes moved" measurements (see `docs/bytes.md`). Test-only.
//!
//! [`CountingHttp`] sits in front of any [`HttpClient`] and counts what would cross the
//! network: request line, headers and body going out, status line, headers and body
//! coming back (a body streamed to a file counts by the file's size). Fakes send far
//! fewer headers than real servers and clients do, so a fixed estimate is added per
//! request and per response ([`CLIENT_HEADER_ESTIMATE`], [`SERVER_HEADER_ESTIMATE`]);
//! that keeps "fewer requests" visible in the numbers, as it is on a real connection.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::error::Result;
use crate::http::{HttpClient, HttpRequest, HttpResponse};

/// What a real client adds that the request does not list: Host, User-Agent,
/// Accept-Encoding, Connection, Content-Length.
pub const CLIENT_HEADER_ESTIMATE: u64 = 120;
/// What a real Google or Steam response carries beyond what the fakes send: Date,
/// Server, Cache-Control, Vary, Alt-Svc, X-GUploader-UploadID and the like.
pub const SERVER_HEADER_ESTIMATE: u64 = 500;

/// Per-host totals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HostCount {
    pub requests: u64,
    pub sent: u64,
    pub received: u64,
}

impl HostCount {
    pub fn total(&self) -> u64 {
        self.sent + self.received
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetCounts {
    /// Keyed by host name, e.g. `www.googleapis.com`.
    pub hosts: BTreeMap<String, HostCount>,
}

impl NetCounts {
    pub fn total(&self) -> HostCount {
        self.hosts.values().fold(HostCount::default(), |a, h| HostCount { requests: a.requests + h.requests, sent: a.sent + h.sent, received: a.received + h.received })
    }
}

pub struct CountingHttp {
    inner: Arc<dyn HttpClient>,
    counts: Mutex<NetCounts>,
}

fn header_bytes(headers: &[(String, String)]) -> u64 {
    // "Name: value\r\n"
    headers.iter().map(|(n, v)| (n.len() + v.len() + 4) as u64).sum()
}

impl CountingHttp {
    pub fn new(inner: Arc<dyn HttpClient>) -> Self {
        CountingHttp { inner, counts: Mutex::new(NetCounts::default()) }
    }

    pub fn counts(&self) -> NetCounts {
        self.counts.lock().unwrap().clone()
    }

    pub fn reset(&self) {
        *self.counts.lock().unwrap() = NetCounts::default();
    }
}

impl HttpClient for CountingHttp {
    fn execute(&self, request: HttpRequest) -> Result<HttpResponse> {
        let parsed = url::Url::parse(&request.url).ok();
        let host = parsed.as_ref().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        let target = parsed.as_ref().map(|u| u[url::Position::BeforePath..].len()).unwrap_or(request.url.len());
        // "GET /path?query HTTP/1.1\r\n" + headers + blank line + body.
        let sent = (request.method.len() + 1 + target + 11) as u64
            + header_bytes(&request.headers)
            + CLIENT_HEADER_ESTIMATE
            + 2
            + request.body.as_ref().map_or(0, |b| b.len() as u64);
        let save_to = request.save_to.clone();
        let result = self.inner.execute(request);
        let received = match &result {
            Ok(response) => {
                let streamed = match &save_to {
                    Some(path) if response.is_success() => std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
                    _ => 0,
                };
                // "HTTP/1.1 200 OK\r\n" + headers + blank line + body.
                17 + header_bytes(&response.headers) + SERVER_HEADER_ESTIMATE + 2 + response.body.len() as u64 + streamed
            }
            Err(_) => 0,
        };
        let mut counts = self.counts.lock().unwrap();
        let entry = counts.hosts.entry(host).or_default();
        entry.requests += 1;
        entry.sent += sent;
        entry.received += received;
        drop(counts);
        result
    }
}

/// Sends Google's hosts to one client and everything else (Steam) to another, so one
/// app can talk to a fake Google and a fake Steam at once.
pub struct Router {
    pub google: Arc<dyn HttpClient>,
    pub other: Arc<dyn HttpClient>,
}

impl HttpClient for Router {
    fn execute(&self, request: HttpRequest) -> Result<HttpResponse> {
        let host = url::Url::parse(&request.url).ok().and_then(|u| u.host_str().map(str::to_ascii_lowercase)).unwrap_or_default();
        if host.ends_with("googleapis.com") || host.ends_with("googleusercontent.com") || host.ends_with("google.com") {
            self.google.execute(request)
        } else {
            self.other.execute(request)
        }
    }
}
