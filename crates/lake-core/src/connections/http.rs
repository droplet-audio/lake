//! The one door a connection's requests go through. A connection never
//! opens a socket itself: it hands a `Request` to the `Http` it is given,
//! which is wrapped in a `Guard` that refuses every host the connection did
//! not declare and counts what went out. Tests put a fake behind the guard.
use std::cell::RefCell;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub timeout: Duration,
}

impl Request {
    pub fn new(method: &'static str, url: impl Into<String>) -> Request {
        Request {
            method,
            url: url.into(),
            headers: Vec::new(),
            body: None,
            timeout: Duration::from_secs(60),
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Request {
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    pub fn json(mut self, body: &serde_json::Value) -> Request {
        self.headers
            .push(("content-type".into(), "application/json".into()));
        self.body = Some(body.to_string().into_bytes());
        self
    }

    pub fn timeout(mut self, timeout: Duration) -> Request {
        self.timeout = timeout;
        self
    }
}

#[derive(Debug, Clone, Default)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> Option<serde_json::Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

/// Why a request got no response at all.
#[derive(Debug, Clone, PartialEq)]
pub enum HttpError {
    /// Lake refused it: the host is not one the connection declared.
    Refused(String),
    /// The network did: no route, a timeout, a broken connection.
    Network(String),
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            HttpError::Refused(why) | HttpError::Network(why) => f.write_str(why),
        }
    }
}

pub trait Http {
    fn send(&self, request: Request) -> Result<Response, HttpError>;
}

/// No network at all: what a library has until a transport is plugged in,
/// and what every test starts from.
pub struct NoNetwork;

impl Http for NoNetwork {
    fn send(&self, request: Request) -> Result<Response, HttpError> {
        Err(HttpError::Network(format!(
            "this build of Lake cannot reach {}",
            host_of(&request.url).unwrap_or_default()
        )))
    }
}

/// The host of an `https://` address, lower case, or of `http://localhost`.
/// Anything else has no host Lake will talk to.
pub fn host_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    // no user names in addresses: `https://api.anthropic.com@evil.example/`
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.chars().all(|c| c.is_ascii_digit()) => host,
        _ => authority,
    }
    .to_ascii_lowercase();
    match scheme {
        "https" => Some(host),
        "http" if host == "localhost" || host == "127.0.0.1" => Some(host),
        _ => None,
    }
}

/// One request a connection made, for the log: where to, how much, how it
/// ended. Never what was in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    pub host: String,
    pub bytes_out: usize,
    /// The status, `refused` or `network`.
    pub result: String,
}

/// Lets through only requests to the hosts a connection declared.
pub struct Guard<'a> {
    inner: &'a dyn Http,
    hosts: Vec<String>,
    sent: RefCell<Vec<Sent>>,
}

impl<'a> Guard<'a> {
    pub fn new(inner: &'a dyn Http, hosts: &[String]) -> Guard<'a> {
        Guard {
            inner,
            hosts: hosts.iter().map(|h| h.to_ascii_lowercase()).collect(),
            sent: RefCell::new(Vec::new()),
        }
    }

    /// The requests that went through, or were refused, so far.
    pub fn sent(&self) -> Vec<Sent> {
        self.sent.borrow().clone()
    }
}

impl Http for Guard<'_> {
    fn send(&self, request: Request) -> Result<Response, HttpError> {
        let bytes_out = request.body.as_ref().map_or(0, Vec::len);
        let host = host_of(&request.url);
        let note = |host: &str, result: String| {
            self.sent.borrow_mut().push(Sent {
                host: host.to_string(),
                bytes_out,
                result,
            })
        };
        let Some(host) = host.clone().filter(|h| self.hosts.contains(h)) else {
            let shown = request.url.split(['?', '#']).next().unwrap_or_default();
            // the log gets the host alone: a path can hold what was to be sent
            self.sent.borrow_mut().push(Sent {
                host: host.unwrap_or_else(|| "(not https)".into()),
                bytes_out: 0,
                result: "refused".into(),
            });
            return Err(HttpError::Refused(format!(
                "Lake refused a request to {shown}: this connection may only reach {}",
                self.hosts.join(", ")
            )));
        };
        let answer = self.inner.send(request);
        note(
            &host,
            match &answer {
                Ok(response) => response.status.to_string(),
                Err(HttpError::Refused(_)) => "refused".into(),
                Err(HttpError::Network(_)) => "network".into(),
            },
        );
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fine;
    impl Http for Fine {
        fn send(&self, _: Request) -> Result<Response, HttpError> {
            Ok(Response {
                status: 200,
                ..Default::default()
            })
        }
    }

    #[test]
    fn only_a_declared_host_over_https_gets_through() {
        let guard = Guard::new(&Fine, &["api.example.com".to_string()]);
        let go =
            |url: &str| guard.send(Request::new("POST", url).json(&serde_json::json!({ "a": 1 })));
        assert!(go("https://api.example.com/v1/x?y=1").is_ok());
        assert!(go("https://API.example.com:443/v1").is_ok());
        for url in [
            "http://api.example.com/v1",
            "https://evil.example.com/",
            "https://api.example.com.evil.net/",
            "https://api.example.com@evil.net/",
            "https://evil.net/?x=https://api.example.com/",
            "ftp://api.example.com/",
            "api.example.com",
        ] {
            assert!(matches!(go(url), Err(HttpError::Refused(_))), "{url}");
        }
        let sent = guard.sent();
        assert_eq!(sent.len(), 9);
        assert_eq!(
            (
                sent[0].host.as_str(),
                sent[0].bytes_out,
                sent[0].result.as_str()
            ),
            ("api.example.com", 7, "200")
        );
        assert_eq!(sent[2].result, "refused");
        assert_eq!(
            host_of("http://localhost:8080/hook").as_deref(),
            Some("localhost")
        );
        assert_eq!(host_of("http://localhost.evil.net/"), None);
    }
}
