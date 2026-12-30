//! Protocol-only test helpers: raw HTTP over UDS and raw Provider WebSocket.
#![allow(dead_code)]

use base64::Engine;
use bytes::Bytes;
use harmion_protocol::interpreter::{ProviderManifest, RuntimeKind, validate_manifest};
use harmion_protocol::websocket::{Frame, Opcode, encode_frame, parse_frame};
use harmion_protocol::{self as protocol, hex};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Request, header,
    upgrade::{Upgraded, on},
};
use hyper_util::rt::TokioIo;
use serde_json::Value as Json;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    time::timeout,
};

pub struct RawResponse {
    pub status: u16,
    pub headers: hyper::HeaderMap,
    pub body: Json,
}

/// POST /app/v1/{operation} over the node's Unix socket.
pub async fn app_call(
    socket: &Path,
    credential: Option<&[u8; 32]>,
    operation: &str,
    body: &[u8],
) -> RawResponse {
    let stream = UnixStream::connect(socket).await.unwrap();
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    tokio::spawn(async move {
        let _ = connection.with_upgrades().await;
    });
    let mut builder = Request::post(format!("/app/v1/{operation}"))
        .header(header::HOST, protocol::TLS_NAME)
        .header(header::CONTENT_TYPE, "application/octet-stream");
    if let Some(credential) = credential {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {}", hex(credential)));
    }
    let request = builder
        .body(Full::new(Bytes::copy_from_slice(body)))
        .unwrap();
    let response = sender.send_request(request).await.unwrap();
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let bytes = Limited::new(response.into_body(), 64 * 1024 * 1024)
        .collect()
        .await
        .unwrap()
        .to_bytes();
    let body = if bytes.is_empty() {
        Json::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Json::Null)
    };
    RawResponse {
        status,
        headers,
        body,
    }
}

pub fn manifest(name: &str, reads: &[&str]) -> ProviderManifest {
    ProviderManifest {
        contract_version: harmion_protocol::interpreter::CONTRACT_VERSION,
        name: name.into(),
        title: format!("{name} title"),
        description: format!("{name} description"),
        reads: reads.iter().map(|kind| (*kind).to_owned()).collect(),
        input_schema: serde_json::json!({"type": "object"}),
        output_schema: serde_json::json!({"type": "object"}),
        examples: None,
        max_concurrency: None,
        runtime: Some(harmion_protocol::interpreter::ManifestRuntime {
            kind: RuntimeKind::ExternalProcess,
            instance_id: None,
        }),
    }
}

