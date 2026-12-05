// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Linux SocketCAN frame I/O (classic CAN, standard or extended ids).
use crate::can::{CanFrame, CanFrameIo, TrySendError};
use crate::canlink::SplitCanIo;
use crate::mem::BlockingCanIo;
use socketcan::{CanSocket, EmbeddedFrame, ExtendedId, Id, Socket, StandardId};
use std::io::ErrorKind;
use std::sync::Arc;
use std::time::Duration;

/// Errors from SocketCAN.
#[derive(Debug, thiserror::Error)]
pub enum SocketCanError {
    /// OS error.
    #[error("socketcan: {0}")]
    Io(#[from] std::io::Error),
    /// Another process owns the interface, or its lock cannot be taken
    /// (nothing was opened; [`crate::owner`]).
    #[error("{0}")]
    Owned(#[from] crate::owner::OwnershipError),
    /// Id out of range.
    #[error("invalid CAN id {0:#x}")]
    BadId(u32),
}

/// A SocketCAN socket bound to one interface, in non-blocking mode.
/// Splitting
/// ([`SplitCanIo`]) shares the socket between the halves: reads and writes
/// on one socket from two threads are independent.
#[derive(Debug, Clone)]
pub struct SocketCanIo {
    sock: Arc<CanSocket>,
    /// The interface lock (host side), held while any clone is alive.
    _owner: Option<crate::owner::Ownership>,
}

impl SocketCanIo {
    /// Open `ifname` receiving only standard frames whose id matches one of
    /// `filters` (`(id, mask)`: `rx & mask == id & mask`), so a node link
    /// or a discovery socket is not woken by all bus traffic.
    pub fn open_filtered(ifname: &str, filters: &[(u32, u32)]) -> Result<Self, SocketCanError> {
        use socketcan::SocketOptions;
        let s = Self::open(ifname)?;
        // CAN_EFF_FLAG in the mask: extended frames never match.
        const EFF: u32 = 0x8000_0000;
        let f: Vec<socketcan::CanFilter> = filters
            .iter()
            .map(|&(id, mask)| socketcan::CanFilter::new(id, mask | EFF))
            .collect();
        s.sock.set_filters(&f)?;
        Ok(s)
    }

    /// A host node link's socket: only `rx_id`.
    pub fn open_node(ifname: &str, rx_id: u32) -> Result<Self, SocketCanError> {
        Self::open_filtered(ifname, &[(rx_id, 0x7ff)])
    }

    /// A host discovery socket: discovery ids (`0x700..=0x7EF`) and the node
    /// ids (`0x100..=0x17F`, for the reset courtesy check).
    pub fn open_discovery(ifname: &str) -> Result<Self, SocketCanError> {
        Self::open_filtered(ifname, &[(0x700, 0x700), (0x100, 0x780)])
    }

    /// Open `ifname` (e.g. "vcan0"). Claims the interface first
    /// ([`crate::owner::claim_can`]): if another process owns it, fails
    /// with [`SocketCanError::Owned`] without opening a socket.
    pub fn open(ifname: &str) -> Result<Self, SocketCanError> {
        let owner = crate::owner::claim_can(ifname)?;
        Self::open_socket(ifname, Some(owner))
    }

    /// Open `ifname` without claiming it: for a DEVICE on the bus (the
    /// simulated device `kiseki-sim --can`), never for a host. Only hosts
    /// lock (review finding 3 of ksk-67fo): several simulated devices and
    /// one host share an interface.
    pub fn open_device(ifname: &str) -> Result<Self, SocketCanError> {
        Self::open_socket(ifname, None)
    }

    fn open_socket(
        ifname: &str,
        owner: Option<crate::owner::Ownership>,
    ) -> Result<Self, SocketCanError> {
        let sock = CanSocket::open(ifname)?;
        // Every read and write is non-blocking: `try_*` never waits, and a
        // timed receive waits only in `poll` (see `recv_frame_timeout`).
        sock.set_nonblocking(true)?;
        Ok(Self {
            sock: Arc::new(sock),
            _owner: owner,
        })
    }
}

impl SplitCanIo for SocketCanIo {
    type Tx = SocketCanIo;
    type Rx = SocketCanIo;
    fn split(self) -> (Self, Self) {
        (self.clone(), self)
    }
}

/// Linux `ENOBUFS`: the interface transmit queue is full (raw CAN sockets
/// report this instead of blocking).
const ENOBUFS: i32 = 105;

fn to_id(id: u32) -> Result<Id, SocketCanError> {
    if id <= 0x7ff {
        StandardId::new(id as u16)
            .map(Id::Standard)
            .ok_or(SocketCanError::BadId(id))
    } else {
        ExtendedId::new(id)
            .map(Id::Extended)
            .ok_or(SocketCanError::BadId(id))
    }
}

fn convert(fr: socketcan::CanFrame) -> Option<CanFrame> {
    if !matches!(fr, socketcan::CanFrame::Data(_)) {
        return None;
    }
    let id = match fr.id() {
        Id::Standard(s) => u32::from(s.as_raw()),
        Id::Extended(e) => e.as_raw(),
    };
    CanFrame::new(id, fr.data())
}

impl CanFrameIo for SocketCanIo {
    type Error = SocketCanError;
    fn try_send_frame(&mut self, f: &CanFrame) -> Result<(), TrySendError<SocketCanError>> {
        let id = to_id(f.id).map_err(TrySendError::Io)?;
        let frame = socketcan::CanFrame::new(id, f.bytes())
            .ok_or(TrySendError::Io(SocketCanError::BadId(f.id)))?;
        match self.sock.write_frame(&frame) {
            Ok(()) => Ok(()),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                Err(TrySendError::Full)
            }
            Err(e) if e.raw_os_error() == Some(ENOBUFS) => Err(TrySendError::Full),
            Err(e) => Err(TrySendError::Io(e.into())),
        }
    }
    fn try_recv_frame(&mut self) -> Result<Option<CanFrame>, SocketCanError> {
        match self.sock.read_frame() {
            Ok(fr) => Ok(convert(fr)),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }
}

impl BlockingCanIo for SocketCanIo {
    fn recv_frame_timeout(
        &mut self,
        timeout: Duration,
    ) -> Result<Option<CanFrame>, SocketCanError> {
        if timeout.is_zero() {
            return self.try_recv_frame();
        }
        match self.sock.read_frame_timeout(timeout) {
            Ok(fr) => Ok(convert(fr)),
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }
}
