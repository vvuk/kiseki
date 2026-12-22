// SPDX-License-Identifier: MIT OR Apache-2.0

use embedded_can::Id;

/// A classic CAN frame: a data frame of 0 to 8 bytes or a remote frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    id: Id,
    remote: bool,
    dlc: u8,
    /// Zero from `dlc` on, so that equal frames compare equal.
    data: [u8; 8],
}

impl Frame {
    /// A data frame; `None` when `data` is longer than 8 bytes.
    pub fn new_data(id: impl Into<Id>, data: &[u8]) -> Option<Self> {
        let mut d = [0; 8];
        d.get_mut(..data.len())?.copy_from_slice(data);
        Some(Self::from_parts(id.into(), false, data.len() as u8, d))
    }

    /// A remote frame; `None` when `dlc` is above 8.
    pub fn new_remote(id: impl Into<Id>, dlc: usize) -> Option<Self> {
        (dlc <= 8).then(|| Self::from_parts(id.into(), true, dlc as u8, [0; 8]))
    }

    /// `dlc` is at most 8, and `data` is zero from there on.
    pub(crate) fn from_parts(id: Id, remote: bool, dlc: u8, data: [u8; 8]) -> Self {
        debug_assert!(dlc <= 8);
        Self {
            id,
            remote,
            dlc,
            data,
        }
    }

    /// The identifier.
    pub fn id(&self) -> Id {
        self.id
    }

    /// Whether this is a remote frame.
    pub fn is_remote(&self) -> bool {
        self.remote
    }

    /// The data length code, 0 to 8.
    pub fn dlc(&self) -> usize {
        usize::from(self.dlc)
    }

    /// The data; empty for a remote frame.
    pub fn data(&self) -> &[u8] {
        let n = if self.remote { 0 } else { self.dlc() };
        &self.data[..n]
    }
}

impl embedded_can::Frame for Frame {
    fn new(id: impl Into<Id>, data: &[u8]) -> Option<Self> {
        Self::new_data(id, data)
    }

    fn new_remote(id: impl Into<Id>, dlc: usize) -> Option<Self> {
        Self::new_remote(id, dlc)
    }

    fn is_extended(&self) -> bool {
        matches!(self.id, Id::Extended(_))
    }

    fn is_remote_frame(&self) -> bool {
        self.remote
    }

    fn id(&self) -> Id {
        self.id
    }

    fn dlc(&self) -> usize {
        self.dlc()
    }

    fn data(&self) -> &[u8] {
        self.data()
    }
}
