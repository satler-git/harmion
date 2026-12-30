#![allow(dead_code)]
//! Shared HTTP/SSE client helpers for the MCP integration tests.

use std::net::SocketAddr;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::client::conn::http1;
use hyper::header::{self, HeaderMap};
use hyper::{Method, Request};
use hyper_util::rt::TokioIo;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::task::JoinHandle;

#[derive(Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!(
                "response is not JSON ({error}): {}",
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

struct ConnectionTask(JoinHandle<()>);

impl Drop for ConnectionTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub async fn http_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> HttpResponse {
    let stream = TcpStream::connect(addr).await.expect("connect test server");
    let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
        .await
        .expect("http handshake");
    let _connection = ConnectionTask(tokio::spawn(async move {
        let _ = connection.await;
    }));
    let method = method.parse::<Method>().expect("valid method");
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, addr.to_string());
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(Full::new(Bytes::copy_from_slice(body.unwrap_or_default())))
        .expect("valid request");
    let response = sender.send_request(request).await.expect("send request");
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let body = Limited::new(response.into_body(), 32 * 1024 * 1024)
        .collect()
        .await
        .expect("read response body")
        .to_bytes()
        .to_vec();
    HttpResponse {
        status,
        headers,
        body,
    }
}

pub struct SseClient {
    body: Incoming,
    pending: String,
    _sender: http1::SendRequest<Full<Bytes>>,
    _connection: ConnectionTask,
}

pub async fn open_sse(
    addr: SocketAddr,
    headers: &[(&str, &str)],
) -> Result<SseClient, HttpResponse> {
    let stream = TcpStream::connect(addr).await.expect("connect test server");
    let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
        .await
        .expect("http handshake");
    let connection = ConnectionTask(tokio::spawn(async move {
        let _ = connection.await;
    }));
    let mut builder = Request::builder()
        .method(Method::GET)
        .uri("/mcp")
        .header(header::HOST, addr.to_string())
        .header(header::ACCEPT, "text/event-stream");
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(Full::new(Bytes::new()))
        .expect("valid SSE request");
    let response = sender
        .send_request(request)
        .await
        .expect("send SSE request");
    let status = response.status().as_u16();
    let response_headers = response.headers().clone();
    if status != 200 {
        let body = Limited::new(response.into_body(), 1024 * 1024)
            .collect()
            .await
            .map(|body| body.to_bytes().to_vec())
            .unwrap_or_default();
        return Err(HttpResponse {
            status,
            headers: response_headers,
            body,
        });
    }
    Ok(SseClient {
        body: response.into_body(),
        pending: String::new(),
        _sender: sender,
        _connection: connection,
    })
}

impl SseClient {
    fn take_event(&mut self) -> Option<Value> {
        loop {
            let position = self.pending.find("\n\n")?;
            let block = self.pending[..position].to_owned();
            self.pending.drain(..position + 2);
            let mut data_lines = Vec::new();
            for line in block.lines() {
                let line = line.trim_end_matches('\r');
                if let Some(data) = line.strip_prefix("data:") {
                    data_lines.push(data.strip_prefix(' ').unwrap_or(data).to_owned());
                }
            }
            if data_lines.is_empty() {
                continue;
            }
            let text = data_lines.join("\n");
            let value: Value = serde_json::from_str(&text)
                .unwrap_or_else(|error| panic!("invalid SSE JSON ({error}): {text}"));
            return Some(value);
        }
    }

    /// Wait for the next `event: message` JSON payload; comments are skipped.
    /// `None` means the stream ended or the timeout expired.
    pub async fn next_event(&mut self, wait: Duration) -> Option<Value> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if let Some(event) = self.take_event() {
                return Some(event);
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return None;
            }
            let remaining = deadline - now;
            match tokio::time::timeout(remaining, self.body.frame()).await {
                Ok(Some(Ok(frame))) => {
                    if let Ok(data) = frame.into_data() {
                        self.pending.push_str(&String::from_utf8_lossy(&data));
                    }
                }
                Ok(Some(Err(_))) | Ok(None) => return self.take_event(),
                Err(_) => return self.take_event(),
            }
        }
    }

    /// Wait for the stream to finish (EOF) without requiring another event.
    pub async fn wait_closed(&mut self, wait: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return false;
            }
            let remaining = deadline - now;
            match tokio::time::timeout(remaining, self.body.frame()).await {
                Ok(Some(Ok(frame))) => {
                    if let Ok(data) = frame.into_data() {
                        self.pending.push_str(&String::from_utf8_lossy(&data));
                    }
                }
                Ok(Some(Err(_))) | Ok(None) => return true,
                Err(_) => return false,
            }
        }
    }
}
