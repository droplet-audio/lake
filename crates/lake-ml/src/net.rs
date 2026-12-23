//! What carries a connection's requests (docs/CONNECTIONS.md): one
//! `reqwest` client behind `lake_core::connections::Http`. It decides
//! nothing about where a request may go; `connections::Guard` has already
//! refused every host the connection did not declare.
use lake_core::connections::{Http, HttpError, Request, Response};

pub struct Transport {
    client: reqwest::blocking::Client,
}

impl Transport {
    pub fn new() -> anyhow::Result<Transport> {
        let client = reqwest::blocking::Client::builder()
            .user_agent(format!("lake/{}", lake_core::LAKE_VERSION))
            .connect_timeout(std::time::Duration::from_secs(20))
            // a redirect could lead to a host the connection did not declare
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Transport { client })
    }
}

impl Http for Transport {
    /// Sent from a thread of its own. The blocking client must not be used
    /// on a thread that belongs to an async runtime, and the app's commands
    /// run on one: there it panicked, and the screen waited for ever.
    fn send(&self, request: Request) -> Result<Response, HttpError> {
        std::thread::scope(|threads| {
            let sending = threads.spawn(|| self.send_here(request));
            let stopped = |_| HttpError::Network("the request stopped unexpectedly".into());
            sending.join().map_err(stopped)?
        })
    }
}

impl Transport {
    fn send_here(&self, request: Request) -> Result<Response, HttpError> {
        let method = reqwest::Method::from_bytes(request.method.as_bytes())
            .map_err(|e| HttpError::Network(e.to_string()))?;
        let mut call = self
            .client
            .request(method, &request.url)
            .timeout(request.timeout);
        for (name, value) in &request.headers {
            call = call.header(name, value);
        }
        if let Some(body) = request.body {
            call = call.body(body);
        }
        // reqwest's errors name the address, never a header, so no key
        let network = |e: reqwest::Error| HttpError::Network(e.without_url().to_string());
        let answer = call.send().map_err(network)?;
        let status = answer.status().as_u16();
        let headers = answer
            .headers()
            .iter()
            .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
            .collect();
        let body = answer.bytes().map_err(network)?.to_vec();
        Ok(Response {
            status,
            headers,
            body,
        })
    }
}

/// Let connections reach the network in this process. Until this is
/// called, every request is refused.
pub fn carry_connections() {
    match Transport::new() {
        Ok(transport) => lake_core::connections::set_transport(Box::new(transport)),
        Err(e) => tracing::warn!("connections: no network client: {e:#}"),
    }
}

#[cfg(test)]
mod tests {
    use super::Transport;
    use lake_core::connections::{Http, Request};
    use std::io::{Read, Write};

    /// A server on this computer that answers each connection with `reply`
    /// and hands back what it was sent.
    fn serve(reply: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let got = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap();
            stream.write_all(reply.as_bytes()).unwrap();
            String::from_utf8_lossy(&buf[..n]).to_string()
        });
        (address, got)
    }

    #[test]
    fn a_request_goes_out_as_built_and_the_answer_comes_back_whole() {
        let (address, got) = serve(
            "HTTP/1.1 429 Too Many Requests\r\nretry-after: 7\r\ncontent-length: 11\r\nconnection: close\r\n\r\n{\"ok\":true}",
        );
        let request = Request::new("POST", format!("{address}/v1/messages"))
            .header("x-api-key", "sk-test")
            .json(&serde_json::json!({ "hello": "there" }));
        let answer = Transport::new().unwrap().send(request).unwrap();
        assert_eq!(answer.status, 429);
        assert_eq!(answer.header("retry-after"), Some("7"));
        assert_eq!(answer.json().unwrap()["ok"], true);
        let got = got.join().unwrap();
        assert!(got.starts_with("POST /v1/messages HTTP/1.1"), "{got}");
        assert!(got.contains("x-api-key: sk-test"), "{got}");
        assert!(got.ends_with("{\"hello\":\"there\"}"), "{got}");
    }

    #[test]
    fn a_redirect_is_handed_back_not_followed() {
        let (address, got) = serve(
            "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:9/elsewhere\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
        );
        let answer = Transport::new()
            .unwrap()
            .send(Request::new("GET", format!("{address}/")))
            .unwrap();
        assert_eq!(answer.status, 302);
        got.join().unwrap();
    }

    /// The app sends from a command that runs on its async runtime (the
    /// key check in setup did, and never came back).
    #[test]
    fn a_request_can_be_sent_from_inside_an_async_runtime() {
        let (address, got) =
            serve("HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}");
        let transport = std::sync::Arc::new(Transport::new().unwrap());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .build()
            .unwrap();
        let sender = transport.clone();
        let task =
            runtime.spawn(async move { sender.send(Request::new("GET", format!("{address}/"))) });
        let answer = runtime.block_on(task).expect("the send did not panic");
        assert_eq!(answer.unwrap().status, 200);
        got.join().unwrap();
    }
}
