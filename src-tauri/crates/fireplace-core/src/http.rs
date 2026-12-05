//! The thin HTTP seam the Google code talks through, so it can be tested against a fake.

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::time::Duration;

use crate::error::{Error, Result};

#[derive(Debug, Clone, Default)]
pub struct HttpRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// `None` sends no body at all; `Some(vec![])` sends an explicit empty body.
    pub body: Option<Vec<u8>>,
    /// Stream a successful (2xx) response body to this file instead of into memory.
    pub save_to: Option<PathBuf>,
    /// Refuse an in-memory response body larger than this (the general cap still applies).
    pub max_body: Option<u64>,
}

impl HttpRequest {
    pub fn new(method: &'static str, url: impl Into<String>) -> Self {
        HttpRequest { method, url: url.into(), ..Default::default() }
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_string(), value.into()));
        self
    }

    pub fn body(mut self, body: Vec<u8>) -> Self {
        self.body = Some(body);
        self
    }

    /// Cap the size of the response body that will be read into memory.
    pub fn limit(mut self, max_body: u64) -> Self {
        self.max_body = Some(max_body);
        self
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn get_header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

#[derive(Debug, Clone, Default)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn json(&self) -> Result<serde_json::Value> {
        serde_json::from_slice(&self.body).map_err(|_| Error::Remote {
            status: self.status,
            message: "The server sent a response that could not be read.".into(),
        })
    }
}

/// Sends one request. Any HTTP status is a successful call; only failing to get a
/// response at all is an error ([`Error::Network`]).
pub trait HttpClient: Send + Sync {
    fn execute(&self, request: HttpRequest) -> Result<HttpResponse>;
}

/// Responses kept in memory are capped; downloads go to disk and are not.
const MAX_IN_MEMORY_BODY: u64 = 32 * 1024 * 1024;

/// The real client: blocking, TLS through the Windows certificate store.
pub struct UreqClient {
    agent: ureq::Agent,
}

impl UreqClient {
    pub fn new() -> Self {
        // Schannel with the Windows certificate store as the trust anchor.
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let config = ureq::Agent::config_builder()
            .tls_config(tls)
            .https_only(true)
            .http_status_as_error(false)
            // Drive answers chunked uploads with "308 Resume Incomplete", which is not a
            // redirect, so 3xx responses are handed back to the caller untouched.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .timeout_per_read(Some(Duration::from_secs(60)))
            .timeout_per_write(Some(Duration::from_secs(60)))
            .user_agent("Fireplace/0.1")
            .build();
        UreqClient { agent: ureq::Agent::new_with_config(config) }
    }
}

impl Default for UreqClient {
    fn default() -> Self {
        Self::new()
    }
}

fn network_error(e: impl std::fmt::Display) -> Error {
    Error::Network(format!("Could not reach the server ({e}). Check your internet connection."))
}

impl HttpClient for UreqClient {
    fn execute(&self, request: HttpRequest) -> Result<HttpResponse> {
        let mut builder = ureq::http::Request::builder().method(request.method).uri(&request.url);
        for (name, value) in &request.headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        let result = match request.body {
            Some(bytes) => {
                let req = builder.body(bytes).map_err(|e| Error::Other(format!("Bad request: {e}")))?;
                self.agent.run(req)
            }
            None => {
                let req = builder.body(()).map_err(|e| Error::Other(format!("Bad request: {e}")))?;
                self.agent.run(req)
            }
        };
        let mut response = result.map_err(network_error)?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .filter_map(|(n, v)| v.to_str().ok().map(|v| (n.as_str().to_string(), v.to_string())))
            .collect();

        let body = match &request.save_to {
            Some(path) if (200..300).contains(&status) => {
                let mut out = BufWriter::new(File::create(path)?);
                let mut reader = response.body_mut().as_reader();
                io::copy(&mut reader, &mut out).map_err(network_error)?;
                out.flush()?;
                Vec::new()
            }
            _ => {
                let cap = request.max_body.map_or(MAX_IN_MEMORY_BODY, |m| m.min(MAX_IN_MEMORY_BODY));
                match response.body_mut().with_config().limit(cap).read_to_vec() {
                    Ok(body) => body,
                    // Not a connection problem: the server sent more than the caller will accept.
                    Err(ureq::Error::BodyExceedsLimit(_)) => {
                        return Err(Error::Remote { status, message: "The server's response was larger than expected and was discarded.".into() })
                    }
                    Err(e) => return Err(network_error(e)),
                }
            }
        };
        Ok(HttpResponse { status, headers, body })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Talks to Google's real servers without any credentials, to prove the transport:
    /// TLS, headers, bodies, and that error statuses come back as responses.
    /// Needs internet, so it only runs on request: `cargo test -p fireplace-core -- --ignored`.
    #[test]
    #[ignore = "needs internet"]
    fn live_unauthenticated_requests_reach_google() {
        let client = UreqClient::new();

        let about = client.execute(HttpRequest::new("GET", "https://www.googleapis.com/drive/v3/about?fields=user")).unwrap();
        assert!(about.status == 401 || about.status == 403, "status {}", about.status);
        assert!(about.json().unwrap()["error"]["message"].is_string());

        let token = client
            .execute(
                HttpRequest::new("POST", crate::oauth::TOKEN_ENDPOINT)
                    .header("Content-Type", "application/x-www-form-urlencoded")
                    .body(b"grant_type=refresh_token&refresh_token=not-a-token&client_id=not-a-client".to_vec()),
            )
            .unwrap();
        assert!((400..500).contains(&token.status), "status {}", token.status);
        assert!(token.json().unwrap()["error"].is_string(), "{}", String::from_utf8_lossy(&token.body));

        // A failed download must not leave the error body behind as if it were the file.
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("x.zip");
        let mut download = HttpRequest::new("GET", "https://www.googleapis.com/drive/v3/files/nope?alt=media");
        download.save_to = Some(dest.clone());
        let response = client.execute(download).unwrap();
        assert!(response.status >= 400);
        assert!(!dest.exists());

        // Plain http is refused outright.
        assert!(client.execute(HttpRequest::new("GET", "http://www.googleapis.com/drive/v3/about")).is_err());
    }
}
