// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A simulated device's CAN side: [`kiseki_fw_core::can_node::CanNode`]
//! over a frame I/O, seen by the device loop as a [`Link`].

use kiseki_fw_core::can_node::CanNode;
use kiseki_link::can::{CanFrame, MAX_MESSAGE, TrySendError};
use kiseki_link::mem::BlockingCanIo;
use kiseki_link::vlink::{DeliveryHook, VirtualIo};
use kiseki_link::{BlockingLink, Link};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What the CAN side shares with the simulated device.
#[derive(Debug, Clone)]
pub struct DeviceState {
    /// Set on a reset/forget: the simulator treats it as a host disconnect.
    pub forgotten: Arc<AtomicBool>,
    /// `Device::host_active` as of the device's last handle/poll.
    pub host_alive: Arc<AtomicBool>,
    /// Identify reply datagram (from the state-free `Device::identity`).
    pub identity: Arc<Mutex<Vec<u8>>>,
}

/// Device-side CAN link: answers discovery (never as host traffic: the
/// device's `handle` sees only node messages), carries datagrams on its
/// node ids once assigned, and drops everything it would send while it
/// has no node id.
pub struct CanDeviceLink<IO> {
    io: IO,
    node: CanNode,
    state: DeviceState,
    identity_set: bool,
    clock: kiseki_time::Clock,
}

impl<IO> std::fmt::Debug for CanDeviceLink<IO> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CanDeviceLink")
            .field("node", &self.node.node())
            .finish()
    }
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
        state: DeviceState,
        clock: kiseki_time::Clock,
    ) -> Self {
        Self {
            io,
            node: CanNode::new(key, nonce),
            state,
            identity_set: false,
            clock,
        }
    }

    fn send_frame(&mut self, f: &CanFrame) -> Result<(), String> {
        // The in-memory bus never reports full; a real driver would queue.
        match self.io.try_send_frame(f) {
            Ok(()) | Err(TrySendError::Full) => Ok(()),
            Err(TrySendError::Io(e)) => Err(format!("{e:?}")),
        }
    }

    /// Feed one frame; `Some(len)` when a message completed into `buf`.
    fn take(&mut self, f: &CanFrame, buf: &mut [u8]) -> Result<Option<usize>, String> {
        let alive = self.state.host_alive.load(Ordering::Relaxed);
        let r = self.node.on_frame(f, alive);
        if let Some(reply) = r.reply {
            self.send_frame(&reply)?;
        }
        if r.forgotten {
            self.state.forgotten.store(true, Ordering::Relaxed);
        }
        if r.read_identity {
            if !self.identity_set
                && let Ok(id) = self.state.identity.lock()
                && !id.is_empty()
            {
                self.node.set_identity(&id);
                self.identity_set = true;
            }
            let frames: Vec<CanFrame> = self
                .node
                .identity_frames()
                .map(|f| f.collect())
                .unwrap_or_default();
            for f in &frames {
                self.send_frame(f)?;
            }
        }
        match r.message {
            Some(n) => {
                let dst = buf.get_mut(..n).ok_or("receive buffer too small")?;
                dst.copy_from_slice(self.node.message());
                Ok(Some(n))
            }
            None => Ok(None),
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
        let frames: Vec<CanFrame> = match self.node.frames(msg) {
            Some(f) => f.collect(),
            None => return Ok(()), // no node id: drop the outbox
        };
        for f in &frames {
            self.send_frame(f)?;
        }
        Ok(())
    }

    fn try_recv(&mut self, buf: &mut [u8]) -> Result<Option<usize>, String> {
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
