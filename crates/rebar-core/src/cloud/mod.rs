/*! the Open Cloud client. one blocking `ureq` agent, shared by the worker
threads of a sync. the key goes in the `x-api-key` header and nowhere else:
not in a URL, not in an error message. */

pub mod assets;
pub mod commerce;
pub mod introspect;

use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const BASE: &str = "https://apis.roblox.com";
const USER_AGENT: &str = concat!("rebar/", env!("CARGO_PKG_VERSION"));
/// tries of one request that Roblox rate limits or that fails on its side.
const TRIES: u32 = 6;

#[derive(Debug, thiserror::Error)]
pub enum CloudError {
    /// Roblox answered with an error status. `message` is the text from its body.
    #[error("Roblox answered {status}: {message}")]
    Status { status: u16, message: String },
    #[error("could not reach Roblox: {0}")]
    Transport(String),
    #[error("Roblox sent a response rebar cannot read: {0}")]
    Response(String),
    #[error("the upload of {path} failed: {message}")]
    Operation { path: String, message: String },
    #[error(
        "the upload of {path} did not finish after {seconds}s; run the sync again to pick it up"
    )]
    Timeout { path: String, seconds: u64 },
}

impl CloudError {
    pub fn status(&self) -> Option<u16> {
        match self {
            CloudError::Status { status, .. } => Some(*status),
            _ => None,
        }
    }
}

pub struct Client {
    key: String,
    base: String,
    agent: ureq::Agent,
    /// the moment a rate limit ends. every worker waits for it, so one 429 slows the whole sync, not one thread.
    paused_until: Mutex<Option<Instant>>,
}

impl Client {
    pub fn new(key: String) -> Client {
        Client::with_base(key, BASE.to_string())
    }

    /// a client for another host, such as a test server.
    pub fn with_base(key: String, base: String) -> Client {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(60))
            .timeout_write(Duration::from_secs(120))
            .max_idle_connections_per_host(16)
            .user_agent(USER_AGENT)
            .build();
        Client {
            key,
            base,
            agent,
            paused_until: Mutex::new(None),
        }
    }

    pub fn get(&self, path: &str) -> Result<Value, CloudError> {
        self.send("GET", path, Body::Empty)
    }

    pub fn post_json(&self, path: &str, body: &Value) -> Result<Value, CloudError> {
        self.send("POST", path, Body::Json(body.to_string()))
    }

    pub fn multipart(
        &self,
        method: &str,
        path: &str,
        form: &Multipart,
    ) -> Result<Value, CloudError> {
        self.send(method, path, Body::Form(form))
    }

    /** sends one request, and again after a 429 or a 5xx, up to [`TRIES`].
    a 429 waits as long as `retry-after` or `x-ratelimit-reset` says, else
    for a doubling backoff. an empty body reads as `null`. */
    fn send(&self, method: &str, path: &str, body: Body) -> Result<Value, CloudError> {
        let url = format!("{}{path}", self.base);
        let mut backoff = Duration::from_secs(1);
        for attempt in 1..=TRIES {
            self.wait_out_pause();
            let request = self.agent.request(method, &url).set("x-api-key", &self.key);
            let result = match &body {
                Body::Empty => request.call(),
                Body::Json(json) => request
                    .set("content-type", "application/json")
                    .send_string(json),
                Body::Form(form) => request
                    .set("content-type", &form.content_type())
                    .send_bytes(&form.body()),
            };
            let error = match result {
                Ok(response) => return read_json(response),
                Err(error) => error,
            };
            match error {
                ureq::Error::Status(status, response)
                    if attempt < TRIES && (status == 429 || status >= 500) =>
                {
                    let wait = retry_wait(&response).unwrap_or(backoff);
                    if status == 429 {
                        self.pause_for(wait);
                    } else {
                        std::thread::sleep(wait);
                    }
                    backoff = (backoff * 2).min(Duration::from_secs(60));
                }
                ureq::Error::Status(status, response) => {
                    let text = response.into_string().unwrap_or_default();
                    return Err(CloudError::Status {
                        status,
                        message: error_message(&text)
                            .unwrap_or_else(|| format!("no message (HTTP {status})")),
                    });
                }
                ureq::Error::Transport(transport)
                    if attempt < TRIES && is_transient(&transport) =>
                {
                    std::thread::sleep(backoff);
                    backoff = (backoff * 2).min(Duration::from_secs(60));
                }
                ureq::Error::Transport(transport) => {
                    // the transport error names the URL, which never holds the key
                    return Err(CloudError::Transport(transport.to_string()));
                }
            }
        }
        unreachable!("the last try returns")
    }

    fn pause_for(&self, wait: Duration) {
        let until = Instant::now() + wait;
        let mut paused = self
            .paused_until
            .lock()
            .expect("the pause lock is never poisoned");
        if paused.is_none_or(|current| current < until) {
            *paused = Some(until);
        }
    }

    fn wait_out_pause(&self) {
        let until = *self
            .paused_until
            .lock()
            .expect("the pause lock is never poisoned");
        if let Some(until) = until {
            let now = Instant::now();
            if until > now {
                std::thread::sleep(until - now);
            }
        }
    }
}

enum Body<'a> {
    Empty,
    Json(String),
    Form(&'a Multipart),
}

fn is_transient(transport: &ureq::Transport) -> bool {
    matches!(
        transport.kind(),
        ureq::ErrorKind::ConnectionFailed | ureq::ErrorKind::Io | ureq::ErrorKind::ProxyConnect
    )
}

fn retry_wait(response: &ureq::Response) -> Option<Duration> {
    ["retry-after", "x-ratelimit-reset"]
        .iter()
        .find_map(|name| {
            response
                .header(name)?
                .split(',')
                .next()?
                .trim()
                .parse::<f64>()
                .ok()
        })
        .map(|seconds| Duration::from_secs_f64(seconds.clamp(0.5, 120.0)))
}

