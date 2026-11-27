// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A simulated device's CAN side: [`kiseki_fw_core::can_node::CanNode`]
//! over a frame I/O, seen by the device loop as a [`Link`].

use kiseki_fw_core::can_node::{CanNode, IDENTITY_SEQ, identify_request};
use kiseki_link::can::{CanFrame, MAX_MESSAGE, TrySendError};
use kiseki_link::mem::BlockingCanIo;
use kiseki_link::vlink::{DeliveryHook, VirtualIo};
use kiseki_link::{BlockingLink, Link};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Device-side CAN link: answers discovery, carries datagrams on its node
/// ids once assigned, and drops everything it would send while it has no
/// node id. An identity-by-key request is handed to the device as an
/// ordinary identify request; its reply goes out on the identity id.
pub struct CanDeviceLink<IO> {
    io: IO,
    node: CanNode,
    /// Set on a reset/forget: the simulator treats it as a host disconnect.
    forgotten: Arc<AtomicBool>,
    clock: kiseki_time::Clock,
    /// Synthesised identify requests waiting for the device loop.
    pending: VecDeque<[u8; 3]>,
    /// Identify replies (by key) still owed: routed to the identity id.
    owed: usize,
}

impl<IO> std::fmt::Debug for CanDeviceLink<IO> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CanDeviceLink")
            .field("node", &self.node.node())
            .finish()
    }
}

/// Whether `msg` is the device's reply to [`identify_request`].
fn is_identity_reply(msg: &[u8]) -> bool {
    matches!(
        kiseki_proto::split(msg),
        Ok((h, _)) if h.key == <kiseki_proto::Identify as kiseki_proto::EndpointId>::RESP_ID
            && h.seq_no == kiseki_proto::VarSeq::Seq1(IDENTITY_SEQ)
    )
}

impl<IO: BlockingCanIo> CanDeviceLink<IO>
where
    IO::Error: std::fmt::Debug,
{
    /// A link with discovery key `key` and twin-check `nonce` in `clock`'s
    /// time; `forgotten` is set on a reset or forget.
    pub fn new(
        io: IO,
        key: u64,
        nonce: u32,
        forgotten: Arc<AtomicBool>,
        clock: kiseki_time::Clock,
    ) -> Self {
        Self {
            io,
            node: CanNode::new(key, nonce),
            forgotten,
            clock,
            pending: VecDeque::new(),
            owed: 0,
        }
    }

    fn send_frame(&mut self, f: &CanFrame) -> Result<(), String> {
        // The in-memory bus never reports full; a real driver would queue.
        match self.io.try_send_frame(f) {
            Ok(()) | Err(TrySendError::Full) => Ok(()),
            Err(TrySendError::Io(e)) => Err(format!("{e:?}")),
        }
    }

    fn deliver_pending(&mut self, buf: &mut [u8]) -> Option<usize> {
        let r = self.pending.pop_front()?;
        let d = buf.get_mut(..r.len())?;
        d.copy_from_slice(&r);
        Some(r.len())
    }

    /// Feed one frame; `Some(len)` when a message completed into `buf`.
    fn take(&mut self, f: &CanFrame, buf: &mut [u8]) -> Result<Option<usize>, String> {
        let r = self.node.on_frame(f);
        if let Some(reply) = r.reply {
            self.send_frame(&reply)?;
        }
        if r.forgotten {
            self.forgotten.store(true, Ordering::Relaxed);
        }
        if r.read_identity {
            self.pending.push_back(identify_request());
            self.owed += 1;
        }
        match r.message {
            Some(n) => {
                let dst = buf.get_mut(..n).ok_or("receive buffer too small")?;
                dst.copy_from_slice(self.node.message());
                Ok(Some(n))
            }
            None => Ok(self.deliver_pending(buf)),
        }
    }
}

impl<IO: BlockingCanIo> Link for CanDeviceLink<IO>
where
    IO::Error: std::fmt::Debug,
{
    type Error = String;

    fn mtu(&self) -> usize {
        MAX_MESSAGE
    }

    fn send(&mut self, msg: &[u8]) -> Result<(), String> {
        let frames: Vec<CanFrame> = if self.owed > 0 && is_identity_reply(msg) {
            self.owed -= 1;
            match self.node.identity_frames(msg) {
                Some(f) => f.collect(),
                None => return Ok(()),
            }
        } else {
            match self.node.frames(msg) {
                Some(f) => f.collect(),
                None => return Ok(()), // no node id: stay silent
            }
        };
        for f in &frames {
            self.send_frame(f)?;
        }
        Ok(())
    }

    fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, String> {
        if let Some(n) = self.deliver_pending(buf) {
            return Ok(Some(n));
        }
        while let Some(f) = self.io.try_recv_frame().map_err(|e| format!("{e:?}"))? {
            if let Some(n) = self.take(&f, buf)? {
                return Ok(Some(n));
            }
        }
        Ok(None)
    }
}

impl<IO: BlockingCanIo> BlockingLink for CanDeviceLink<IO>
where
    IO::Error: std::fmt::Debug,
{
    fn clock(&self) -> kiseki_time::Clock {
        self.clock.clone()
    }

    fn recv_timeout(&mut self, buf: &mut [u8], timeout: Duration) -> Result<Option<usize>, String> {
        if let Some(n) = self.deliver_pending(buf) {
            return Ok(Some(n));
        }
        let deadline = self.clock.now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(self.clock.now());
            let Some(f) = self
                .io
                .recv_frame_timeout(left)
                .map_err(|e| format!("{e:?}"))?
            else {
                return Ok(None);
            };
            if let Some(n) = self.take(&f, buf)? {
                return Ok(Some(n));
            }
            if left.is_zero() {
                return Ok(None);
            }
        }
    }
}

impl<IO: VirtualIo> VirtualIo for CanDeviceLink<IO> {
    fn set_delivery_hook(&self, hook: DeliveryHook) {
        self.io.set_delivery_hook(hook);
    }
}
