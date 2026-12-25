//! One HTTP client for the whole app: pooled connections, the system's own TLS.

use std::io::Read;
use std::sync::OnceLock;
use std::time::Duration;

use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::Agent;

pub const BROWSER: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
(KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36";
pub const APP: &str = "BitChord (https://github.com/bitchord)";

pub type Headers<'a> = &'a [(&'a str, &'a str)];

#[derive(Debug)]
pub enum Error {
    Status(u16),
    Transport(String),
    /// The answer arrived but says no, with words fit for the listener.
    Refused(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Status(401) => write!(f, "Your session has expired. Sign in again."),
            Error::Status(code) => write!(f, "The service answered with an error ({code})."),
            Error::Transport(_) => write!(f, "No connection. Check your internet and try again."),
            Error::Refused(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

fn agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        Agent::config_builder()
            .tls_config(
                TlsConfig::builder()
                    .provider(TlsProvider::NativeTls)
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(8)))
            .timeout_global(Some(Duration::from_secs(20)))
            .max_idle_connections(8)
            .max_idle_connections_per_host(4)
            .max_idle_age(Duration::from_secs(30))
            .build()
            .into()
    })
}

fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len() * 3);
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn with_query(url: &str, query: &[(&str, &str)]) -> String {
    if query.is_empty() {
        return url.to_owned();
    }
    let joined: Vec<String> = query.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect();
    let glue = if url.contains('?') { '&' } else { '?' };
    format!("{url}{glue}{}", joined.join("&"))
}

pub struct Reply {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

/// GET with any status handed back. `limit` caps the bytes read.
pub fn fetch(url: &str, headers: Headers, timeout: Duration, limit: u64) -> Result<Reply> {
    let mut request = agent().get(url).config().timeout_global(Some(timeout)).build();
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = request.call().map_err(|e| Error::Transport(e.to_string()))?;
    read(response, limit)
}

fn read(mut response: ureq::http::Response<ureq::Body>, limit: u64) -> Result<Reply> {
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let mut body = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(limit)
        .read_to_end(&mut body)
        .map_err(|e| Error::Transport(e.to_string()))?;
    Ok(Reply { status, content_type, body })
}

fn accepted(reply: Reply) -> Result<String> {
    if !(200..300).contains(&reply.status) {
        return Err(Error::Status(reply.status));
    }
    Ok(String::from_utf8_lossy(&reply.body).into_owned())
}

const PAGE: u64 = 32 * 1024 * 1024;

pub fn get(url: &str, headers: Headers, timeout: Duration) -> Result<String> {
    accepted(fetch(url, headers, timeout, PAGE)?)
}

pub fn post(url: &str, headers: Headers, body: &str, timeout: Duration) -> Result<String> {
    let mut request = agent()
        .post(url)
        .config()
        .timeout_global(Some(timeout))
        .build()
        .header("Content-Type", "application/json");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = request.send(body).map_err(|e| Error::Transport(e.to_string()))?;
    accepted(read(response, PAGE)?)
}

/// Runs a harmless request again when the connection broke before an answer.
pub fn retry<T>(mut ask: impl FnMut() -> Result<T>) -> Result<T> {
    let mut wait = Duration::from_millis(400);
    for _ in 0..2 {
        match ask() {
            Err(Error::Transport(why)) if !why.contains("timeout") => {
                std::thread::sleep(wait);
                wait *= 2;
            }
            answer => return answer,
        }
    }
    ask()
}

#[cfg(test)]
mod tests {
    #[test]
    fn queries_are_escaped() {
        assert_eq!(
            super::with_query("https://a.b/c?x=1", &[("q", "ă & b"), ("n", "2")]),
            "https://a.b/c?x=1&q=%C4%83%20%26%20b&n=2"
        );
    }
}
