// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bullet host library.
//!
//! * [`Client`] — postcard-rpc style request/response + topic handling over
//!   any [`Link`] (synchronous; our own client rather than postcard-rpc's
//!   tokio `HostClient`, see README).
//! * [`clock`] — per-device offset/rate estimation and tick conversion.
//! * [`motion`] — segment streaming under credit, and the bit-exact position
//!   mirror using the shared evaluator.
//! * [`dynamic`] — call an endpoint by name with JSON values using only a
//!   dumped schema file.
#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod clock;
pub mod dynamic;
pub mod motion;

use bullet_link::BlockingLink;
use bullet_proto::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Host-side errors.
#[derive(Debug, thiserror::Error)]
pub enum HostError {
    /// Link failure.
    #[error("link: {0}")]
    Link(String),
    /// No response in time.
    #[error("timeout waiting for {0}")]
    Timeout(&'static str),
    /// Encoding failed.
    #[error("encode: {0:?}")]
    Encode(CodecError),
    /// Response body did not decode.
    #[error("decode of {0} failed")]
    Decode(&'static str),
    /// Device returned a protocol-level error.
    #[error("device wire error: {0:?}")]
    Wire(WireError),
    /// Schema hash mismatch.
    #[error("schema hash mismatch: device {device:#018x}, host {host:#018x}")]
    SchemaMismatch {
        /// Reported by device.
        device: u64,
        /// Built into host.
        host: u64,
    },
    /// Protocol version mismatch.
    #[error("protocol version mismatch: device {0}, host {PROTOCOL_VERSION}")]
    VersionMismatch(u16),
    /// Schema file problem.
    #[error("schema: {0}")]
    Schema(String),
    /// Device rejected a motion request.
    #[error("enqueue rejected: {0:?}")]
    Enqueue(EnqueueError),
    /// Device reported a fault.
    #[error("device fault: {0:?}")]
    Fault(Fault),
    /// Mirror and device disagree.
    #[error("position mismatch: device {device}, mirror {mirror} at stream tick {stream_ticks}")]
    PositionMismatch {
        /// Device position.
        device: i64,
        /// Host mirror.
        mirror: i64,
        /// Stream tick.
        stream_ticks: u32,
    },
    /// Device violated the protocol (e.g. inconsistent credit).
    #[error("protocol violation: {0}")]
    Protocol(String),
    /// Invalid argument / segment.
    #[error("invalid: {0}")]
    Invalid(String),
}

/// Asynchronous messages from the device.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Fault topic.
    Fault(Fault),
    /// Credit topic.
    Credit(Credit),
    /// Sensor topic.
    Sensor(SensorBatch),
    /// A response that nobody was waiting for (key bytes as received, seq, body).
    Response {
        /// Header.
        key: VarKey,
        /// Sequence number.
        seq: VarSeq,
        /// Raw body.
        body: Vec<u8>,
    },
}

enum Recv {
    Timeout,
    Topic,
    Response(VarHeader, Vec<u8>),
}

/// A connection to one device over one link.
pub struct Client<L> {
    link: L,
    seq: u8,
    events: VecDeque<Event>,
    /// Timeout for single requests.
    pub timeout: Duration,
}

impl<L: BlockingLink> Client<L>
where
    L::Error: std::fmt::Debug,
{
    /// Wrap a link.
    pub fn new(link: L) -> Self {
        Self {
            link,
            seq: 0,
            events: VecDeque::new(),
            timeout: Duration::from_millis(500),
        }
    }

    /// The link.
    pub fn link(&self) -> &L {
        &self.link
    }

    fn next_seq(&mut self) -> u8 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }

    /// Send a request without waiting; returns its seq.
    pub fn send_request<E: Endpoint>(&mut self, req: &E::Request) -> Result<u8, HostError>
    where
        E::Request: Serialize,
    {
        let seq = self.next_seq();
        self.send_raw(E::REQ_KEY, seq, req)?;
        Ok(seq)
    }

    fn send_raw<T: Serialize + ?Sized>(
        &mut self,
        key: Key,
        seq: u8,
        body: &T,
    ) -> Result<(), HostError> {
        let mut buf = [0u8; MAX_MESSAGE];
        let n = encode(&mut buf, key, seq, body).map_err(HostError::Encode)?;
        self.link
            .send(&buf[..n])
            .map_err(|e| HostError::Link(format!("{e:?}")))
    }

    /// Send pre-encoded body bytes under `key` (used by [`dynamic`]).
    pub fn send_raw_body(&mut self, key: Key, body: &[u8]) -> Result<u8, HostError> {
        let seq = self.next_seq();
        let mut vk = VarKey::Key8(key);
        vk.shrink_to(KEY_KIND);
        let hdr = VarHeader {
            key: vk,
            seq_no: VarSeq::Seq1(seq),
        };
        let mut buf = [0u8; MAX_MESSAGE];
        let hl = hdr
            .write_to_slice(&mut buf)
            .map(|(u, _)| u.len())
            .ok_or(HostError::Encode(CodecError::BufferTooSmall))?;
        let end = hl + body.len();
        buf.get_mut(hl..end)
            .ok_or(HostError::Encode(CodecError::BufferTooSmall))?
            .copy_from_slice(body);
        self.link
            .send(&buf[..end])
            .map_err(|e| HostError::Link(format!("{e:?}")))?;
        Ok(seq)
    }