pub fn manifest_digest(manifest: &ProviderManifest) -> String {
    validate_manifest(manifest).unwrap()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RawMessage {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close(u16, String),
}

pub struct RawProvider {
    io: TokioIo<Upgraded>,
    buffer: Vec<u8>,
    mask: [u8; 4],
    connection: tokio::task::JoinHandle<()>,
}
impl Drop for RawProvider {
    fn drop(&mut self) {
        self.connection.abort();
    }
}
impl RawProvider {
    /// Returns Err(status) when the upgrade is refused.
    pub async fn connect(
        socket: &Path,
        credential: &[u8; 32],
        origin: Option<&str>,
    ) -> Result<Self, u16> {
        let stream = UnixStream::connect(socket).await.unwrap();
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .unwrap();
        let connection = tokio::spawn(async move {
            let _ = connection.with_upgrades().await;
        });
        let key = base64::engine::general_purpose::STANDARD.encode([7u8; 16]);
        let mut builder = Request::builder()
            .method(hyper::Method::GET)
            .uri("/provider/v2/connect")
            .header(header::HOST, protocol::TLS_NAME)
            .header(header::AUTHORIZATION, format!("Bearer {}", hex(credential)))
            .header(header::UPGRADE, "websocket")
            .header(header::CONNECTION, "Upgrade")
            .header(header::SEC_WEBSOCKET_VERSION, "13")
            .header(header::SEC_WEBSOCKET_KEY, key);
        if let Some(origin) = origin {
            builder = builder.header(header::ORIGIN, origin);
        }
        let request = builder.body(Full::new(Bytes::new())).unwrap();
        let response = sender.send_request(request).await.unwrap();
        let status = response.status().as_u16();
        if status != 101 {
            connection.abort();
            return Err(status);
        }
        let upgraded = on(response).await.unwrap();
        Ok(Self {
            io: TokioIo::new(upgraded),
            buffer: Vec::new(),
            mask: [9, 8, 7, 6],
            connection,
        })
    }

    pub async fn send_text(&mut self, text: &str) {
        self.send_frame(Frame::new(true, Opcode::Text, text.as_bytes().to_vec()))
            .await;
    }
    pub async fn send_json(&mut self, value: &Json) {
        self.send_text(&serde_json::to_string(value).unwrap()).await;
    }
    pub async fn send_pong(&mut self, payload: &[u8]) {
        self.send_frame(Frame::new(true, Opcode::Pong, payload.to_vec()))
            .await;
    }
    pub async fn send_ping(&mut self) {
        self.send_frame(Frame::new(true, Opcode::Ping, Vec::new()))
            .await;
    }
    pub async fn send_close(&mut self, code: u16) {
        self.send_frame(Frame::close(code, "")).await;
    }
    /// Write a masked text-frame header declaring `length` bytes without
    /// sending the payload. Used to test oversized declared frames.
    pub async fn send_oversized_declared_frame(&mut self, length: u64) {
        let mut header = Vec::new();
        header.push(0x81);
        header.push(0x80 | 127);
        header.extend_from_slice(&length.to_be_bytes());
        header.extend_from_slice(&self.mask);
        self.io.write_all(&header).await.unwrap();
        self.io.flush().await.unwrap();
    }
    async fn send_frame(&mut self, frame: Frame) {
        self.write_frame(frame).await.unwrap();
    }
    async fn write_frame(&mut self, frame: Frame) -> std::io::Result<()> {
        let encoded = encode_frame(&frame, Some(self.mask)).unwrap();
        self.io.write_all(&encoded).await?;
        self.io.flush().await
    }

    pub async fn read_message(&mut self, wait: Duration) -> Option<RawMessage> {
        timeout(wait, async {
            loop {
                if let Some((frame, used)) = parse_frame(&self.buffer, false).unwrap() {
                    self.buffer.drain(..used);
                    return Some(match frame.opcode {
                        Opcode::Text => RawMessage::Text(String::from_utf8(frame.payload).unwrap()),
                        Opcode::Binary => RawMessage::Binary(frame.payload),
                        Opcode::Ping => RawMessage::Ping(frame.payload),
                        Opcode::Pong => RawMessage::Pong(frame.payload),
                        Opcode::Close => {
                            let code = if frame.payload.len() >= 2 {
                                u16::from_be_bytes([frame.payload[0], frame.payload[1]])
                            } else {
                                1000
                            };
                            RawMessage::Close(
                                code,
                                String::from_utf8_lossy(&frame.payload[2..]).into_owned(),
                            )
                        }
                        Opcode::Continuation => panic!("unexpected continuation"),
                    });
                }
                let mut chunk = [0u8; 8192];
                let read = self.io.read(&mut chunk).await.unwrap();
                if read == 0 {
                    return None;
                }
                self.buffer.extend_from_slice(&chunk[..read]);
            }
        })
        .await
        .unwrap_or(None)
    }

    /// Read the next text JSON value, answering Pings so heartbeats keep up.
    pub async fn read_json(&mut self) -> Json {
        let deadline = Duration::from_secs(10);
        loop {
            match self.read_message(deadline).await {
                Some(RawMessage::Text(text)) => return serde_json::from_str(&text).unwrap(),
                Some(RawMessage::Ping(payload)) => {
                    let _ = self
                        .write_frame(Frame::new(true, Opcode::Pong, payload))
                        .await;
                }
                Some(RawMessage::Pong(_)) | None => {}
                Some(RawMessage::Close(code, reason)) => {
                    panic!("provider received close {code} {reason}")
                }
                Some(RawMessage::Binary(_)) => panic!("unexpected binary frame"),
            }
        }
    }

    /// Wait for a close frame, answering Pings along the way.
    pub async fn read_close(&mut self) -> Option<(u16, String)> {
        let deadline = Duration::from_secs(10);
        loop {
            match self.read_message(deadline).await {
                Some(RawMessage::Close(code, reason)) => return Some((code, reason)),
                Some(RawMessage::Ping(payload)) => {
                    let _ = self
                        .write_frame(Frame::new(true, Opcode::Pong, payload))
                        .await;
                }
                Some(_) => {}
                None => return None,
            }
        }
    }
}

pub async fn attach(provider: &mut RawProvider, provider_id: &str, digest: &str) -> Json {
    provider
        .send_json(&protocol::interpreter::rpc_request(
            &serde_json::json!("attach"),
            protocol::interpreter::RPC_ATTACH,
            serde_json::json!({
                "provider_id": provider_id,
                "manifest_digest": digest,
            }),
        ))
        .await;
    provider.read_json().await
}

/// Build the manifest digest for a provider id returned by interpreter-register.
pub fn registration_fields(registered: &Json) -> (String, String) {
    (
        registered["provider_id"].as_str().unwrap().to_owned(),
        registered["manifest_digest"].as_str().unwrap().to_owned(),
    )
}

/// Keep the compiler aware of Arc usage in test binaries that import this module.
#[allow(dead_code)]
fn _arc_marker(_: Arc<()>) {}