fn read_json(response: ureq::Response) -> Result<Value, CloudError> {
    let text = response
        .into_string()
        .map_err(|error| CloudError::Response(error.to_string()))?;
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&text).map_err(|error| CloudError::Response(error.to_string()))
}

/** the human text of an Open Cloud error body. the APIs answer in several
shapes: the gateway's `{"errors":[{"message"}]}`, v2's `{"code","message"}`,
the commerce APIs' `{"errorCode","errorMessage","hint"}`, and ASP.NET's
`{"title","errors":{field:[...]}}`. */
pub fn error_message(text: &str) -> Option<String> {
    let value: Value = serde_json::from_str(text).ok()?;
    let string = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    };

    if let Some(message) = string("errorMessage") {
        let hint = string("hint")
            .map(|hint| format!(" ({hint})"))
            .unwrap_or_default();
        return Some(format!("{message}{hint}"));
    }
    if let Some(message) = value
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|errors| errors.first())
        .and_then(|first| first.get("message"))
        .and_then(Value::as_str)
    {
        return Some(message.to_string());
    }
    if let Some(fields) = value.get("errors").and_then(Value::as_object) {
        let joined: Vec<String> = fields
            .iter()
            .flat_map(|(field, problems)| {
                problems
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(move |problem| format!("{field}: {problem}"))
            })
            .collect();
        if !joined.is_empty() {
            return Some(joined.join("; "));
        }
    }
    string("message")
        .or_else(|| string("error"))
        .or_else(|| string("title"))
        .map(str::to_string)
}

/// a `multipart/form-data` body. Roblox's upload and commerce APIs take one; `ureq` 2 has no builder.
pub struct Multipart {
    boundary: String,
    body: Vec<u8>,
}

impl Default for Multipart {
    fn default() -> Self {
        Multipart::new()
    }
}

impl Multipart {
    pub fn new() -> Multipart {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos());
        let boundary = format!(
            "rebar-{}",
            &blake3::hash(&nanos.to_le_bytes()).to_hex()[..32]
        );
        Multipart {
            boundary,
            body: Vec::new(),
        }
    }

    pub fn text(mut self, name: &str, value: &str) -> Self {
        self.head(name, None, None);
        self.body.extend_from_slice(value.as_bytes());
        self.body.extend_from_slice(b"\r\n");
        self
    }

    pub fn json(mut self, name: &str, value: &Value) -> Self {
        self.head(name, None, Some("application/json"));
        self.body.extend_from_slice(value.to_string().as_bytes());
        self.body.extend_from_slice(b"\r\n");
        self
    }

    pub fn file(mut self, name: &str, filename: &str, mime: &str, bytes: &[u8]) -> Self {
        self.head(name, Some(filename), Some(mime));
        self.body.extend_from_slice(bytes);
        self.body.extend_from_slice(b"\r\n");
        self
    }

    fn head(&mut self, name: &str, filename: Option<&str>, mime: Option<&str>) {
        let quote = |text: &str| text.replace(['"', '\r', '\n'], "_");
        let mut head = format!(
            "--{}\r\nContent-Disposition: form-data; name=\"{}\"",
            self.boundary,
            quote(name)
        );
        if let Some(filename) = filename {
            head.push_str(&format!("; filename=\"{}\"", quote(filename)));
        }
        head.push_str("\r\n");
        if let Some(mime) = mime {
            head.push_str(&format!("Content-Type: {mime}\r\n"));
        }
        head.push_str("\r\n");
        self.body.extend_from_slice(head.as_bytes());
    }

    pub fn content_type(&self) -> String {
        format!("multipart/form-data; boundary={}", self.boundary)
    }

    pub fn body(&self) -> Vec<u8> {
        let mut body = self.body.clone();
        body.extend_from_slice(format!("--{}--\r\n", self.boundary).as_bytes());
        body
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_error_shape_gives_its_message() {
        assert_eq!(
            error_message(r#"{"errors":[{"code":0,"message":"Invalid API Key"}]}"#).as_deref(),
            Some("Invalid API Key")
        );
        assert_eq!(
            error_message(r#"{"code":"INVALID_ARGUMENT","message":"bad type","details":[]}"#)
                .as_deref(),
            Some("bad type")
        );
        assert_eq!(
            error_message(
                r#"{"errorCode":"InvalidPrice","errorMessage":"Price too low","hint":"min 1"}"#
            )
            .as_deref(),
            Some("Price too low (min 1)")
        );
        assert_eq!(
            error_message(r#"{"title":"One or more validation errors occurred.","errors":{"name":["required"]}}"#)
                .as_deref(),
            Some("name: required")
        );
        assert_eq!(error_message("<html>"), None);
    }

    #[test]
    fn multipart_frames_each_part() {
        let form = Multipart::new()
            .json("request", &serde_json::json!({"a": 1}))
            .file("fileContent", "a.png", "image/png", b"PNG");
        let body = String::from_utf8(form.body()).unwrap();
        let boundary = form
            .content_type()
            .split("boundary=")
            .nth(1)
            .unwrap()
            .to_string();
        assert!(body.starts_with(&format!("--{boundary}\r\n")));
        assert!(
            body.contains(
                "name=\"request\"\r\nContent-Type: application/json\r\n\r\n{\"a\":1}\r\n"
            )
        );
        assert!(body.contains(
            "name=\"fileContent\"; filename=\"a.png\"\r\nContent-Type: image/png\r\n\r\nPNG\r\n"
        ));
        assert!(body.ends_with(&format!("--{boundary}--\r\n")));
    }
}