    /// Receive and classify one message (topics become events; responses
    /// are returned).
    fn recv_one(&mut self, timeout: Duration) -> Result<Recv, HostError> {
        let mut buf = [0u8; MAX_MESSAGE];
        let Some(n) = self
            .link
            .recv_timeout(&mut buf, timeout)
            .map_err(|e| HostError::Link(format!("{e:?}")))?
        else {
            return Ok(Recv::Timeout);
        };
        let (hdr, body) = split(&buf[..n]).map_err(HostError::Encode)?;
        if key_matches(&hdr.key, FaultTopic::TOPIC_KEY) {
            let f = decode(body).map_err(|_| HostError::Decode("Fault"))?;
            self.events.push_back(Event::Fault(f));
        } else if key_matches(&hdr.key, CreditTopic::TOPIC_KEY) {
            let c = decode(body).map_err(|_| HostError::Decode("Credit"))?;
            self.events.push_back(Event::Credit(c));
        } else if key_matches(&hdr.key, SensorTopic::TOPIC_KEY) {
            let s = decode(body).map_err(|_| HostError::Decode("SensorBatch"))?;
            self.events.push_back(Event::Sensor(s));
        } else {
            return Ok(Recv::Response(hdr, body.to_vec()));
        }
        Ok(Recv::Topic)
    }

    /// Wait for the response with `key`/`seq`; other responses become events.
    pub fn wait_raw(
        &mut self,
        key: Key,
        seq: u8,
        what: &'static str,
    ) -> Result<Vec<u8>, HostError> {
        let deadline = Instant::now() + self.timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(HostError::Timeout(what));
            }
            let Recv::Response(hdr, body) = self.recv_one(left)? else {
                continue;
            };
            if hdr.seq_no == VarSeq::Seq1(seq) {
                if key_matches(&hdr.key, key) {
                    return Ok(body);
                }
                if key_matches(&hdr.key, ERROR_KEY) {
                    let e = decode(&body).map_err(|_| HostError::Decode("WireError"))?;
                    return Err(HostError::Wire(e));
                }
            }
            self.events.push_back(Event::Response {
                key: hdr.key,
                seq: hdr.seq_no,
                body,
            });
        }
    }

    /// Typed blocking request.
    pub fn request<E: Endpoint>(&mut self, req: &E::Request) -> Result<E::Response, HostError>
    where
        E::Request: Serialize,
        E::Response: DeserializeOwned,
    {
        let seq = self.send_request::<E>(req)?;
        let body = self.wait_raw(E::RESP_KEY, seq, E::PATH)?;
        decode(&body).map_err(|_| HostError::Decode(E::PATH))
    }

    /// Process whatever is waiting (up to `timeout` for the first message).
    pub fn pump(&mut self, timeout: Duration) -> Result<(), HostError> {
        let mut t = timeout;
        loop {
            match self.recv_one(t)? {
                Recv::Timeout => break,
                Recv::Topic => {}
                Recv::Response(hdr, body) => self.events.push_back(Event::Response {
                    key: hdr.key,
                    seq: hdr.seq_no,
                    body,
                }),
            }
            t = Duration::ZERO;
        }
        Ok(())
    }

    /// Next queued event.
    pub fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// Drain queued events.
    pub fn drain_events(&mut self) -> Vec<Event> {
        self.events.drain(..).collect()
    }

    /// Identify and check the schema hash and protocol version.
    pub fn identify(&mut self) -> Result<DeviceInfo, HostError> {
        let info = self.request::<Identify>(&())?;
        if info.schema_hash != SCHEMA_HASH {
            return Err(HostError::SchemaMismatch {
                device: info.schema_hash,
                host: SCHEMA_HASH,
            });
        }
        if info.protocol_version != PROTOCOL_VERSION {
            return Err(HostError::VersionMismatch(info.protocol_version));
        }
        Ok(info)
    }
}

/// Resolve a device's schema file from a directory by hash, verifying it.
pub fn load_schema(dir: &std::path::Path, hash: u64) -> Result<schema_file::SchemaFile, HostError> {
    let p = dir.join(schema_file::SchemaFile::file_name(hash));
    let s = std::fs::read_to_string(&p)
        .map_err(|e| HostError::Schema(format!("{}: {e}", p.display())))?;
    let f = schema_file::SchemaFile::from_json(&s).map_err(|e| HostError::Schema(e.to_string()))?;
    if f.schema_hash != hash || f.recompute_hash() != hash {
        return Err(HostError::Schema(format!(
            "{} does not match hash {hash:#x}",
            p.display()
        )));
    }
    Ok(f)
}
